//! The library: database + caches in one folder, plus the indexing pipeline.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;

use crate::dates::{self, DateInputs, ResolvedDate};
use crate::db::{self, now};
use crate::gate::OpsGate;
use crate::grouping::{self, FileRow};
use crate::media::MediaClass;
use crate::metadata::{self, ExifTool, Extracted};
use crate::picture::PictureEdit;
use crate::progress::Progress;
use crate::scanner::{self, RootRef};
use crate::{dedupe, edits, paths, thumbs, tools, volume};

pub struct Library {
    pub dir: PathBuf,
    pub db_path: PathBuf,
    pub cache_dir: PathBuf,
    /// Downloaded AI models.
    pub models_dir: PathBuf,
    pub progress: Arc<Progress>,
    /// File operations hold it exclusively; indexing holds it shared one slice at a time.
    pub(crate) ops_gate: Arc<OpsGate>,
    /// ExifTool kept open for on-demand reads (viewer info panel).
    exif: Mutex<Option<ExifTool>>,
    /// Vectors for search by description, loaded with the first search.
    pub(crate) smart: crate::smart::Memory,
}

#[derive(Serialize, Clone, Debug)]
pub struct RootInfo {
    pub id: i64,
    pub path: String,
    pub volume_label: Option<String>,
    pub online: bool,
    pub files: i64,
    pub last_scan_at: Option<String>,
}

