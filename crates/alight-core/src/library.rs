//! The library: database + caches in one folder, plus the indexing pipeline.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use rayon::prelude::*;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;

use crate::dates::{self, DateInputs, ResolvedDate};
use crate::db::{self, now};
use crate::grouping::{self, FileRow};
use crate::media::MediaClass;
use crate::metadata::{self, ExifTool, Extracted};
use crate::progress::Progress;
use crate::scanner::{self, RootRef};
use crate::{dedupe, paths, thumbs, volume};

pub struct Library {
    pub dir: PathBuf,
    pub db_path: PathBuf,
    pub cache_dir: PathBuf,
    pub progress: Arc<Progress>,
    /// Serialises disk-changing operations.
    pub(crate) ops_lock: Mutex<()>,
    /// ExifTool kept open for on-demand reads (viewer info panel).
    exif: Mutex<Option<ExifTool>>,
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

impl Library {
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let lib = Library {
            dir: dir.to_path_buf(),
            db_path: dir.join("library.db"),
            cache_dir: dir.join("cache"),
            progress: Arc::new(Progress::default()),
            ops_lock: Mutex::new(()),
            exif: Mutex::new(None),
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
            if !p.cancelled() {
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

        // 4. Thumbnails.
        self.make_thumbnails(&mut conn, &mounts)?;
        lap("缩略图");
        if p.cancelled() {
            return Ok(());
        }

        // 5. Exact duplicates.
        let n = dedupe::run(&mut conn, &mounts, p)?;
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
                    let res = et.read_index(&paths);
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
                        } else {
                            t.prepare_cached("UPDATE file SET meta_status = 'failed' WHERE id = ?1")?
                                .execute([id])?;
                        }
                    }
                }
                Err(e) => {
                    p.error(format!("ExifTool 读取失败: {e}"));
                    for (id, _) in &batch {
                        t.execute("UPDATE file SET meta_status = 'failed' WHERE id = ?1", [id])?;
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
            asset_id: Option<i64>,
        }
        let loaded: Vec<Loaded> = {
            let mut st = conn.prepare(
                "SELECT f.id, f.name, f.stem_lower, f.ext, f.media_class, f.rel_path, f.size, f.mtime, f.asset_id, m.num_json
                 FROM file f LEFT JOIN metadata_raw m ON m.file_id = f.id
                 WHERE f.volume_id = ?1 AND f.dir_rel = ?2 AND f.state = 'present'",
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
                    },
                    ex,
                    rel: r.get(5)?,
                    size: r.get(6)?,
                    mtime: r.get(7)?,
                    asset_id: r.get(8)?,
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
                if *role == "sidecar" && by_id[fid].row.ext == "json" {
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

            let reuse = prim.asset_id.or_else(|| members.iter().find_map(|m| m.asset_id));
            let asset_id = match reuse {
                Some(id)
                    if tx
                        .query_row("SELECT 1 FROM asset WHERE id = ?1", [id], |_| Ok(()))
                        .optional()?
                        .is_some() =>
                {
                    id
                }
                _ => {
                    tx.execute(
                        "INSERT INTO asset (kind, created_at, updated_at) VALUES (?1, ?2, ?2)",
                        params![g.kind, ts],
                    )?;
                    tx.last_insert_rowid()
                }
            };
            tx.execute(
                "UPDATE asset SET kind = ?2, taken_at_utc = ?3, taken_at_local = ?4, tz_offset_min = ?5, date_source = ?6,
                   date_confidence = ?7, width = ?8, height = ?9, orientation = ?10, duration_ms = ?11, latitude = ?12,
                   longitude = ?13, altitude = ?14, make = ?15, model = ?16, lens = ?17, primary_file_id = ?18,
                   thumb_status = CASE WHEN thumb_key IS ?19 AND thumb_status != 'cloud' THEN thumb_status ELSE 'pending' END,
                   thumb_key = ?19, updated_at = ?20, iso = ?21, f_number = ?22, exposure_s = ?23, focal_mm = ?24,
                   focal_35mm = ?25, ext = ?26, dir_rel = ?27, volume_id = ?28
                 WHERE id = ?1",
                params![
                    asset_id,
                    g.kind,
                    best.as_ref().map(|b| b.utc.format("%Y-%m-%dT%H:%M:%SZ").to_string()),
                    best.as_ref().map(|b| b.local.format("%Y-%m-%dT%H:%M:%S").to_string()),
                    best.as_ref().and_then(|b| b.offset_min),
                    best.as_ref().map(|b| b.source),
                    best.as_ref().map(|b| b.confidence).unwrap_or(0),
                    prim.ex.width,
                    prim.ex.height,
                    prim.ex.orientation,
                    duration,
                    gps.map(|g| g.0),
                    gps.map(|g| g.1),
                    gps.and_then(|g| g.2),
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
                ],
            )?;
            for (fid, role) in &g.members {
                tx.execute(
                    "UPDATE file SET asset_id = ?2, role = ?3 WHERE id = ?1",
                    params![fid, asset_id, role],
                )?;
            }
        }
        tx.execute(
            "UPDATE file SET role = 'sidecar' WHERE volume_id = ?1 AND dir_rel = ?2 AND state = 'present' AND asset_id IS NULL",
            params![vid, dir],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn make_thumbnails(&self, conn: &mut Connection, mounts: &HashMap<i64, PathBuf>) -> Result<()> {
        let p = &self.progress;
        struct Job {
            asset_id: i64,
            path: PathBuf,
            class: MediaClass,
            proxy: Option<PathBuf>,
            orientation: Option<i64>,
        }
        conn.execute(
            "UPDATE asset SET thumb_status = 'cloud' WHERE thumb_status = 'pending'
               AND primary_file_id IN (SELECT id FROM file WHERE cloud = 1)",
            [],
        )?;
        let jobs: Vec<Job> = {
            let mut st = conn.prepare(
                "SELECT a.id, f.volume_id, f.rel_path, f.media_class, a.orientation,
                        (SELECT px.rel_path FROM file px WHERE px.asset_id = a.id AND px.role = 'proxy' AND px.state = 'present' LIMIT 1)
                 FROM asset a JOIN file f ON f.id = a.primary_file_id
                 WHERE a.thumb_status = 'pending' AND f.state = 'present'
                 ORDER BY a.taken_at_utc DESC",
            )?;
            let rows = st.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            })?;
            rows.filter_map(|r| r.ok())
                .filter_map(|(id, vid, rel, class, o, proxy)| {
                    let m = mounts.get(&vid)?;
                    Some(Job {
                        asset_id: id,
                        path: paths::join(m, &rel),
                        class: MediaClass::parse(&class),
                        proxy: proxy.map(|p| paths::join(m, &p)),
                        orientation: o,
                    })
                })
                .collect()
        };
        p.set_stage("生成缩略图", jobs.len() as u64);
        for chunk in jobs.chunks(128) {
            if p.cancelled() {
                break;
            }
            let results: Vec<(i64, Result<String>)> = chunk
                .par_iter()
                .map(|j| {
                    let out = thumbs::cache_path(&self.cache_dir, "thumbs", j.asset_id);
                    let src = thumbs::Source {
                        path: &j.path,
                        class: j.class,
                        proxy: j.proxy.as_deref(),
                        orientation: j.orientation,
                    };
                    let r = self.render_thumb(&src, &out);
                    p.inc(1);
                    (j.asset_id, r)
                })
                .collect();
            let tx = conn.transaction()?;
            for (id, r) in results {
                match r {
                    Ok(rel) => {
                        tx.execute(
                            "UPDATE asset SET thumb_status = 'ok', thumb_path = ?2 WHERE id = ?1",
                            params![id, rel],
                        )?;
                    }
                    Err(e) => {
                        tracing::debug!("thumbnail failed for asset {id}: {e}");
                        tx.execute("UPDATE asset SET thumb_status = 'failed' WHERE id = ?1", [id])?;
                    }
                }
            }
            tx.commit()?;
        }
        Ok(())
    }

    fn render_thumb(&self, src: &thumbs::Source, out: &Path) -> Result<String> {
        if matches!(src.class, MediaClass::Audio | MediaClass::Other) {
            bail!("unsupported");
        }
        thumbs::render(src, thumbs::THUMB_EDGE, out)?;
        Ok(out
            .strip_prefix(&self.cache_dir)
            .unwrap_or(out)
            .to_string_lossy()
            .replace('\\', "/"))
    }

    /// Thumbnail for one asset, rendered now if the background pass has not reached it yet.
    /// Returns None when there is no thumbnail (failed, unsupported, cloud-only or offline).
    pub fn thumb_now(&self, asset_id: i64) -> Result<Option<PathBuf>> {
        let conn = self.conn()?;
        type Row = (String, Option<String>, i64, String, Option<i64>, Option<i64>, i64);
        let row: Option<Row> = conn
            .query_row(
                "SELECT a.thumb_status, a.thumb_path, f.id, f.media_class, a.orientation,
                        (SELECT px.id FROM file px WHERE px.asset_id = a.id AND px.role = 'proxy' AND px.state = 'present' LIMIT 1),
                        f.cloud
                 FROM asset a JOIN file f ON f.id = a.primary_file_id WHERE a.id = ?1",
                [asset_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )
            .optional()?;
        let Some((status, rel, fid, class, orientation, proxy, cloud)) = row else {
            return Ok(None);
        };
        if let Some(rel) = rel.filter(|_| status == "ok") {
            let p = self.cache_dir.join(rel);
            if p.is_file() {
                return Ok(Some(p));
            }
        }
        // A stale thumbnail from before a change is still better than nothing while waiting.
        let out = thumbs::cache_path(&self.cache_dir, "thumbs", asset_id);
        // "ok" with the file gone (cache deleted or library folder moved): make it again.
        let status = if status == "ok" { "pending".to_string() } else { status };
        if status != "pending" || cloud != 0 {
            return Ok(out.is_file().then_some(out));
        }
        let Some(path) = self.file_path(&conn, fid)? else {
            return Ok(out.is_file().then_some(out));
        };
        let proxy = match proxy {
            Some(id) => self.file_path(&conn, id)?,
            None => None,
        };
        let src = thumbs::Source {
            path: &path,
            class: MediaClass::parse(&class),
            proxy: proxy.as_deref(),
            orientation,
        };
        match self.render_thumb(&src, &out) {
            Ok(rel) => {
                conn.execute(
                    "UPDATE asset SET thumb_status = 'ok', thumb_path = ?2 WHERE id = ?1 AND thumb_status IN ('pending', 'ok')",
                    params![asset_id, rel],
                )?;
                Ok(Some(out))
            }
            Err(e) => {
                tracing::debug!("thumbnail failed for asset {asset_id}: {e}");
                conn.execute(
                    "UPDATE asset SET thumb_status = 'failed' WHERE id = ?1 AND thumb_status = 'pending'",
                    [asset_id],
                )?;
                Ok(None)
            }
        }
    }

    /// Large preview for formats the browser cannot show (HEIC, RAW, TIFF...). Cached.
    pub fn preview(&self, asset_id: i64) -> Result<PathBuf> {
        let out = thumbs::cache_path(&self.cache_dir, "previews", asset_id);
        if out.is_file() {
            return Ok(out);
        }
        let conn = self.conn()?;
        let (fid, class, orientation): (i64, String, Option<i64>) = conn.query_row(
            "SELECT f.id, f.media_class, a.orientation FROM asset a JOIN file f ON f.id = a.primary_file_id WHERE a.id = ?1",
            [asset_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let path = self.file_path(&conn, fid)?.context("硬盘未连接")?;
        let src = thumbs::Source {
            path: &path,
            class: MediaClass::parse(&class),
            proxy: None,
            orientation,
        };
        thumbs::render(&src, thumbs::PREVIEW_EDGE, &out)?;
        Ok(out)
    }
}

/// `\\?\C:\x` -> `C:\x` so paths match what users and GetVolumePathName expect.
pub(crate) fn strip_verbatim(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => p.to_path_buf(),
    }
}
