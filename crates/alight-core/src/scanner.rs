//! Stage 1: discover files under a library root. Reads directory entries only.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::SystemTime;

use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use walkdir::WalkDir;

use crate::gate::OpsGate;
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
    /// Some paths could not be enumerated, so this was not a complete scan.
    pub incomplete: bool,
    /// (volume_id, dir_rel) of folders whose grouping must be recomputed.
    pub dirty_dirs: BTreeSet<(i64, String)>,
}

pub fn fmt_time(t: SystemTime) -> String {
    let dt: DateTime<Utc> = t.into();
    dt.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// Exclude unreadable paths from both rename matching and the final missing-file pass.
/// The '/' .. '0' range matches descendants without treating '%', '_' etc. as wildcards.
fn preserve_unreadable(conn: &Connection, root: &RootRef, rel: &str) -> Result<()> {
    if rel == root.rel_root {
        conn.execute(
            "UPDATE file SET seen_scan = 1 WHERE root_id = ?1 AND state = 'present'",
            [root.root_id],
        )?;
    } else {
        conn.prepare_cached(
            "UPDATE file SET seen_scan = 1 WHERE volume_id = ?1 AND root_id = ?2 AND state = 'present'
               AND (rel_path = ?3 OR (rel_path >= ?4 AND rel_path < ?5))",
        )?
        .execute(params![
            root.volume_id,
            root.root_id,
            rel,
            format!("{rel}/"),
            format!("{rel}0")
        ])?;
    }
    Ok(())
}

/// File operations may run between slices of the walk (see `gate`). They record the new location
/// of every file they move and mark it seen, so a file moved into a folder the walk has passed is
/// not reported missing, and one moved into a folder still ahead is found at its new path.
pub fn scan_root(conn: &mut Connection, root: &RootRef, progress: &Progress, gate: &OpsGate) -> Result<ScanStats> {
    let mut stats = ScanStats::default();
    conn.execute("UPDATE file SET seen_scan = 0 WHERE root_id = ?1", [root.root_id])?;

    let start = paths::join(root.mount, root.rel_root);
    let walker = WalkDir::new(&start)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !skip_name(&e.file_name().to_string_lossy()));

    let mut new_rows: Vec<i64> = Vec::new();
    let mut ancestors = Vec::new();
    let mut shared = gate.shared();
    let mut tx = conn.transaction()?;
    let mut in_tx = 0u32;
    for entry in walker {
        if progress.cancelled() {
            break;
        }
        if gate.wanted() {
            // Step aside for a file operation, without an open write transaction.
            tx.commit()?;
            drop(shared);
            shared = gate.shared();
            tx = conn.transaction()?;
            in_tx = 0;
        }
        let entry = match entry {
            Ok(e) => e,
            Err(err) => {
                // A failed read_dir entry can lack a path. Its depth still identifies its parent.
                let parent = err
                    .depth()
                    .checked_sub(1)
                    .and_then(|d| ancestors.get(d))
                    .map(std::path::PathBuf::as_path);
                let rel = err.path().or(parent).and_then(|p| paths::to_rel(root.mount, p));
                preserve_unreadable(&tx, root, rel.as_deref().unwrap_or(root.rel_root))?;
                stats.incomplete = true;
                progress.error(format!("路径无法读取，已保留原索引，请稍后重新扫描：{err}"));
                continue;
            }
        };
        if entry.file_type().is_dir() {
            ancestors.truncate(entry.depth());
            ancestors.push(entry.into_path());
            continue;
        }
        if entry.depth() == 0 {
            preserve_unreadable(&tx, root, root.rel_root)?;
            stats.incomplete = true;
            progress.error(format!("素材文件夹不可用，已保留原索引：{}", start.display()));
            break;
        }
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
                preserve_unreadable(&tx, root, &rel)?;
                stats.incomplete = true;
                progress.error(format!(
                    "无法读取属性，已保留原索引，请稍后重新扫描：{}: {err}",
                    entry.path().display()
                ));
                continue;
            }
        };
        let size = meta.len() as i64;
        let mtime = meta.modified().map(fmt_time).unwrap_or_default();
        let cloud = volume::is_cloud_placeholder(&meta) as i64;
        stats.seen += 1;
        progress.inc(1);

        // Older scans could assign two primary files to one asset. Repair such directories
        // even when nothing on disk changed, and resume any interrupted initial grouping.
        let existing: Option<(i64, i64, String, String, i64, bool)> = tx
            .prepare_cached(
                "SELECT f.id, f.size, f.mtime, f.state, f.cloud,
                        f.media_class != 'sidecar' AND (f.asset_id IS NULL OR f.role IS NULL OR
                          (f.role = 'primary' AND a.primary_file_id IS NOT f.id))
                 FROM file f LEFT JOIN asset a ON a.id = f.asset_id
                 WHERE f.volume_id = ?1 AND f.rel_path = ?2",
            )?
            .query_row(params![root.volume_id, rel], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })
            .optional()?;
        let dir_rel = paths::parent_rel(&rel).to_string();
        match existing {
            Some((id, s, m, state, c, regroup)) if s == size && m == mtime && state == "present" && c == cloud => {
                tx.prepare_cached("UPDATE file SET seen_scan = 1, root_id = ?2 WHERE id = ?1")?
                    .execute(params![id, root.root_id])?;
                if regroup {
                    stats.dirty_dirs.insert((root.volume_id, dir_rel));
                }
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
    // The rest only works on the index, but must see a consistent picture of it.
    let _shared = shared;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_subtree_is_excluded_from_missing_and_move_candidates_only_within_its_boundary() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE file (volume_id INTEGER, root_id INTEGER, rel_path TEXT, state TEXT, seen_scan INTEGER);
             INSERT INTO file VALUES
               (1, 1, 'photos/100%_raw/dir/one.jpg', 'present', 0),
               (1, 1, 'photos/100%_raw/two.jpg', 'present', 0),
               (1, 1, 'photos/100%_raw-old/three.jpg', 'present', 0),
               (1, 1, 'photos/1000_raw/four.jpg', 'present', 0),
               (1, 1, 'photos/unreadable.jpg', 'present', 0),
               (2, 2, 'photos/100%_raw/dir/one.jpg', 'present', 0);",
        )
        .unwrap();
        let root = RootRef {
            root_id: 1,
            volume_id: 1,
            mount: Path::new("/"),
            rel_root: "photos",
        };
        preserve_unreadable(&db, &root, "photos/100%_raw").unwrap();
        preserve_unreadable(&db, &root, "photos/unreadable.jpg").unwrap();
        let seen: Vec<bool> = db
            .prepare("SELECT seen_scan FROM file ORDER BY rowid")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(seen, [true, true, false, false, true, false]);
    }
}