/// The file is no longer where a background read looked for it, because a file operation
/// moved it in the meantime. Its result then is not a failure; it is read again later.
fn moved_since(conn: &Connection, mounts: &HashMap<i64, PathBuf>, file_id: i64, used: &Path) -> Result<bool> {
    let now: Option<(i64, String)> = conn
        .query_row("SELECT volume_id, rel_path FROM file WHERE id = ?1", [file_id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    Ok(match now {
        Some((vid, rel)) => mounts.get(&vid).is_none_or(|m| paths::join(m, &rel) != used),
        None => true,
    })
}

/// Like `moved_since`, for the primary file of an asset.
fn primary_moved_since(conn: &Connection, mounts: &HashMap<i64, PathBuf>, asset_id: i64, used: &Path) -> Result<bool> {
    let file: Option<i64> = conn
        .query_row("SELECT primary_file_id FROM asset WHERE id = ?1", [asset_id], |r| {
            r.get(0)
        })
        .optional()?
        .flatten();
    match file {
        Some(id) => moved_since(conn, mounts, id, used),
        None => Ok(true),
    }
}

/// Move user edits to the surviving asset in the same transaction as the file bindings.
fn merge_annotations(conn: &Connection, from: i64, into: i64) -> Result<()> {
    conn.prepare_cached(
        "UPDATE asset AS dst SET
           rating = MAX(dst.rating, src.rating), favorite = MAX(dst.favorite, src.favorite),
           hidden = MAX(dst.hidden, src.hidden), color_label = COALESCE(dst.color_label, src.color_label),
           picture_edit = COALESCE(dst.picture_edit, src.picture_edit),
           notes = CASE WHEN COALESCE(dst.notes, '') = '' THEN src.notes
                        WHEN COALESCE(src.notes, '') = '' OR src.notes = dst.notes THEN dst.notes
                        ELSE dst.notes || char(10, 10) || src.notes END
         FROM asset AS src WHERE src.id = ?1 AND dst.id = ?2",
    )?
    .execute(params![from, into])?;
    conn.prepare_cached(
        "INSERT INTO asset_tag (asset_id, tag_id, source, confidence)
         SELECT ?2, tag_id, source, confidence FROM asset_tag WHERE asset_id = ?1
         ON CONFLICT(asset_id, tag_id) DO UPDATE SET source = excluded.source, confidence = excluded.confidence
           WHERE excluded.source = 'manual'",
    )?
    .execute(params![from, into])?;
    conn.prepare_cached(
        "INSERT OR IGNORE INTO collection_asset (collection_id, asset_id)
         SELECT collection_id, ?2 FROM collection_asset WHERE asset_id = ?1",
    )?
    .execute(params![from, into])?;
    if conn.table_exists(None, "ai_story_asset")? {
        conn.prepare_cached(
            "INSERT INTO ai_story_asset (story_id, asset_id, seq, caption)
             SELECT story_id, ?2, seq, caption FROM ai_story_asset WHERE asset_id = ?1
             ON CONFLICT(story_id, asset_id) DO UPDATE SET seq = MIN(seq, excluded.seq),
               caption = CASE WHEN caption = '' THEN excluded.caption
                              WHEN excluded.caption = '' OR caption = excluded.caption THEN caption
                              ELSE caption || char(10, 10) || excluded.caption END",
        )?
        .execute(params![from, into])?;
    }
    crate::smart::merge(conn, from, into)?;
    conn.execute(
        "DELETE FROM asset WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM file WHERE asset_id = ?1)",
        [from],
    )?;
    Ok(())
}

impl Library {
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let lib = Library {
            dir: dir.to_path_buf(),
            db_path: dir.join("library.db"),
            cache_dir: dir.join("cache"),
            models_dir: dir.join("models"),
            progress: Arc::new(Progress::default()),
            ops_gate: Arc::default(),
            exif: Mutex::new(None),
            smart: Default::default(),
        };
        std::fs::create_dir_all(&lib.cache_dir)?;
        db::open(&lib.db_path)?;
        Ok(lib)
    }

    pub fn conn(&self) -> Result<Connection> {
        db::open(&self.db_path)
    }

    // ---------- volumes and roots ----------

    fn upsert_volume(conn: &Connection, v: &volume::VolumeInfo) -> Result<i64> {
        conn.execute(
            "INSERT INTO volume (volume_key, label, serial, last_mount, online, last_seen_at)
             VALUES (?1, ?2, ?3, ?4, 1, ?5)
             ON CONFLICT(volume_key) DO UPDATE SET label = excluded.label, serial = excluded.serial,
               last_mount = excluded.last_mount, online = 1, last_seen_at = excluded.last_seen_at",
            params![v.key, v.label, v.serial, v.mount.to_string_lossy(), now()],
        )?;
        Ok(conn.query_row("SELECT id FROM volume WHERE volume_key = ?1", [&v.key], |r| r.get(0))?)
    }

    pub fn add_root(&self, path: &Path) -> Result<i64> {
        if !path.is_dir() {
            bail!("文件夹不存在: {}", path.display());
        }
        let full = std::fs::canonicalize(path)?;
        let full = strip_verbatim(&full);
        if full.starts_with(&self.dir) || self.dir.starts_with(&full) {
            bail!("媒体文件夹不能包含软件自己的库目录");
        }
        let v = volume::identify(&full)?;
        let conn = self.conn()?;
        let vid = Self::upsert_volume(&conn, &v)?;
        let rel = paths::to_rel(&v.mount, &full).context("path is not under its volume mount")?;
        // Reject nesting with an existing root on the same volume.
        let existing: Vec<String> = {
            let mut st = conn.prepare("SELECT rel_path FROM library_root WHERE volume_id = ?1")?;
            let rows = st.query_map([vid], |r| r.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        for e in existing {
            let nested = e.is_empty()
                || rel.is_empty()
                || rel == e
                || rel.starts_with(&format!("{e}/"))
                || e.starts_with(&format!("{rel}/"));
            if nested {
                bail!("这个文件夹和已添加的文件夹重叠: {e}");
            }
        }
        conn.execute(
            "INSERT INTO library_root (volume_id, rel_path, added_at) VALUES (?1, ?2, ?3)",
            params![vid, rel, now()],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Forget a root. Only database rows are removed; files on disk are untouched.
    pub fn remove_root(&self, id: i64) -> Result<()> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM file WHERE root_id = ?1", [id])?;
        tx.execute("DELETE FROM library_root WHERE id = ?1", [id])?;
        tx.execute(
            "DELETE FROM asset WHERE id NOT IN (SELECT asset_id FROM file WHERE asset_id IS NOT NULL)",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn roots(&self) -> Result<Vec<RootInfo>> {
        let conn = self.conn()?;
        let mounts = self.refresh_volumes(&conn)?;
        let mut st = conn.prepare(
            "SELECT r.id, r.volume_id, r.rel_path, v.label, v.last_mount, r.last_scan_at,
                    (SELECT COUNT(*) FROM file f WHERE f.root_id = r.id AND f.state = 'present')
             FROM library_root r JOIN volume v ON v.id = r.volume_id ORDER BY r.id",
        )?;
        let rows = st.query_map([], |r| {
            let vid: i64 = r.get(1)?;
            let rel: String = r.get(2)?;
            let last_mount: Option<String> = r.get(4)?;
            let mount = mounts
                .get(&vid)
                .cloned()
                .or(last_mount.map(PathBuf::from))
                .unwrap_or_default();
            Ok(RootInfo {
                id: r.get(0)?,
                path: paths::join(&mount, &rel).to_string_lossy().into_owned(),
                volume_label: r.get(3)?,
                online: mounts.contains_key(&vid),
                files: r.get(6)?,
                last_scan_at: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Re-locate every known volume. Returns volume_id -> current mount for online volumes.
    pub fn refresh_volumes(&self, conn: &Connection) -> Result<HashMap<i64, PathBuf>> {
        let vols: Vec<(i64, String)> = {
            let mut st = conn.prepare("SELECT id, volume_key FROM volume")?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<Result<_, _>>()?
        };
        let mut out = HashMap::new();
        for (id, key) in vols {
            match volume::locate(&key) {
                Some(m) => {
                    conn.execute(
                        "UPDATE volume SET online = 1, last_mount = ?2, last_seen_at = ?3 WHERE id = ?1",
                        params![id, m.to_string_lossy(), now()],
                    )?;
                    out.insert(id, m);
                }
                None => {
                    conn.execute("UPDATE volume SET online = 0 WHERE id = ?1", [id])?;
                }
            }
        }
        Ok(out)
    }

    pub fn file_path(&self, conn: &Connection, file_id: i64) -> Result<Option<PathBuf>> {
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT v.volume_key, f.rel_path FROM file f JOIN volume v ON v.id = f.volume_id WHERE f.id = ?1",
                [file_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(row.and_then(|(key, rel)| volume::locate(&key).map(|m| paths::join(&m, &rel))))
    }

    // ---------- pipeline ----------

    /// Run the full read-only indexing pipeline over all online roots.
    pub fn run_pipeline(&self) -> Result<()> {
        self.run_pipeline_for(None)
    }

    /// Like `run_pipeline`, but only walks the given library folders (e.g. one just added).
    /// Later stages only ever touch files that are new or changed, wherever they are.
    pub fn run_pipeline_for(&self, only_roots: Option<&[i64]>) -> Result<()> {
        let p = &self.progress;
        let mut conn = self.conn()?;
        let mounts = self.refresh_volumes(&conn)?;
        let roots: Vec<(i64, i64, String)> = {
            let mut st = conn.prepare("SELECT id, volume_id, rel_path FROM library_root")?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .filter(|(id, _, _)| only_roots.is_none_or(|o| o.contains(id)))
                .collect()
        };

        let mut t = std::time::Instant::now();
        let mut lap = |name: &str| {
            p.note(format!("{name}用时 {:.1} 秒", t.elapsed().as_secs_f64()));
            t = std::time::Instant::now();
        };

        // 1. Discover.
        p.set_stage("扫描文件夹", 0);
        let mut dirty: BTreeSet<(i64, String)> = BTreeSet::new();
        for (root_id, vid, rel) in &roots {
            let Some(mount) = mounts.get(vid) else {
                p.note(format!("跳过离线硬盘上的文件夹 #{root_id}"));
                continue;
            };
            let stats = scanner::scan_root(
                &mut conn,
                &RootRef {
                    root_id: *root_id,
                    volume_id: *vid,
                    mount,
                    rel_root: rel,
                },
                p,
                &self.ops_gate,
            )?;
            p.note(format!(
                "{}: {} 个文件，新增 {}，有变化 {}，被移动或改名 {}，消失 {}",
                paths::join(mount, rel).display(),
                stats.seen,
                stats.new,
                stats.changed,
                stats.moved,
                stats.missing
            ));
            dirty.extend(stats.dirty_dirs);
            if !p.cancelled() && !stats.incomplete {
                conn.execute(
                    "UPDATE library_root SET last_scan_at = ?2 WHERE id = ?1",
                    params![root_id, now()],
                )?;
            }
        }
        if p.cancelled() {
            return Ok(());
        }

        lap("扫描");

        // 2. Group right away so new files show up in the timeline before their EXIF is read.
        //    Dates are provisional (file name or modification time) until step 3 regroups the folder.
        p.set_stage("整理成照片和视频", dirty.len() as u64);
        for (vid, dir) in &dirty {
            if p.cancelled() {
                return Ok(());
            }
            let _shared = self.ops_gate.shared();
            self.regroup_dir(&mut conn, mounts.get(vid).map(PathBuf::as_path), *vid, dir)?;
            p.inc(1);
        }
        conn.execute(
            "DELETE FROM asset WHERE id NOT IN (SELECT asset_id FROM file WHERE asset_id IS NOT NULL)",
            [],
        )?;
        lap("整理");

        // 3. Metadata. Each folder is regrouped as soon as all of its files have been read,
        //    so real capture dates and GPS appear progressively.
        self.extract_metadata(&mut conn, &mounts)?;
        lap("读取元数据");
        if p.cancelled() {
            return Ok(());
        }
        p.set_stage("查找地名", 0);
        self.assign_places()?;
        lap("查找地名");

        // 4. Thumbnails.
        self.thumbnail_stage(&mut conn, &mounts)?;
        lap("缩略图");
        if p.cancelled() {
            return Ok(());
        }

        // 5. Exact duplicates.
        let n = dedupe::run(&mut conn, &mounts, p, Some(&self.ops_gate))?;
        lap("查重");
        p.note(format!("完全相同的重复文件: {n} 组"));
        Ok(())
    }

    /// Read the indexed tags of every pending file. Returns the folders whose files got new metadata,
    /// which then need regrouping.
    fn extract_metadata(&self, conn: &mut Connection, mounts: &HashMap<i64, PathBuf>) -> Result<()> {
        let p = &self.progress;
        // Cloud placeholders are never opened for reading: that would download them.
        conn.execute(
            "UPDATE file SET meta_status = 'cloud' WHERE meta_status = 'pending' AND cloud = 1",
            [],
        )?;
        // Files still to read per folder; a folder is regrouped when its count reaches zero.
        let mut remaining: HashMap<(i64, String), usize> = HashMap::new();
        let mut dir_of: HashMap<i64, (i64, String)> = HashMap::new();
        let pending: Vec<(i64, PathBuf)> = {
            let mut st = conn.prepare(
                "SELECT id, volume_id, rel_path, dir_rel FROM file
                 WHERE state = 'present' AND meta_status = 'pending' AND media_class NOT IN ('sidecar')
                 ORDER BY volume_id, dir_rel",
            )?;
            let rows = st.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?;
            rows.filter_map(|r| r.ok())
                .filter_map(|(id, vid, rel, dir)| {
                    let m = mounts.get(&vid)?;
                    *remaining.entry((vid, dir.clone())).or_default() += 1;
                    dir_of.insert(id, (vid, dir));
                    Some((id, paths::join(m, &rel)))
                })
                .collect()
        };
        p.set_stage("读取 EXIF 元数据", pending.len() as u64);
        if pending.is_empty() {
            return Ok(());
        }
        if ExifTool::spawn().is_err() {
            // Leave the files pending: they are read on the first scan after ExifTool is installed.
            p.error(
                "没有找到 ExifTool，拍摄时间暂时只能根据文件名和修改时间推断。装好 ExifTool 后重新扫描会自动补读"
                    .into(),
            );
            return Ok(());
        }

        type Batch = Vec<(i64, PathBuf)>;
        let batches: Arc<Mutex<std::vec::IntoIter<Batch>>> = Arc::new(Mutex::new(
            pending.chunks(64).map(|c| c.to_vec()).collect::<Vec<_>>().into_iter(),
        ));
        let (tx, rx) = mpsc::channel::<(Batch, Result<HashMap<PathBuf, Value>>)>();
        let workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2)
            .clamp(1, 8);
        let mut handles = Vec::new();
        for _ in 0..workers {
            let batches = batches.clone();
            let tx = tx.clone();
            let progress = self.progress.clone();
            let gate = self.ops_gate.clone();
            handles.push(std::thread::spawn(move || {
                let mut et = match ExifTool::spawn() {
                    Ok(e) => e,
                    Err(_) => return,
                };
                loop {
                    if progress.cancelled() {
                        break;
                    }
                    let next = batches.lock().unwrap().next();
                    let Some(batch) = next else { break };
                    let paths: Vec<PathBuf> = batch.iter().map(|(_, p)| p.clone()).collect();
                    let res = {
                        let _shared = gate.shared();
                        et.read_index(&paths)
                    };
                    if res.is_err() {
                        // Restart a crashed ExifTool and carry on.
                        if let Ok(e) = ExifTool::spawn() {
                            et = e;
                        }
                    }
                    if tx.send((batch, res)).is_err() {
                        break;
                    }
                }
            }));
        }
        drop(tx);
        for (batch, res) in rx {
            let t = conn.transaction()?;
            match res {
                Ok(map) => {
                    for (id, path) in &batch {
                        if let Some(num) = map.get(path) {
                            t.prepare_cached(
                                "INSERT OR REPLACE INTO metadata_raw (file_id, source, json, num_json)
                                 VALUES (?1, 'exiftool', NULL, ?2)",
                            )?
                            .execute(params![id, num.to_string()])?;
                            t.prepare_cached("UPDATE file SET meta_status = 'ok' WHERE id = ?1")?
                                .execute([id])?;
                        } else if !moved_since(&t, mounts, *id, path)? {
                            t.prepare_cached("UPDATE file SET meta_status = 'failed' WHERE id = ?1")?
                                .execute([id])?;
                        }
                    }
                }
                Err(e) => {
                    p.error(format!("ExifTool 读取失败: {e}"));
                    for (id, path) in &batch {
                        if !moved_since(&t, mounts, *id, path)? {
                            t.execute("UPDATE file SET meta_status = 'failed' WHERE id = ?1", [id])?;
                        }
                    }
                }
            }
            t.commit()?;
            p.inc(batch.len() as u64);
            for (id, _) in &batch {
                let Some(key) = dir_of.remove(id) else { continue };
                let left = remaining.get_mut(&key).map(|n| {
                    *n -= 1;
                    *n
                });
                if left == Some(0) {
                    remaining.remove(&key);
                    let _shared = self.ops_gate.shared();
                    self.regroup_dir(conn, mounts.get(&key.0).map(PathBuf::as_path), key.0, &key.1)?;
                }
            }
        }
        for h in handles {
            let _ = h.join();
        }
        // Folders left incomplete (cancelled, or a worker died) still get their partial metadata.
        if !p.cancelled() {
            for (vid, dir) in remaining.into_keys() {
                let _shared = self.ops_gate.shared();
                self.regroup_dir(conn, mounts.get(&vid).map(PathBuf::as_path), vid, &dir)?;
            }
        }
        conn.execute(
            "DELETE FROM asset WHERE id NOT IN (SELECT asset_id FROM file WHERE asset_id IS NOT NULL)",
            [],
        )?;
        Ok(())
    }

    /// Full grouped metadata of one file for display: cached in the DB once read.
    /// Never reads cloud placeholders or offline files.
    pub fn full_metadata(&self, conn: &Connection, file_id: i64) -> Result<Option<Value>> {
        let row: Option<(Option<String>, i64)> = conn
            .query_row(
                "SELECT m.json, f.cloud FROM file f LEFT JOIN metadata_raw m ON m.file_id = f.id WHERE f.id = ?1",
                [file_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((json, cloud)) = row else { return Ok(None) };
        if let Some(j) = json {
            return Ok(serde_json::from_str(&j).ok());
        }
        if cloud != 0 {
            return Ok(None);
        }
        let Some(path) = self.file_path(conn, file_id)? else {
            return Ok(None);
        };
        let value = {
            let mut guard = self.exif.lock().unwrap();
            if guard.is_none() {
                *guard = ExifTool::spawn().ok();
            }
            let Some(et) = guard.as_mut() else { return Ok(None) };
            match et.read_full(&path) {
                Ok(v) => v,
                Err(e) => {
                    *guard = None; // restart next time
                    return Err(e);
                }
            }
        };
        if let Some(v) = &value {
            conn.execute(
                "UPDATE metadata_raw SET json = ?2 WHERE file_id = ?1",
                params![file_id, v.to_string()],
            )?;
        }
        Ok(value)
    }

    pub(crate) fn regroup_dir(&self, conn: &mut Connection, mount: Option<&Path>, vid: i64, dir: &str) -> Result<()> {
        struct Loaded {
            row: FileRow,
            ex: Extracted,
            rel: String,
            size: i64,
            mtime: String,
            inherit_id: Option<i64>,
            cloud: bool,
        }
        let loaded: Vec<Loaded> = {
            // Only one file may carry an old asset ID into the new grouping, even if the
            // files are now in different folders. Prefer its primary, then a surviving member.
            let mut st = conn.prepare(
                "SELECT f.id, f.name, f.stem_lower, f.ext, f.media_class, f.rel_path, f.size, f.mtime,
                        CASE WHEN f.id = COALESCE(p.id, (SELECT id FROM file
                          WHERE asset_id = a.id AND state = 'present' AND media_class != 'sidecar'
                          ORDER BY id LIMIT 1)) THEN a.id END, m.num_json, f.cloud
                 FROM file f LEFT JOIN metadata_raw m ON m.file_id = f.id
                 LEFT JOIN asset a ON a.id = f.asset_id
                 LEFT JOIN file p ON p.id = a.primary_file_id AND p.asset_id = a.id
                   AND p.state = 'present' AND p.media_class != 'sidecar'
                 WHERE f.volume_id = ?1 AND f.dir_rel = ?2 AND f.state = 'present'
                 ORDER BY f.stem_lower, f.id",
            )?;
            let rows = st.query_map(params![vid, dir], |r| {
                let num: Option<String> = r.get(9)?;
                let ex = num
                    .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                    .map(|v| Extracted::from_numeric(&v))
                    .unwrap_or_default();
                let class = MediaClass::parse(&r.get::<_, String>(4)?);
                Ok(Loaded {
                    row: FileRow {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        stem_lower: r.get(2)?,
                        ext: r.get(3)?,
                        class: Some(class),
                        duration_ms: ex.duration_ms,
                        content_identifier: ex.content_identifier.clone(),
                        motion_photo: ex.motion_photo,
                        equirect: ex.equirect,
                    },
                    ex,
                    rel: r.get(5)?,
                    size: r.get(6)?,
                    mtime: r.get(7)?,
                    inherit_id: r.get(8)?,
                    cloud: r.get(10)?,
                })
            })?;
            rows.collect::<Result<_, _>>()?
        };
        let rows: Vec<FileRow> = loaded.iter().map(|l| l.row.clone()).collect();
        let groups = grouping::group_dir(&rows);
        let by_id: HashMap<i64, &Loaded> = loaded.iter().map(|l| (l.row.id, l)).collect();

        let tx = conn.transaction()?;
        let ts = now();
        tx.execute(
            "UPDATE file SET asset_id = NULL, role = NULL WHERE volume_id = ?1 AND dir_rel = ?2 AND state = 'present'",
            params![vid, dir],
        )?;
        for g in &groups {
            let prim = by_id[&g.primary];
            let members: Vec<&Loaded> = g.members.iter().map(|(id, _)| by_id[id]).collect();

            // Capture time: primary first, then the best other member, then a Takeout sidecar.
            let mut best: Option<ResolvedDate> = None;
            let mut sidecar_ts = None;
            let mut sidecar_geo = None;
            for (fid, role) in &g.members {
                if *role == "sidecar" && by_id[fid].row.ext == "json" && !by_id[fid].cloud {
                    if let Some(m) = mount {
                        if let Some((t, geo)) = metadata::read_takeout_sidecar(&paths::join(m, &by_id[fid].rel)) {
                            sidecar_ts = sidecar_ts.or(t);
                            sidecar_geo = sidecar_geo.or(geo);
                        }
                    }
                }
            }
            let ordered = std::iter::once(prim).chain(members.iter().copied().filter(|m| m.row.id != prim.row.id));
            for m in ordered {
                if m.row.class == Some(MediaClass::Sidecar) {
                    continue;
                }
                let inp = DateInputs {
                    date_time_original: m.ex.date_time_original.clone(),
                    offset_time_original: m.ex.offset_time_original.clone(),
                    create_date: m.ex.create_date.clone(),
                    quicktime_creation_date: m.ex.quicktime_creation_date.clone(),
                    sidecar_timestamp: sidecar_ts,
                    is_video: m.row.class.map(MediaClass::is_motion).unwrap_or(false),
                    file_name: m.row.name.clone(),
                    mtime: DateTime::parse_from_rfc3339(&m.mtime)
                        .ok()
                        .map(|d| d.with_timezone(&Utc)),
                };
                if let Some(r) = dates::resolve(&inp) {
                    if best.as_ref().map(|b| r.confidence > b.confidence).unwrap_or(true) {
                        best = Some(r);
                    }
                }
                if best.as_ref().map(|b| b.confidence >= 2).unwrap_or(false) {
                    break;
                }
            }

            let first = |f: &dyn Fn(&Extracted) -> Option<String>| members.iter().find_map(|m| f(&m.ex));
            let gps = std::iter::once(prim)
                .chain(members.iter().copied())
                .find_map(|m| Some((m.ex.latitude?, m.ex.longitude?, m.ex.altitude)))
                .or(sidecar_geo.map(|(a, b)| (a, b, None)));
            let duration = if g.kind == "live" {
                members
                    .iter()
                    .find(|m| m.row.class.map(MediaClass::is_motion).unwrap_or(false))
                    .and_then(|m| m.ex.duration_ms)
            } else {
                prim.ex.duration_ms
            };
            // Orientation is part of the key: a thumbnail made before EXIF was read is redone if it turns out rotated.
            let thumb_key = format!(
                "{}:{}:{}:{}",
                prim.row.id,
                prim.size,
                prim.mtime,
                prim.ex.orientation.unwrap_or(1)
            );

            let reuse = prim.inherit_id.or_else(|| members.iter().find_map(|m| m.inherit_id));
            let asset_id = match reuse {
                Some(id) => id,
                None => {
                    tx.prepare_cached("INSERT INTO asset (kind, created_at, updated_at) VALUES (?1, ?2, ?2)")?
                        .execute(params![g.kind, ts])?;
                    tx.last_insert_rowid()
                }
            };
            let donors = || members.iter().filter_map(|m| m.inherit_id).filter(|&id| id != asset_id);
            for donor in donors() {
                edits::merge(&tx, donor, asset_id)?;
            }
            let facts = edits::reconcile(
                &tx,
                asset_id,
                edits::Facts {
                    utc: best.as_ref().map(|b| b.utc.format("%Y-%m-%dT%H:%M:%SZ").to_string()),
                    local: best.as_ref().map(|b| b.local.format("%Y-%m-%dT%H:%M:%S").to_string()),
                    offset_min: best.as_ref().and_then(|b| b.offset_min),
                    source: best.as_ref().map(|b| b.source.to_string()),
                    confidence: best.as_ref().map(|b| b.confidence as i64).unwrap_or(0),
                    lat: gps.map(|g| g.0),
                    lon: gps.map(|g| g.1),
                    alt: gps.and_then(|g| g.2),
                },
            )?;
            tx.prepare_cached(
                "UPDATE asset SET kind = ?2, taken_at_utc = ?3, taken_at_local = ?4, tz_offset_min = ?5, date_source = ?6,
                   date_confidence = ?7, width = ?8, height = ?9, orientation = ?10, duration_ms = ?11, latitude = ?12,
                   longitude = ?13, altitude = ?14, make = ?15, model = ?16, lens = ?17, primary_file_id = ?18,
                   thumb_status = CASE WHEN thumb_key IS ?19 AND thumb_status != 'cloud' THEN thumb_status ELSE 'pending' END,
                   thumb_key = ?19, updated_at = ?20, iso = ?21, f_number = ?22, exposure_s = ?23, focal_mm = ?24,
                   focal_35mm = ?25, ext = ?26, dir_rel = ?27, volume_id = ?28
                 WHERE id = ?1",
            )?
            .execute(params![
                    asset_id,
                    g.kind,
                    facts.utc,
                    facts.local,
                    facts.offset_min,
                    facts.source,
                    facts.confidence,
                    prim.ex.width,
                    prim.ex.height,
                    prim.ex.orientation,
                    duration,
                    facts.lat,
                    facts.lon,
                    facts.alt,
                    first(&|e| e.make.clone()),
                    first(&|e| e.model.clone()),
                    first(&|e| e.lens.clone()),
                    prim.row.id,
                    thumb_key,
                    ts,
                    prim.ex.iso,
                    prim.ex.f_number,
                    prim.ex.exposure_s,
                    prim.ex.focal_mm,
                    prim.ex.focal_35mm,
                    prim.row.ext,
                    dir,
                    vid
            ])?;
            for (fid, role) in &g.members {
                tx.prepare_cached("UPDATE file SET asset_id = ?2, role = ?3 WHERE id = ?1")?
                    .execute(params![fid, asset_id, role])?;
            }
            for donor in donors() {
                merge_annotations(&tx, donor, asset_id)?;
            }
        }
        tx.execute(
            "UPDATE file SET role = 'sidecar' WHERE volume_id = ?1 AND dir_rel = ?2 AND state = 'present' AND asset_id IS NULL",
            params![vid, dir],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Returns how many thumbnails were attempted.
    fn make_thumbnails(&self, conn: &mut Connection, mounts: &HashMap<i64, PathBuf>) -> Result<usize> {
        let p = &self.progress;
        let gone = self.mark_missing_thumbs_in(conn)?;
        if gone > 0 {
            p.note(format!("有 {gone} 个缩略图文件不见了，重新生成"));
        }
        conn.execute(
            "UPDATE asset SET thumb_status = 'cloud' WHERE thumb_status = 'pending'
               AND primary_file_id IN (SELECT id FROM file WHERE cloud = 1)",
            [],
        )?;
        let jobs: Vec<(i64, MediaSource)> = {
            let mut st = conn.prepare(&format!(
                "SELECT {SOURCE_COLS} FROM asset a JOIN file f ON f.id = a.primary_file_id
                 WHERE a.thumb_status = 'pending' AND f.state = 'present'
                 ORDER BY a.taken_at_utc DESC"
            ))?;
            let rows = st.query_map([], source_row)?;
            rows.filter_map(|r| r.ok())
                .filter_map(|row| Some((row.asset_id, row.locate(|vid| mounts.get(&vid).cloned())?)))
                .collect()
        };
        p.set_stage("生成缩略图", jobs.len() as u64);
        metadata::set_pool_keep(rayon::current_num_threads());
        let mut failed = 0u64;
        self.ops_gate.clone().sliced(
            &jobs,
            128,
            || p.cancelled(),
            |(asset_id, src)| {
                let out = thumbs::cache_path(&self.cache_dir, "thumbs", *asset_id);
                let r = self.render_thumb(&src.as_source(), &out);
                p.inc(1);
                r
            },
            |results| {
                let tx = conn.transaction()?;
                for (i, r) in results {
                    let (id, src) = &jobs[i];
                    match r {
                        Ok(rel) => {
                            tx.execute(
                                "UPDATE asset SET thumb_status = 'ok', thumb_path = ?2, thumb_error = NULL WHERE id = ?1",
                                params![id, rel],
                            )?;
                        }
                        // Moved by a file operation in the meantime: stays pending for the next round.
                        Err(_) if primary_moved_since(&tx, mounts, *id, &src.path)? => {}
                        Err(e) => {
                            failed += 1;
                            tracing::debug!("thumbnail failed for asset {id}: {e:#}");
                            tx.execute(
                                "UPDATE asset SET thumb_status = 'failed', thumb_error = ?2 WHERE id = ?1",
                                params![id, short_error(&e)],
                            )?;
                        }
                    }
                }
                tx.commit()?;
                Ok(())
            },
        )?;
        metadata::set_pool_keep(2);
        if failed > 0 {
            p.note(format!(
                "有 {failed} 个文件没能生成缩略图，原因可以在设置的“解码工具”里查看"
            ));
        }
        Ok(jobs.len())
    }

    /// Only the thumbnail stage: makes every thumbnail that is waiting (after a decoder change,
    /// a cleared cache, a rebuild request or an earlier pass that did not finish).
    pub fn run_thumbnails(&self) -> Result<()> {
        let mut conn = self.conn()?;
        let mounts = self.refresh_volumes(&conn)?;
        let t = std::time::Instant::now();
        let n = self.thumbnail_stage(&mut conn, &mounts)?;
        if n > 0 && !self.progress.cancelled() {
            self.progress.note(format!(
                "重新生成了 {n} 个缩略图，用时 {:.1} 秒",
                t.elapsed().as_secs_f64()
            ));
        }
        Ok(())
    }

    /// Make the waiting thumbnails and settle the request for a pass (`ask_thumb_pass`). The
    /// request is only taken back once a pass that started after it ran to the end, so it is
    /// still there at the next start when the user cancelled or the program was closed half way,
    /// and a request that comes in while this is running (cache cleared, rebuild) is served
    /// by another round right away.
    fn thumbnail_stage(&self, conn: &mut Connection, mounts: &HashMap<i64, PathBuf>) -> Result<usize> {
        let mut made = 0;
        loop {
            // The request counter as it is before the round.
            let asked: Option<String> = conn
                .query_row("SELECT value FROM setting WHERE key = 'thumb_retry'", [], |r| r.get(0))
                .optional()?;
            made += self.make_thumbnails(conn, mounts)?;
            if self.progress.cancelled() {
                return Ok(made);
            }
            if let Some(asked) = &asked {
                conn.execute("DELETE FROM setting WHERE key = 'thumb_retry' AND value = ?1", [asked])?;
            }
            let again: bool = conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM setting WHERE key = 'thumb_retry')",
                [],
                |r| r.get(0),
            )?;
            if !again {
                return Ok(made);
            }
        }
    }

    /// Ask for a background thumbnail pass. Whoever asks starts it if nothing else is running;
    /// otherwise it is started when the running task ends, or at the next start. Each request
    /// changes the stored value, so a pass can tell whether it began before or after it.
    fn ask_thumb_pass(conn: &Connection) -> Result<()> {
        conn.execute(
            "INSERT INTO setting (key, value) VALUES ('thumb_retry', '1')
             ON CONFLICT(key) DO UPDATE SET value = CAST(CAST(value AS INTEGER) + 1 AS TEXT)",
            [],
        )?;
        Ok(())
    }

    /// `ask_thumb_pass`, and tell clients that pictures they have cached may be out of date.
    fn want_thumb_pass(conn: &Connection) -> Result<()> {
        Self::ask_thumb_pass(conn)?;
        Self::bump_thumb_epoch(conn)
    }

    /// Thumbnails are waiting although the index is otherwise complete: an older version cleared
    /// the cache without asking for a pass, or a pass that nobody had asked for by name was cut
    /// short. Ask for the pass. Nothing is asked while files on connected drives still wait for
    /// their metadata (a scan that was stopped early): the next scan makes those thumbnails, and
    /// made now they might need redoing once the orientation is known. Without ExifTool the
    /// metadata waits for good, so that is no reason to hold the thumbnails back.
    pub fn resume_waiting_thumbs(&self) -> Result<bool> {
        let conn = self.conn()?;
        let mounts = self.refresh_volumes(&conn)?;
        if mounts.is_empty() {
            return Ok(false);
        }
        let online = mounts.keys().map(|v| v.to_string()).collect::<Vec<_>>().join(",");
        let mut waiting: bool = conn.query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM asset a JOIN file f ON f.id = a.primary_file_id
                                WHERE a.thumb_status = 'pending' AND f.state = 'present' AND f.cloud = 0
                                  AND f.volume_id IN ({online}))"
            ),
            [],
            |r| r.get(0),
        )?;
        if waiting && tools::exiftool().is_some() {
            let scan_unfinished: bool = conn.query_row(
                &format!(
                    "SELECT EXISTS (SELECT 1 FROM file
                                    WHERE state = 'present' AND meta_status = 'pending' AND cloud = 0
                                      AND media_class NOT IN ('sidecar') AND volume_id IN ({online}))"
                ),
                [],
                |r| r.get(0),
            )?;
            waiting = !scan_unfinished;
        }
        if waiting {
            Self::ask_thumb_pass(&conn)?;
        }
        Ok(waiting)
    }

    fn bump_thumb_epoch(conn: &Connection) -> Result<()> {
        conn.execute(
            "INSERT INTO setting (key, value) VALUES ('thumb_epoch', '1')
             ON CONFLICT(key) DO UPDATE SET value = CAST(CAST(value AS INTEGER) + 1 AS TEXT)",
            [],
        )?;
        Ok(())
    }

    /// Goes up whenever thumbnails or previews were thrown away in bulk. Clients put it in image
    /// addresses so the browser does not keep showing its cached copies of the old pictures.
    pub fn thumb_epoch(&self) -> i64 {
        self.conn()
            .ok()
            .and_then(|c| {
                c.query_row(
                    "SELECT CAST(value AS INTEGER) FROM setting WHERE key = 'thumb_epoch'",
                    [],
                    |r| r.get(0),
                )
                .ok()
            })
            .unwrap_or(0)
    }

    /// The previews (2048 px and full size) were removed or are about to be remade.
    pub fn previews_changed(&self) -> Result<()> {
        Self::bump_thumb_epoch(&self.conn()?)
    }

    /// The FFmpeg in use is not the one the thumbnails were made with (installed, upgraded,
    /// another path chosen): pictures that go through FFmpeg as stills (HEIC, AVIF, JXL...) are
    /// made again, because what FFmpeg returns for them depends on its version, and earlier
    /// failures get another try. Returns how many were marked. Does nothing without FFmpeg.
    pub fn decoder_check(&self) -> Result<usize> {
        let Some(info) = tools::ffmpeg_info() else {
            return Ok(0);
        };
        let conn = self.conn()?;
        let last: Option<String> = conn
            .query_row("SELECT value FROM setting WHERE key = 'thumb_decoder'", [], |r| {
                r.get(0)
            })
            .optional()?;
        if last.as_deref() == Some(info.version.as_str()) {
            return Ok(0);
        }
        let n = conn.execute(
            "UPDATE asset SET thumb_status = 'pending', thumb_error = NULL
             WHERE thumb_status = 'failed'
                OR (thumb_status = 'ok' AND primary_file_id IN (SELECT id FROM file WHERE media_class = 'image_special'))",
            [],
        )?;
        conn.execute(
            "INSERT INTO setting (key, value) VALUES ('thumb_decoder', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [&info.version],
        )?;
        if n > 0 {
            Self::want_thumb_pass(&conn)?;
            tracing::info!(
                "FFmpeg is now {} (was {}): {n} thumbnails will be made again",
                info.version,
                last.as_deref().unwrap_or("not recorded")
            );
        }
        Ok(n)
    }

    /// Thumbnails the index believes in but whose files are gone (the cache folder was deleted
    /// by hand or cleaned by another program): mark them to be made again. Returns how many.
    pub fn mark_missing_thumbs(&self) -> Result<usize> {
        let mut conn = self.conn()?;
        let n = self.mark_missing_thumbs_in(&mut conn)?;
        if n > 0 {
            Self::want_thumb_pass(&conn)?;
        }
        Ok(n)
    }

    /// Lists the cache folders once instead of asking the disk about every file.
    fn mark_missing_thumbs_in(&self, conn: &mut Connection) -> Result<usize> {
        let mut have: Vec<i64> = Vec::new();
        if let Ok(subs) = std::fs::read_dir(self.cache_dir.join("thumbs")) {
            for sub in subs.flatten() {
                let Ok(files) = std::fs::read_dir(sub.path()) else {
                    continue;
                };
                have.extend(files.flatten().filter_map(|f| {
                    f.file_name()
                        .to_str()
                        .and_then(|n| n.strip_suffix(".jpg"))
                        .and_then(|n| n.parse::<i64>().ok())
                }));
            }
        }
        have.sort_unstable();
        let missing: Vec<i64> = {
            let mut st = conn.prepare("SELECT id FROM asset WHERE thumb_status = 'ok'")?;
            let rows = st.query_map([], |r| r.get::<_, i64>(0))?;
            rows.filter_map(|r| r.ok())
                .filter(|id| have.binary_search(id).is_err())
                .collect()
        };
        if missing.is_empty() {
            return Ok(0);
        }
        let tx = conn.transaction()?;
        {
            let mut st =
                tx.prepare("UPDATE asset SET thumb_status = 'pending' WHERE id = ?1 AND thumb_status = 'ok'")?;
            for id in &missing {
                st.execute([id])?;
            }
        }
        tx.commit()?;
        Ok(missing.len())
    }

    /// The thumbnail files were removed (cache cleared from the settings page): everything that
    /// had one is waiting again. Returns how many.
    pub fn thumbs_cleared(&self) -> Result<usize> {
        let conn = self.conn()?;
        let n = conn.execute(
            "UPDATE asset SET thumb_status = 'pending' WHERE thumb_status = 'ok'",
            [],
        )?;
        Self::want_thumb_pass(&conn)?;
        Ok(n)
    }

    /// Make every thumbnail again, also the ones that look fine and the ones that failed. The old
    /// files stay until they are replaced. Large previews are dropped and remade when next viewed.
    pub fn rebuild_thumbs(&self) -> Result<usize> {
        let conn = self.conn()?;
        let n = conn.execute(
            "UPDATE asset SET thumb_status = 'pending', thumb_error = NULL WHERE thumb_status IN ('ok', 'failed')",
            [],
        )?;
        for sub in ["previews", "full", "unedited"] {
            let dir = self.cache_dir.join(sub);
            if dir.is_dir() {
                std::fs::remove_dir_all(&dir).with_context(|| format!("无法清空 {}", dir.display()))?;
            }
        }
        Self::want_thumb_pass(&conn)?;
        Ok(n)
    }

    /// Whether thumbnails are waiting for a background pass that was asked for (see
    /// `want_thumb_pass`; a migration can ask too).
    pub fn thumb_retry_wanted(&self) -> bool {
        self.conn()
            .and_then(|c| {
                Ok(c.query_row(
                    "SELECT EXISTS (SELECT 1 FROM setting WHERE key = 'thumb_retry')
                        AND EXISTS (SELECT 1 FROM asset WHERE thumb_status = 'pending')",
                    [],
                    |r| r.get::<_, bool>(0),
                )?)
            })
            .unwrap_or(false)
    }

    /// Mark failed thumbnails for another try. Returns how many.
    pub fn retry_failed_thumbs(&self) -> Result<usize> {
        let conn = self.conn()?;
        Ok(conn.execute(
            "UPDATE asset SET thumb_status = 'pending', thumb_error = NULL WHERE thumb_status = 'failed'",
            [],
        )?)
    }

    /// The most common reasons thumbnails failed, with counts and one example asset each.
    pub fn thumb_failures(&self) -> Result<Vec<(String, i64, i64)>> {
        let conn = self.conn()?;
        let mut st = conn.prepare(
            "SELECT COALESCE(thumb_error, '原因未记录'), COUNT(*), MAX(id) FROM asset
             WHERE thumb_status = 'failed' GROUP BY 1 ORDER BY 2 DESC LIMIT 20",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn render_thumb(&self, src: &thumbs::Source, out: &Path) -> Result<String> {
        if matches!(src.class, MediaClass::Audio | MediaClass::Other) {
            bail!("这种文件没有画面");
        }
        thumbs::render(src, thumbs::THUMB_EDGE, out)?;
        Ok(out
            .strip_prefix(&self.cache_dir)
            .unwrap_or(out)
            .to_string_lossy()
            .replace('\\', "/"))
    }

    pub(crate) fn asset_source(&self, conn: &Connection, asset_id: i64) -> Result<Option<SourceRow>> {
        Ok(conn
            .query_row(
                &format!("SELECT {SOURCE_COLS} FROM asset a JOIN file f ON f.id = a.primary_file_id WHERE a.id = ?1"),
                [asset_id],
                source_row,
            )
            .optional()?)
    }

    pub(crate) fn locate_volume(&self, conn: &Connection, volume_id: i64) -> Option<PathBuf> {
        let key: String = conn
            .query_row("SELECT volume_key FROM volume WHERE id = ?1", [volume_id], |r| r.get(0))
            .ok()?;
        volume::locate(&key)
    }

    /// Thumbnail for one asset, rendered now if the background pass has not reached it yet.
    /// Returns None when there is no thumbnail (failed, unsupported, cloud-only or offline).
    pub fn thumb_now(&self, asset_id: i64) -> Result<Option<PathBuf>> {
        self.thumb_for(asset_id, false).map(|r| r.ok())
    }

    /// Like `thumb_now`, but tries again even after an earlier failure and says why it failed.
    pub fn thumb_retry(&self, asset_id: i64) -> Result<std::result::Result<PathBuf, String>> {
        self.thumb_for(asset_id, true)
    }

    fn thumb_for(&self, asset_id: i64, force: bool) -> Result<std::result::Result<PathBuf, String>> {
        let conn = self.conn()?;
        let Some(row) = self.asset_source(&conn, asset_id)? else {
            return Ok(Err("没有这个项目".into()));
        };
        if !force {
            if let Some(rel) = row.thumb_path.as_ref().filter(|_| row.thumb_status == "ok") {
                let p = self.cache_dir.join(rel);
                if p.is_file() {
                    return Ok(Ok(p));
                }
            }
        }
        // A stale thumbnail from before a change is still better than nothing while waiting.
        let out = thumbs::cache_path(&self.cache_dir, "thumbs", asset_id);
        let stale = |why: &str| match out.is_file() {
            true => Ok(out.clone()),
            false => Err(why.to_string()),
        };
        // "ok" with the file gone (cache deleted or library folder moved): make it again.
        let pending = force || matches!(row.thumb_status.as_str(), "pending" | "ok");
        if row.cloud {
            return Ok(stale("文件只在云端，没有下载到本机"));
        }
        if !pending {
            return Ok(stale(row.thumb_error.as_deref().unwrap_or("之前生成失败")));
        }
        let Some(src) = row.locate(|vid| self.locate_volume(&conn, vid)) else {
            return Ok(stale("所在硬盘没有连接"));
        };
        match self.render_thumb(&src.as_source(), &out) {
            Ok(rel) => {
                conn.execute(
                    "UPDATE asset SET thumb_status = 'ok', thumb_path = ?2, thumb_error = NULL WHERE id = ?1",
                    params![asset_id, rel],
                )?;
                Ok(Ok(out))
            }
            Err(e) => {
                tracing::debug!("thumbnail failed for asset {asset_id}: {e:#}");
                let why = short_error(&e);
                conn.execute(
                    "UPDATE asset SET thumb_status = 'failed', thumb_error = ?2
                     WHERE id = ?1 AND thumb_status IN ('pending', 'failed')",
                    params![asset_id, why],
                )?;
                Ok(Err(why))
            }
        }
    }

    /// Large preview for formats the browser cannot show (HEIC, RAW, TIFF...). Cached.
    pub fn preview(&self, asset_id: i64) -> Result<PathBuf> {
        self.preview_sized(asset_id, false, false)
    }

    /// `full` keeps the original resolution (for 1:1 viewing) instead of 2048 pixels. `unedited`
    /// leaves out the user's turning and cropping, for the editor.
    pub fn preview_sized(&self, asset_id: i64, full: bool, unedited: bool) -> Result<PathBuf> {
        let conn = self.conn()?;
        let mut row = self.asset_source(&conn, asset_id)?.context("没有这个项目")?;
        let unedited = unedited && row.picture_edit.take().is_some();
        // The cache name carries the source file's identity, so an edited file gets a new preview.
        let sub = match (full, unedited) {
            (_, true) => "unedited",
            (true, _) => "full",
            _ => "previews",
        };
        let out = thumbs::cache_path(&self.cache_dir, sub, asset_id);
        let stamp = out.with_extension("key");
        let mut key = row.picture_key();
        if row.class == MediaClass::ImageSpecial {
            // These go through FFmpeg, and what it returns depends on its version (an old one
            // gives a wrong picture for iPhone HEIC): a different FFmpeg means a new preview.
            if let Some(info) = tools::ffmpeg_info() {
                key.push_str("|ffmpeg ");
                key.push_str(&info.version);
            }
        }
        if out.is_file() && std::fs::read_to_string(&stamp).is_ok_and(|k| k == key) {
            return Ok(out);
        }
        if row.cloud {
            bail!("文件只在云端，没有下载到本机");
        }
        let src = row.locate(|vid| self.locate_volume(&conn, vid)).context("硬盘未连接")?;
        let edge = if full { thumbs::FULL_EDGE } else { thumbs::PREVIEW_EDGE };
        thumbs::render(&src.as_source(), edge, &out)?;
        let _ = std::fs::write(&stamp, key);
        Ok(out)
    }
}

/// Everything needed to decode an asset's picture, as one query row.
pub(crate) const SOURCE_COLS: &str = "a.id, f.volume_id, f.rel_path, f.media_class, a.orientation, a.width, a.height,
    (SELECT px.rel_path FROM file px WHERE px.asset_id = a.id AND px.role = 'proxy' AND px.state = 'present'
       AND px.cloud = 0 AND px.volume_id = f.volume_id LIMIT 1),
    (SELECT lv.rel_path FROM file lv WHERE lv.asset_id = a.id AND lv.role = 'live_video' AND lv.state = 'present'
       AND lv.cloud = 0 AND lv.volume_id = f.volume_id LIMIT 1),
    f.cloud, a.thumb_status, a.thumb_path, a.thumb_error, a.thumb_key, a.picture_edit";

pub(crate) struct SourceRow {
    pub asset_id: i64,
    volume_id: i64,
    rel: String,
    class: MediaClass,
    orientation: Option<i64>,
    pub size: Option<(u32, u32)>,
    proxy: Option<String>,
    live: Option<String>,
    pub cloud: bool,
    pub thumb_status: String,
    pub thumb_path: Option<String>,
    pub thumb_error: Option<String>,
    thumb_key: Option<String>,
    picture_edit: Option<String>,
}

pub(crate) fn source_row(r: &rusqlite::Row) -> rusqlite::Result<SourceRow> {
    let (w, h): (Option<i64>, Option<i64>) = (r.get(5)?, r.get(6)?);
    Ok(SourceRow {
        asset_id: r.get(0)?,
        volume_id: r.get(1)?,
        rel: r.get(2)?,
        class: MediaClass::parse(&r.get::<_, String>(3)?),
        orientation: r.get(4)?,
        size: match (w, h) {
            (Some(w), Some(h)) if w > 0 && h > 0 => Some((w as u32, h as u32)),
            _ => None,
        },
        proxy: r.get(7)?,
        live: r.get(8)?,
        cloud: r.get::<_, i64>(9)? != 0,
        thumb_status: r.get(10)?,
        thumb_path: r.get(11)?,
        thumb_error: r.get(12)?,
        thumb_key: r.get(13)?,
        picture_edit: r.get(14)?,
    })
}

impl SourceRow {
    /// Changes whenever the picture would look different: other file, other rotation, edited here.
    pub fn picture_key(&self) -> String {
        let mut key = self.thumb_key.clone().unwrap_or_default();
        if let Some(e) = &self.picture_edit {
            key.push_str("|edit ");
            key.push_str(e);
        }
        key
    }

    /// Absolute paths, or None while the volume is offline. Companion files share the volume.
    pub fn locate(&self, mount_of: impl Fn(i64) -> Option<PathBuf>) -> Option<MediaSource> {
        let m = mount_of(self.volume_id)?;
        Some(MediaSource {
            path: paths::join(&m, &self.rel),
            class: self.class,
            orientation: self.orientation,
            size: self.size,
            proxy: self.proxy.as_ref().map(|p| paths::join(&m, p)),
            live: self.live.as_ref().map(|p| paths::join(&m, p)),
            edit: PictureEdit::parse(self.picture_edit.as_deref()),
        })
    }
}

pub(crate) struct MediaSource {
    pub path: PathBuf,
    pub class: MediaClass,
    orientation: Option<i64>,
    pub size: Option<(u32, u32)>,
    proxy: Option<PathBuf>,
    live: Option<PathBuf>,
    edit: Option<PictureEdit>,
}

impl MediaSource {
    pub fn as_source(&self) -> thumbs::Source<'_> {
        thumbs::Source {
            path: &self.path,
            class: self.class,
            proxy: self.proxy.as_deref(),
            orientation: self.orientation,
            live_video: self.live.as_deref(),
            expect: self.size,
            edit: self.edit.clone(),
        }
    }
}

/// One line for the database and the UI.
pub(crate) fn short_error(e: &anyhow::Error) -> String {
    let s = format!("{e:#}").replace(['\r', '\n'], " ");
    s.chars().take(300).collect()
}

/// `\\?\C:\x` -> `C:\x` so paths match what users and GetVolumePathName expect.
pub(crate) fn strip_verbatim(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => p.to_path_buf(),
    }
}
