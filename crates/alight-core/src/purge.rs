//! Emptying the quarantine: the one place where Alight permanently deletes files.
//!
//! Everything else in `ops` only renames or copies. A purge is still an operation: it is
//! planned first (every file and its size is listed, nothing touched), the caller must pass
//! an explicit confirmation to run it, and every deletion is journaled. It cannot be undone.
//!
//! Guard rails:
//! - only regular files inside a `.alight-quarantine/<batch>/` folder of an added library
//!   folder are ever deleted, and only if they are unchanged since the plan was made;
//! - by default a file is left out unless another copy of it can be confirmed on a connected
//!   drive right now (the kept duplicate, the moved copy, or the restored original), and that
//!   is checked again for each file just before it is deleted, so an old plan cannot delete
//!   what has become the last copy in the meantime;
//! - a purge that is interrupted or hits an error is closed, never resumed on its own.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{bail, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::db::now;
use crate::library::Library;
use crate::ops::{self, OpView, Problem, QUARANTINE_DIR};
use crate::scanner::fmt_time;
use crate::{fsops, paths, volume};

#[derive(Serialize, Debug, Clone)]
pub struct QuarantineFile {
    pub name: String,
    pub path: String,
    pub size: i64,
}

#[derive(Serialize, Debug, Clone)]
pub struct QuarantineStack {
    pub key: String,
    pub files: Vec<QuarantineFile>,
    pub bytes: i64,
}

#[derive(Serialize, Debug, Clone)]
pub struct QuarantineBatch {
    /// The operation that put the files there; None for a folder this library does not know.
    pub op_id: Option<i64>,
    /// Folder name under `.alight-quarantine` (normally the operation number).
    pub name: String,
    pub kind: Option<String>,
    pub status: Option<String>,
    pub created_at: Option<String>,
    pub note: Option<String>,
    pub files: i64,
    pub bytes: i64,
    pub volume_label: String,
    /// False when a drive holding part of this batch is not connected.
    pub online: bool,
    pub dirs: Vec<String>,
    pub stacks: Vec<QuarantineStack>,
}

#[derive(Serialize, Debug, Clone)]
pub struct VolumeUse {
    pub label: String,
    pub mount: Option<String>,
    pub files: i64,
    pub bytes: i64,
    pub free_bytes: Option<u64>,
}

#[derive(Serialize, Debug, Clone)]
pub struct QuarantineView {
    pub files: i64,
    pub bytes: i64,
    pub batches: Vec<QuarantineBatch>,
    pub volumes: Vec<VolumeUse>,
}

#[derive(Debug, Default, Clone)]
pub struct PurgeRequest {
    /// Batches to empty (operation numbers). Ignored with `all`.
    pub op_ids: Vec<i64>,
    pub all: bool,
    /// Also delete files for which no other copy could be confirmed.
    pub include_unverified: bool,
    pub note: Option<String>,
}

struct QFile {
    rel: String,
    path: PathBuf,
    size: i64,
    mtime: String,
}

/// One `<library folder>/.alight-quarantine/<name>/` folder on a connected drive.
struct QDir {
    volume_id: i64,
    name: String,
    dir: PathBuf,
    files: Vec<QFile>,
    /// Things that are not regular files (links, devices): never deleted.
    odd: Vec<PathBuf>,
}

struct IndexedFile {
    asset_id: Option<i64>,
    size: i64,
}

/// Ordinary quarantines keep the file row. Copies set aside by a cross-drive
/// move or undo share their file ID with the live file on the other drive.
#[derive(Default)]
struct StackIndex(BTreeMap<i64, BTreeMap<String, IndexedFile>>);

impl StackIndex {
    fn load(conn: &Connection) -> Result<Self> {
        let mut st = conn.prepare(
            "SELECT volume_id, rel_path, asset_id, size FROM file WHERE state = 'quarantined'
             UNION ALL
             SELECT i.volume_id, i.aside_rel, f.asset_id, i.size
             FROM operation_item i JOIN operation o ON o.id = i.operation_id LEFT JOIN file f ON f.id = i.file_id
             WHERE i.action = 'copy' AND i.status = 'done' AND o.status != 'undone' AND i.aside_rel IS NOT NULL
             UNION ALL
             SELECT i.dst_volume_id, i.aside_dst_rel, f.asset_id, i.size
             FROM operation_item i LEFT JOIN file f ON f.id = i.file_id
             WHERE i.action = 'uncopy' AND i.status = 'done' AND i.aside_dst_rel IS NOT NULL",
        )?;
        let mut index = Self::default();
        let mut rows = st.query([])?;
        while let Some(row) = rows.next()? {
            let file = IndexedFile {
                asset_id: row.get(2)?,
                size: row.get(3)?,
            };
            index.0.entry(row.get(0)?).or_default().insert(row.get(1)?, file);
        }
        Ok(index)
    }

