//! Stage 1: discover files under a library root. Reads directory entries only.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::SystemTime;

use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use walkdir::WalkDir;

use crate::media::{classify, skip_name};
use crate::paths;
use crate::progress::Progress;
use crate::volume;

pub struct RootRef<'a> {
    pub root_id: i64,
    pub volume_id: i64,
    pub mount: &'a Path,
    pub rel_root: &'a str,
}

#[derive(Default, Debug)]
pub struct ScanStats {
    pub seen: u64,
    pub new: u64,
    pub changed: u64,
    /// Files moved or renamed outside Alight, recognised by file ID, size and time.
    pub moved: u64,
    pub missing: u64,
    /// (volume_id, dir_rel) of folders whose grouping must be recomputed.
    pub dirty_dirs: BTreeSet<(i64, String)>,
}

pub fn fmt_time(t: SystemTime) -> String {
    let dt: DateTime<Utc> = t.into();
    dt.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

pub fn scan_root(conn: &mut Connection, root: &RootRef, progress: &Progress) -> Result<ScanStats> {
    let mut stats = ScanStats::default();
    conn.execute("UPDATE file SET seen_scan = 0 WHERE root_id = ?1", [root.root_id])?;

    let start = paths::join(root.mount, root.rel_root);
    let walker = WalkDir::new(&start)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !skip_name(&e.file_name().to_string_lossy()));

    let mut new_rows: Vec<i64> = Vec::new();
    let mut tx = conn.transaction()?;
    let mut in_tx = 0u32;
    for entry in walker {
        if progress.cancelled() {
            break;
        }
        let entry = match entry {
            Ok(e) => e,
            Err(err) => {
                progress.error(format!("跳过无法读取的路径: {err}"));
                continue;
            }
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let (stem, ext) = paths::split_name(&name);
        let class = classify(&ext);
        if !class.indexed() {
            continue;
        }
        let Some(rel) = paths::to_rel(root.mount, entry.path()) else {
            continue;
        };
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(err) => {
                progress.error(format!("无法读取属性 {}: {err}", entry.path().display()));
                continue;
            }
        };
        let size = meta.len() as i64;
        let mtime = meta.modified().map(fmt_time).unwrap_or_default();
        let cloud = volume::is_cloud_placeholder(&meta) as i64;
        stats.seen += 1;
        progress.inc(1);

        let existing: Option<(i64, i64, String, String, i64)> = tx
            .prepare_cached("SELECT id, size, mtime, state, cloud FROM file WHERE volume_id = ?1 AND rel_path = ?2")?
            .query_row(params![root.volume_id, rel], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .optional()?;
        let dir_rel = paths::parent_rel(&rel).to_string();
        match existing {
            Some((id, s, m, state, c)) if s == size && m == mtime && state == "present" && c == cloud => {
                tx.prepare_cached("UPDATE file SET seen_scan = 1, root_id = ?2 WHERE id = ?1")?
                    .execute(params![id, root.root_id])?;
            }
            Some((id, ..)) => {
                // Changed, reappeared, or hydrated / dehydrated by OneDrive.
                let fid = volume::file_id(entry.path(), &meta);
                tx.prepare_cached(
                    "UPDATE file SET size = ?2, mtime = ?3, file_id = ?4, quick_hash = NULL, content_hash = NULL,
                     state = 'present', meta_status = 'pending', seen_scan = 1, root_id = ?5, cloud = ?6 WHERE id = ?1",
                )?
                .execute(params![id, size, mtime, fid, root.root_id, cloud])?;
                stats.changed += 1;
                stats.dirty_dirs.insert((root.volume_id, dir_rel));
            }
            None => {
                let fid = volume::file_id(entry.path(), &meta);
                let ctime = meta.created().ok().map(fmt_time);
                tx.prepare_cached(
                    "INSERT INTO file (volume_id, root_id, rel_path, dir_rel, name, stem_lower, ext, media_class,
                       size, mtime, ctime, file_id, cloud, seen_scan)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 1)",
                )?
                .execute(params![
                    root.volume_id,
                    root.root_id,
                    rel,
                    dir_rel,
                    name,
                    stem,
                    ext,
                    class.as_str(),
                    size,
                    mtime,
                    ctime,
                    fid,
                    cloud
                ])?;
                new_rows.push(tx.last_insert_rowid());
                stats.new += 1;
                stats.dirty_dirs.insert((root.volume_id, dir_rel));
            }
        }
        in_tx += 1;
        if in_tx >= 20000 {
            tx.commit()?;
            tx = conn.transaction()?;
            in_tx = 0;
        }
    }
    tx.commit()?;

    if progress.cancelled() {
        return Ok(stats);
    }
    // A "new" file whose NTFS file ID, size and modification time match a file that vanished
    // (from this folder, or earlier from anywhere on the volume) was moved or renamed in Explorer:
    // keep the old row so tags, albums and notes stay with it.
    let candidates: i64 = conn.query_row(
        "SELECT COUNT(*) FROM file WHERE volume_id = ?1 AND file_id IS NOT NULL
           AND (state = 'missing' OR (root_id = ?2 AND seen_scan = 0 AND state = 'present'))",
        params![root.volume_id, root.root_id],
        |r| r.get(0),
    )?;
    if candidates > 0 && !new_rows.is_empty() {
        let tx = conn.transaction()?;
        for new_id in &new_rows {
            let new: Option<(Option<String>, i64, String, String, String, String, String, String, String)> = tx
                .prepare_cached(
                    "SELECT file_id, size, mtime, rel_path, dir_rel, name, stem_lower, ext, media_class FROM file WHERE id = ?1",
                )?
                .query_row([new_id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?))
                })
                .optional()?;
            let Some((Some(fid), size, mtime, rel, dir, name, stem, ext, class)) = new else {
                continue;
            };
            let old: Option<(i64, String)> = tx
                .prepare_cached(
                    "SELECT id, dir_rel FROM file WHERE volume_id = ?1 AND file_id = ?2 AND size = ?3 AND mtime = ?4
                       AND id != ?5 AND (state = 'missing' OR (root_id = ?6 AND seen_scan = 0 AND state = 'present'))
                     LIMIT 1",
                )?
                .query_row(params![root.volume_id, fid, size, mtime, new_id, root.root_id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()?;
            let Some((old_id, old_dir)) = old else { continue };
            tx.execute("DELETE FROM file WHERE id = ?1", [new_id])?;
            tx.execute(
                "UPDATE file SET rel_path = ?2, dir_rel = ?3, name = ?4, stem_lower = ?5, ext = ?6, media_class = ?7,
                   root_id = ?8, state = 'present', seen_scan = 1 WHERE id = ?1",
                params![old_id, rel, dir, name, stem, ext, class, root.root_id],
            )?;
            stats.dirty_dirs.insert((root.volume_id, old_dir));
            stats.new -= 1;
            stats.moved += 1;
        }
        tx.commit()?;
    }

    // Files that vanished from an online root are marked missing (never deleted from the DB here).
    let gone: Vec<(i64, String)> = {
        let mut st =
            conn.prepare("SELECT id, dir_rel FROM file WHERE root_id = ?1 AND seen_scan = 0 AND state = 'present'")?;
        let rows = st.query_map([root.root_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    let tx = conn.transaction()?;
    for (id, dir) in &gone {
        tx.execute("UPDATE file SET state = 'missing' WHERE id = ?1", [id])?;
        stats.dirty_dirs.insert((root.volume_id, dir.clone()));
    }
    tx.commit()?;
    stats.missing = gone.len() as u64;
    Ok(stats)
}