    fn key(&self, batch: &str, vid: i64, rel: &str) -> String {
        match self
            .0
            .get(&vid)
            .and_then(|files| files.get(rel))
            .and_then(|f| f.asset_id)
        {
            Some(id) => format!("{batch}:asset:{id}"),
            // Unknown files stay individually selectable. Their identity does
            // not depend on traversal order or a drive's current letter.
            None => format!("{batch}:file:{vid}:{}", blake3::hash(rel.as_bytes())),
        }
    }
}

fn walk_batch(mount: &Path, dir: &Path) -> (Vec<QFile>, Vec<PathBuf>) {
    let mut files = Vec::new();
    let mut odd = Vec::new();
    for e in walkdir::WalkDir::new(dir).follow_links(false).min_depth(1) {
        let Ok(e) = e else { continue };
        let ft = e.file_type();
        if ft.is_dir() {
            continue;
        }
        if !ft.is_file() {
            odd.push(e.path().to_path_buf());
            continue;
        }
        if e.depth() == 1 && e.file_name() == "manifest.json" {
            continue;
        }
        let Ok(md) = e.metadata() else { continue };
        let Some(rel) = paths::to_rel(mount, e.path()) else {
            continue;
        };
        files.push(QFile {
            rel,
            path: e.path().to_path_buf(),
            size: md.len() as i64,
            mtime: md.modified().map(fmt_time).unwrap_or_default(),
        });
    }
    files.sort_by(|a, b| a.rel.cmp(&b.rel));
    (files, odd)
}

fn batch_name(rel: &str) -> Option<&str> {
    let mut parts = rel.split('/');
    parts.by_ref().find(|p| *p == QUARANTINE_DIR)?;
    parts.next()
}

fn owned_manifest(path: &Path, operation: i64) -> bool {
    #[derive(serde::Deserialize)]
    struct Manifest {
        app: String,
        operation: i64,
    }
    if !std::fs::symlink_metadata(path).is_ok_and(|md| md.is_file() && !volume::is_cloud_placeholder(&md)) {
        return false;
    }
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    serde_json::from_reader::<_, Manifest>(std::io::BufReader::new(file))
        .is_ok_and(|m| m.app == "Alight" && m.operation == operation)
}

/// The path really is inside a quarantine batch folder.
fn inside_quarantine(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    !parts.iter().any(|p| *p == ".." || p.is_empty())
        && parts
            .iter()
            .position(|p| *p == QUARANTINE_DIR)
            .is_some_and(|i| parts.len() > i + 2)
}

/// Why a quarantined file may not be the last copy... or None when another copy was found.
enum Check {
    Verified,
    Unverified(String),
}

impl Library {
    fn quarantine_dirs(&self, conn: &Connection, mounts: &HashMap<i64, PathBuf>) -> Result<Vec<QDir>> {
        let roots: Vec<(i64, String)> = {
            let mut st = conn.prepare("SELECT volume_id, rel_path FROM library_root ORDER BY id")?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<Result<_, _>>()?
        };
        let mut out = Vec::new();
        for (vid, rel) in roots {
            let Some(mount) = mounts.get(&vid) else { continue };
            let qroot = paths::join(mount, &rel).join(QUARANTINE_DIR);
            let Ok(rd) = std::fs::read_dir(&qroot) else { continue };
            for e in rd.flatten() {
                if !e.file_type().is_ok_and(|t| t.is_dir()) {
                    continue;
                }
                let (files, odd) = walk_batch(mount, &e.path());
                out.push(QDir {
                    volume_id: vid,
                    name: e.file_name().to_string_lossy().into_owned(),
                    dir: e.path(),
                    files,
                    odd,
                });
            }
        }
        Ok(out)
    }

    /// What is in the quarantine right now, measured on disk for connected drives.
    pub fn quarantine(&self) -> Result<QuarantineView> {
        let conn = self.conn()?;
        let mounts = self.refresh_volumes(&conn)?;
        let labels: HashMap<i64, (String, Option<String>)> = {
            let mut st = conn.prepare("SELECT id, label, last_mount FROM volume")?;
            let rows = st.query_map([], |r| {
                let label: Option<String> = r.get(1)?;
                let mount: Option<String> = r.get(2)?;
                Ok((r.get::<_, i64>(0)?, (label.unwrap_or_default(), mount)))
            })?;
            rows.collect::<Result<_, _>>()?
        };
        let label_of = |vid: i64| {
            let (label, mount) = labels.get(&vid).cloned().unwrap_or_default();
            let mount = mounts
                .get(&vid)
                .map(|m| m.display().to_string())
                .or(mount)
                .unwrap_or_default();
            match (label.is_empty(), mount.is_empty()) {
                (false, false) => format!("{label} ({mount})"),
                (false, true) => label,
                _ => mount,
            }
        };

        struct Acc {
            files: i64,
            bytes: i64,
            vols: Vec<i64>,
            dirs: Vec<String>,
            online: bool,
            stacks: BTreeMap<String, QuarantineStack>,
        }
        impl Acc {
            fn add_file(&mut self, key: String, rel: &str, path: String, size: i64) {
                let stack = self.stacks.entry(key.clone()).or_insert_with(|| QuarantineStack {
                    key,
                    files: Vec::new(),
                    bytes: 0,
                });
                let name = rel.rsplit('/').next().unwrap_or(rel).to_string();
                stack.files.push(QuarantineFile { name, path, size });
                stack.bytes += size;
                self.bytes += size;
                self.files += 1;
            }
        }
        let index = StackIndex::load(&conn)?;
        let mut batches: BTreeMap<String, Acc> = BTreeMap::new();
        let mut per_vol: BTreeMap<i64, (i64, i64)> = BTreeMap::new();
        for d in self.quarantine_dirs(&conn, &mounts)? {
            let bytes: i64 = d.files.iter().map(|f| f.size).sum();
            let acc = batches.entry(d.name.clone()).or_insert(Acc {
                files: 0,
                bytes: 0,
                vols: vec![],
                dirs: vec![],
                online: true,
                stacks: BTreeMap::new(),
            });
            for f in &d.files {
                let key = index.key(&d.name, d.volume_id, &f.rel);
                let path = self.mount_path(&mounts, d.volume_id, &f.rel);
                acc.add_file(key, &f.rel, path, f.size);
            }
            acc.vols.push(d.volume_id);
            acc.dirs.push(d.dir.display().to_string());
            let v = per_vol.entry(d.volume_id).or_default();
            v.0 += d.files.len() as i64;
            v.1 += bytes;
        }
        // Drives that are not connected: only what the index remembers.
        for (&vid, files) in &index.0 {
            if mounts.contains_key(&vid) {
                continue;
            }
            for (rel, file) in files {
                let Some(name) = batch_name(rel) else { continue };
                let acc = batches.entry(name.to_string()).or_insert(Acc {
                    files: 0,
                    bytes: 0,
                    vols: vec![],
                    dirs: vec![],
                    online: false,
                    stacks: BTreeMap::new(),
                });
                acc.online = false;
                acc.add_file(index.key(name, vid, rel), rel, rel.clone(), file.size);
                acc.vols.push(vid);
                let v = per_vol.entry(vid).or_default();
                v.0 += 1;
                v.1 += file.size;
            }
        }

        let mut out = Vec::new();
        for (name, mut acc) in batches {
            // A batch whose files were all put back (undo) leaves only its manifest: nothing to show.
            if acc.files == 0 {
                continue;
            }
            let op_id = name.parse::<i64>().ok();
            type OpRow = (String, String, Option<String>, String);
            let op: Option<OpRow> = match op_id {
                Some(id) => conn
                    .query_row(
                        "SELECT kind, status, note, created_at FROM operation WHERE id = ?1",
                        [id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?,
                None => None,
            };
            acc.vols.sort();
            acc.vols.dedup();
            out.push(QuarantineBatch {
                op_id: op.as_ref().and(op_id),
                name,
                kind: op.as_ref().map(|o| o.0.clone()),
                status: op.as_ref().map(|o| o.1.clone()),
                note: op.as_ref().and_then(|o| o.2.clone()),
                created_at: op.as_ref().map(|o| o.3.clone()),
                files: acc.files,
                bytes: acc.bytes,
                volume_label: acc.vols.iter().map(|v| label_of(*v)).collect::<Vec<_>>().join("、"),
                online: acc.online,
                dirs: acc.dirs,
                stacks: acc.stacks.into_values().collect(),
            });
        }
        out.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.name.cmp(&a.name)));
        let volumes = per_vol
            .into_iter()
            .filter(|(_, (files, _))| *files > 0)
            .map(|(vid, (files, bytes))| VolumeUse {
                label: label_of(vid),
                mount: mounts.get(&vid).map(|m| m.display().to_string()),
                files,
                bytes,
                free_bytes: mounts.get(&vid).and_then(|m| volume::free_space(m)),
            })
            .collect();
        Ok(QuarantineView {
            files: out.iter().map(|b| b.files).sum(),
            bytes: out.iter().map(|b| b.bytes).sum(),
            batches: out,
            volumes,
        })
    }

    /// Is there, right now, another copy of this quarantined file on a connected drive?
    fn purge_check(
        &self,
        conn: &Connection,
        mounts: &HashMap<i64, PathBuf>,
        vid: i64,
        rel: &str,
    ) -> Result<(Option<i64>, Check)> {
        // The file in quarantine, to tell whether it still is what an operation put there.
        let here = mounts.get(&vid).map(|m| paths::join(m, rel));
        const REPLACED: &str = "这个文件放进隔离区之后被改动过，无法确认别处还有相同的一份";

        // 1. A duplicate that was quarantined: an identical file must still be in the library.
        let row: Option<(i64, Option<String>, i64, String, bool)> = conn
            .query_row(
                "SELECT id, content_hash, size, mtime, media_class = 'sidecar' FROM file
                 WHERE volume_id = ?1 AND rel_path = ?2 AND state = 'quarantined'",
                params![vid, rel],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        if let Some((id, hash, size, mtime, sidecar)) = row {
            let Some(path) = here.as_ref() else {
                return Ok((Some(id), Check::Unverified("所在硬盘没有连接".into())));
            };
            if ops::unchanged(path, size, &mtime).is_some()
                || !std::fs::symlink_metadata(path).is_ok_and(|md| md.is_file() && !volume::is_cloud_placeholder(&md))
            {
                return Ok((Some(id), Check::Unverified(REPLACED.into())));
            }
            let Ok(actual) = fsops::hash_file(path) else {
                return Ok((Some(id), Check::Unverified("无法读取文件的内容指纹".into())));
            };
            if hash.as_ref().is_some_and(|hash| hash != &actual) {
                return Ok((Some(id), Check::Unverified(REPLACED.into())));
            }
            let result = match ops::copy_problem(conn, mounts, &HashSet::new(), size, &actual, sidecar)? {
                Some(reason) => Check::Unverified(reason.into()),
                None => Check::Verified,
            };
            return Ok((Some(id), result));
        }

        // 2. Cross-drive moves and their undo. Both files must still match the
        // original copy's hash. Older undo records kept it only on the copy row.
        type ItemRow = (Option<i64>, Option<i64>, String, i64, Option<String>);
        let copy: Option<ItemRow> = conn
            .query_row(
                "SELECT file_id, dst_volume_id, dst_rel, size, hash FROM operation_item
                 WHERE volume_id = ?1 AND aside_rel = ?2 AND action = 'copy' AND status = 'done'
                 UNION ALL
                 SELECT u.file_id, u.volume_id, u.dst_rel, u.size, COALESCE(c.hash, u.hash)
                 FROM operation_item u JOIN operation o ON o.id = u.operation_id
                 LEFT JOIN operation_item c ON c.operation_id = o.undo_of AND c.action = 'copy'
                   AND c.volume_id = u.volume_id AND c.aside_rel = u.src_rel
                   AND c.dst_volume_id = u.dst_volume_id AND c.dst_rel = u.aside_rel
                 WHERE u.dst_volume_id = ?1 AND u.aside_dst_rel = ?2 AND u.action = 'uncopy' AND u.status = 'done'",
                params![vid, rel],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let unverified = |why: &str| Ok((None, Check::Unverified(why.into())));
        let Some((file_id, dvid, drel, size, hash)) = copy else {
            return unverified("不是这个资料库放进隔离区的文件，无法确认来源");
        };
        let Some(hash) = hash else {
            return unverified("复制日志缺少内容指纹，无法确认还有相同的文件");
        };
        if !here.as_ref().is_some_and(|p| fsops::matches_hash(p, size, &hash)) {
            return unverified(REPLACED);
        }

        // Follow later moves using the live index when available.
        let indexed: Option<(i64, String, String)> = conn
            .query_row(
                "SELECT volume_id, rel_path, state FROM file WHERE id = ?1",
                [file_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let (other_vid, other_rel) = match indexed {
            Some((v, rel, state)) if state == "present" => (v, rel),
            Some(_) => return unverified("另一份已不在原来的位置"),
            None => match dvid {
                Some(v) => (v, drel),
                None => return unverified("索引里找不到另一份"),
            },
        };
        let Some(mount) = mounts.get(&other_vid) else {
            return unverified("另一份在没有连接的硬盘上，现在无法确认");
        };
        if inside_quarantine(&other_rel) || !fsops::matches_hash(&paths::join(mount, &other_rel), size, &hash) {
            return unverified("另一份已被改动或无法核对内容指纹");
        }
        Ok((None, Check::Verified))
    }

    /// Plan permanently deleting quarantined files. Nothing is touched; the returned plan lists
    /// every file and its size, and `problems` lists what was left out and why.
    pub fn plan_purge(&self, req: &PurgeRequest) -> Result<OpView> {
        self.plan_purge_filtered(req, None)
    }

    /// Keys always narrow the request, even with `all`. An explicit empty
    /// selection is distinct from a legacy request for entire batches.
    pub fn plan_purge_stacks(&self, req: &PurgeRequest, keys: &[String]) -> Result<OpView> {
        if keys.is_empty() {
            bail!("请选择要清理的素材");
        }
        self.plan_purge_filtered(req, Some(keys))
    }

    fn plan_purge_filtered(&self, req: &PurgeRequest, keys: Option<&[String]>) -> Result<OpView> {
        let mut conn = self.conn()?;
        let mounts = self.refresh_volumes(&conn)?;
        let wanted: HashSet<String> = req.op_ids.iter().map(|i| i.to_string()).collect();
        if !req.all && wanted.is_empty() && keys.is_none() {
            bail!("请选择要清理的批次");
        }
        let selected: HashSet<&str> = keys.unwrap_or_default().iter().map(String::as_str).collect();
        let index = keys.map(|_| StackIndex::load(&conn)).transpose()?;
        let mut unmatched = selected.clone();
        let mut problems = Vec::new();
        // (volume, file, index row, warning)
        let mut chosen: Vec<(i64, QFile, Option<i64>, Option<String>)> = Vec::new();
        let mut found: HashSet<String> = HashSet::new();
        for d in self.quarantine_dirs(&conn, &mounts)? {
            if !req.all && !wanted.is_empty() && !wanted.contains(&d.name) {
                continue;
            }
            found.insert(d.name.clone());
            let mut files = d.files;
            if let Some(index) = &index {
                files.retain(|file| {
                    let key = index.key(&d.name, d.volume_id, &file.rel);
                    unmatched.remove(key.as_str());
                    selected.contains(key.as_str())
                });
                if files.is_empty() {
                    continue;
                }
            }
            let busy: bool = match d.name.parse::<i64>() {
                Ok(id) => conn
                    .query_row(
                        "SELECT status IN ('running', 'planned') FROM operation WHERE id = ?1",
                        [id],
                        |r| r.get(0),
                    )
                    .optional()?
                    .unwrap_or(false),
                Err(_) => false,
            };
            if busy {
                problems.push(Problem {
                    file_id: None,
                    path: d.dir.display().to_string(),
                    reason: "这一批操作还没有执行完，先不清理".into(),
                });
                continue;
            }
            for p in d.odd.into_iter().filter(|_| keys.is_none()) {
                problems.push(Problem {
                    file_id: None,
                    path: p.display().to_string(),
                    reason: "不是普通文件（例如链接），不会删除".into(),
                });
            }
            for f in files {
                let (file_id, check) = self.purge_check(&conn, &mounts, d.volume_id, &f.rel)?;
                match check {
                    Check::Verified => chosen.push((d.volume_id, f, file_id, None)),
                    Check::Unverified(why) if req.include_unverified => {
                        chosen.push((d.volume_id, f, file_id, Some(why)))
                    }
                    Check::Unverified(why) => problems.push(Problem {
                        file_id,
                        path: f.path.display().to_string(),
                        reason: why,
                    }),
                }
            }
        }
        for key in unmatched {
            problems.push(Problem {
                file_id: None,
                path: key.into(),
                reason: "所选素材已不在本次清理范围内或所在硬盘未连接".into(),
            });
        }
        for name in wanted.difference(&found) {
            // Nothing on a connected drive for this batch.
            let offline: i64 = conn.query_row(
                "SELECT COUNT(*) FROM file WHERE state = 'quarantined' AND rel_path LIKE '%' || ?1 || '%'",
                [format!("{QUARANTINE_DIR}/{name}/")],
                |r| r.get(0),
            )?;
            if offline > 0 {
                problems.push(Problem {
                    file_id: None,
                    path: format!("#{name}"),
                    reason: "这一批所在的硬盘没有连接".into(),
                });
            }
        }

        let tx = conn.transaction()?;
        let op = self.new_op(&tx, "purge", None, req.note.as_deref())?;
        for (seq, (vid, f, file_id, warn)) in chosen.iter().enumerate() {
            tx.execute(
                "INSERT INTO operation_item (operation_id, seq, file_id, volume_id, src_rel, dst_rel, size, mtime, action, error)
                 VALUES (?1, ?2, ?3, ?4, ?5, '', ?6, ?7, 'delete', ?8)",
                params![op, seq as i64, file_id, vid, f.rel, f.size, f.mtime, warn],
            )?;
        }
        tx.commit()?;
        let mut v = self.op_view(op)?;
        v.problems = problems;
        Ok(v)
    }

    /// Delete the files of a confirmed purge plan. Called by `execute_op` only.
    pub(crate) fn execute_purge(&self, conn: &mut Connection, mounts: &HashMap<i64, PathBuf>, op: i64) -> Result<()> {
        type Row = (i64, Option<i64>, i64, String, i64, String, String, Option<String>);
        let items: Vec<Row> = {
            // `error` of a planned item is the warning it was planned with (see `plan_purge`).
            let mut st = conn.prepare(
                "SELECT id, file_id, volume_id, src_rel, size, mtime, status, error FROM operation_item
                 WHERE operation_id = ?1 AND action = 'delete' AND status IN ('planned', 'in_progress') ORDER BY seq",
            )?;
            let rows = st.query_map([op], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            })?;
            rows.collect::<Result<_, _>>()?
        };
        for (item, file_id, vid, rel, size, mtime, status, warning) in items {
            // The plan may be old. A file that was planned because another copy existed is only
            // deleted if that is still true now; one the user chose to delete without a confirmed
            // copy (`include_unverified`, it carries a warning) is deleted as planned.
            let still_safe = || -> Result<Option<String>> {
                if warning.is_some() {
                    return Ok(None);
                }
                Ok(match self.purge_check(conn, mounts, vid, &rel)?.1 {
                    Check::Verified => None,
                    Check::Unverified(why) => Some(format!("建立计划之后情况变了，没有删除：{why}")),
                })
            };
            let outcome = purge_one(conn, mounts.get(&vid), item, &rel, size, &mtime, &status, &still_safe);
            let (st, err): (&str, Option<String>) = match outcome {
                Ok(None) => ("done", None),
                Ok(Some(skip)) => ("skipped", Some(skip)),
                Err(e) => ("failed", Some(format!("{e:#}"))),
            };
            if st != "done" {
                conn.execute(
                    "UPDATE operation_item SET status = ?2, error = ?3 WHERE id = ?1",
                    params![item, st, err],
                )?;
                continue;
            }
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE operation_item SET status = 'done', error = NULL WHERE id = ?1",
                [item],
            )?;
            // The operations that put the file here can no longer bring it back.
            tx.execute(
                "UPDATE operation_item SET status = 'purged' WHERE status = 'done' AND operation_id != ?3 AND (
                   (action = 'rename' AND volume_id = ?1 AND dst_rel = ?2)
                   OR (action = 'copy' AND volume_id = ?1 AND aside_rel = ?2)
                   OR (action = 'uncopy' AND dst_volume_id = ?1 AND aside_dst_rel = ?2))",
                params![vid, rel, op],
            )?;
            if let Some(fid) = file_id {
                tx.execute(
                    "DELETE FROM file WHERE id = ?1 AND state = 'quarantined' AND volume_id = ?2 AND rel_path = ?3",
                    params![fid, vid, rel],
                )?;
            }
            tx.commit()?;
        }
        self.finish_purge(conn, mounts, op)
    }

    /// Index and folder housekeeping after deletions (also used for an interrupted purge).
    fn finish_purge(&self, conn: &mut Connection, mounts: &HashMap<i64, PathBuf>, op: i64) -> Result<()> {
        conn.execute(
            "UPDATE operation SET status = 'purged' WHERE status IN ('done', 'partial')
               AND id IN (SELECT operation_id FROM operation_item WHERE status = 'purged')
               AND NOT EXISTS (SELECT 1 FROM operation_item d WHERE d.operation_id = operation.id AND d.status = 'done')",
            [],
        )?;
        conn.execute(
            "DELETE FROM asset WHERE id NOT IN (SELECT asset_id FROM file WHERE asset_id IS NOT NULL)",
            [],
        )?;
        // Only clean directories actually emptied by this purge. A batch number
        // can span multiple roots, and unrelated folders may have a manifest too.
        let mut touched = HashSet::new();
        let mut st = conn.prepare(
            "SELECT volume_id, src_rel FROM operation_item WHERE operation_id = ?1 AND action = 'delete' AND status = 'done'",
        )?;
        let mut rows = st.query([op])?;
        while let Some(row) = rows.next()? {
            let Some(mount) = mounts.get(&row.get::<_, i64>(0)?) else {
                continue;
            };
            let path = paths::join(mount, &row.get::<_, String>(1)?);
            if let Some(dir) = path.ancestors().find(|p| {
                p.parent()
                    .and_then(Path::file_name)
                    .is_some_and(|name| name == QUARANTINE_DIR)
            }) {
                touched.insert(dir.to_path_buf());
            }
        }
        if touched.is_empty() {
            return Ok(());
        }
        for d in self.quarantine_dirs(conn, mounts)? {
            if !touched.contains(&d.dir) || !d.files.is_empty() || !d.odd.is_empty() {
                continue;
            }
            if let Ok(id) = d.name.parse::<i64>() {
                let owned: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM operation WHERE id = ?1 AND kind IN ('quarantine', 'move', 'undo')
                      AND status NOT IN ('planned', 'running'))",
                    [id],
                    |r| r.get(0),
                )?;
                let manifest = d.dir.join("manifest.json");
                if owned && owned_manifest(&manifest, id) {
                    let _ = std::fs::remove_file(manifest);
                }
            }
            remove_empty_dirs(&d.dir);
            if let Some(qroot) = d.dir.parent() {
                // Fails, as it should, while other batches remain.
                let _ = std::fs::remove_dir(qroot);
            }
        }
        Ok(())
    }

    /// A purge that was cut short (crash, power loss, an error part way) is closed, not continued:
    /// files that were already deleted are recorded, the rest stay in quarantine until the user
    /// asks again. `why` is stored with every file that was not deleted.
    pub(crate) fn close_interrupted_purge(&self, op: i64, why: &str) -> Result<()> {
        let mut conn = self.conn()?;
        let mounts = self.refresh_volumes(&conn)?;
        type Row = (i64, Option<i64>, i64, String);
        let items: Vec<Row> = {
            let mut st = conn.prepare(
                "SELECT id, file_id, volume_id, src_rel FROM operation_item
                 WHERE operation_id = ?1 AND status = 'in_progress'",
            )?;
            let rows = st.query_map([op], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            rows.collect::<Result<_, _>>()?
        };
        for (item, file_id, vid, rel) in items {
            let gone = mounts
                .get(&vid)
                .is_some_and(|m| std::fs::symlink_metadata(paths::join(m, &rel)).is_err());
            if gone {
                conn.execute(
                    "UPDATE operation_item SET status = 'done', error = NULL WHERE id = ?1",
                    [item],
                )?;
                conn.execute(
                    "UPDATE operation_item SET status = 'purged' WHERE status = 'done' AND operation_id != ?3 AND (
                       (action = 'rename' AND volume_id = ?1 AND dst_rel = ?2)
                       OR (action = 'copy' AND volume_id = ?1 AND aside_rel = ?2)
                       OR (action = 'uncopy' AND dst_volume_id = ?1 AND aside_dst_rel = ?2))",
                    params![vid, rel, op],
                )?;
                if let Some(fid) = file_id {
                    conn.execute("DELETE FROM file WHERE id = ?1 AND state = 'quarantined'", [fid])?;
                }
            }
        }
        conn.execute(
            "UPDATE operation_item SET status = 'skipped', error = ?2
             WHERE operation_id = ?1 AND status IN ('planned', 'in_progress')",
            params![op, why],
        )?;
        conn.execute(
            "UPDATE operation SET status = 'partial', finished_at = ?2 WHERE id = ?1",
            params![op, now()],
        )?;
        self.finish_purge(&mut conn, &mounts, op)
    }
}

/// Delete one planned file. Ok(None) = deleted (or already gone), Ok(Some(reason)) = left alone.
/// `still_safe` is asked last, right before the deletion, and returns a reason to leave the file.
#[allow(clippy::too_many_arguments)]
fn purge_one(
    conn: &Connection,
    mount: Option<&PathBuf>,
    item: i64,
    rel: &str,
    size: i64,
    mtime: &str,
    status: &str,
    still_safe: &dyn Fn() -> Result<Option<String>>,
) -> Result<Option<String>> {
    let Some(mount) = mount else {
        bail!("硬盘没有连接");
    };
    if !inside_quarantine(rel) {
        bail!("不在隔离区里，拒绝删除");
    }
    let path = paths::join(mount, rel);
    let md = match std::fs::symlink_metadata(&path) {
        Ok(md) => md,
        // Already gone (deleted by hand, or by this purge before an interruption).
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if !md.file_type().is_file() {
        bail!("不是普通文件，拒绝删除");
    }
    if status != "in_progress" {
        if let Some(why) = ops::unchanged(&path, size, mtime) {
            return Ok(Some(why));
        }
    }
    if let Some(why) = still_safe()? {
        return Ok(Some(why));
    }
    ops::journal(conn, item, "in_progress")?;
    if let Err(e) = std::fs::remove_file(&path) {
        // Windows refuses to delete read-only files.
        let mut perms = md.permissions();
        if e.kind() != std::io::ErrorKind::PermissionDenied || !perms.readonly() {
            return Err(anyhow::Error::new(e).context("删除失败"));
        }
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(&path, perms)?;
        std::fs::remove_file(&path).map_err(|e| anyhow::Error::new(e).context("删除失败"))?;
    }
    Ok(None)
}

/// Remove `dir` and the folders in it, as far as they are empty. Never removes files.
fn remove_empty_dirs(dir: &Path) {
    let mut dirs: Vec<PathBuf> = walkdir::WalkDir::new(dir)
        .follow_links(false)
        .contents_first(true)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_dir())
        .map(|e| e.into_path())
        .collect();
    for d in dirs.drain(..) {
        let _ = std::fs::remove_dir(&d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_paths_inside_a_batch_count() {
        assert!(inside_quarantine("Photos/.alight-quarantine/12/2019/a.jpg"));
        assert!(inside_quarantine(".alight-quarantine/3/a.jpg"));
        assert!(!inside_quarantine("Photos/2019/a.jpg"));
        assert!(!inside_quarantine(".alight-quarantine/a.jpg"));
        assert!(!inside_quarantine("Photos/.alight-quarantine/12/../../a.jpg"));
        assert_eq!(batch_name("Photos/.alight-quarantine/12/x/a.jpg"), Some("12"));
        assert_eq!(batch_name("Photos/x/a.jpg"), None);
    }
}
