//! The only module allowed to change the user's media volumes.
//!
//! Every change is an `operation`: planned first (nothing touched), shown to the
//! user, then executed with a write-ahead journal per file, and undoable.
//! "Delete" means moving into `<library folder>/.alight-quarantine/<op id>/...`
//! inside the added folder the file belongs to (same volume, so a rename: instant
//! and space-free). Nothing is ever overwritten.
//!
//! The single exception to "nothing is permanently deleted" is emptying the quarantine
//! (`purge`): planned and listed like any operation, but it needs an explicit
//! confirmation to run and cannot be undone.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::db::now;
use crate::library::Library;
use crate::scanner::fmt_time;
use crate::{dedupe, fsops, paths, volume};

pub const QUARANTINE_DIR: &str = ".alight-quarantine";

#[derive(Serialize, Debug, Clone)]
pub struct PlanItem {
    pub seq: i64,
    /// rename | copy (to another drive, original set aside) | uncopy (undo of copy)
    /// | delete (purge: `src` is removed for good, `dst` is empty)
    pub action: String,
    pub file_id: Option<i64>,
    pub src: String,
    pub dst: String,
    pub size: i64,
    pub status: String,
    /// Why the item failed or was skipped. On a planned `delete` item: a warning that no
    /// other copy of the file could be confirmed.
    pub error: Option<String>,
}

#[derive(Serialize, Debug, Clone)]
pub struct Problem {
    pub file_id: Option<i64>,
    pub path: String,
    pub reason: String,
}

#[derive(Serialize, Debug, Clone)]
pub struct OpView {
    pub id: i64,
    pub kind: String,
    pub status: String,
    pub undo_of: Option<i64>,
    pub note: Option<String>,
    pub created_at: String,
    pub finished_at: Option<String>,
    pub items: Vec<PlanItem>,
    /// Only filled right after planning: files that were left out and why.
    pub problems: Vec<Problem>,
    pub total_bytes: i64,
    pub undoable: bool,
}

#[derive(Serialize, Debug, Clone)]
pub struct OpSummary {
    pub id: i64,
    pub kind: String,
    pub status: String,
    pub undo_of: Option<i64>,
    pub note: Option<String>,
    pub created_at: String,
    pub finished_at: Option<String>,
    pub files: i64,
    pub done: i64,
    pub failed: i64,
    pub bytes: i64,
    pub undoable: bool,
}

/// Counts for one operation, cheap enough to poll while it runs.
#[derive(Serialize, Debug, Clone)]
pub struct OpProgress {
    pub id: i64,
    pub kind: String,
    pub status: String,
    pub files: i64,
    pub done: i64,
    pub failed: i64,
    pub skipped: i64,
    pub bytes: i64,
    pub bytes_done: i64,
}

/// An operation can be undone when it is finished and some of its files are still where it put them.
fn undoable(kind: &str, status: &str, done_items: i64) -> bool {
    !matches!(kind, "undo" | "purge") && matches!(status, "done" | "partial") && done_items > 0
}

#[derive(Debug, Clone)]
struct FileRec {
    id: i64,
    volume_id: i64,
    rel_path: String,
    dir_rel: String,
    name: String,
    size: i64,
    mtime: String,
    asset_id: Option<i64>,
    role: Option<String>,
    state: String,
    content_hash: Option<String>,
}

const FILE_COLS: &str = "id, volume_id, rel_path, dir_rel, name, size, mtime, asset_id, role, state, content_hash";

fn file_rec(r: &rusqlite::Row) -> rusqlite::Result<FileRec> {
    Ok(FileRec {
        id: r.get(0)?,
        volume_id: r.get(1)?,
        rel_path: r.get(2)?,
        dir_rel: r.get(3)?,
        name: r.get(4)?,
        size: r.get(5)?,
        mtime: r.get(6)?,
        asset_id: r.get(7)?,
        role: r.get(8)?,
        state: r.get(9)?,
        content_hash: r.get(10)?,
    })
}

fn load_file(conn: &Connection, id: i64) -> Result<Option<FileRec>> {
    Ok(conn
        .query_row(&format!("SELECT {FILE_COLS} FROM file WHERE id = ?1"), [id], file_rec)
        .optional()?)
}

fn asset_files(conn: &Connection, asset_id: i64) -> Result<Vec<FileRec>> {
    let mut st = conn.prepare(&format!(
        "SELECT {FILE_COLS} FROM file WHERE asset_id = ?1 AND state = 'present' ORDER BY id"
    ))?;
    let rows = st.query_map([asset_id], file_rec)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// "IMG_0001.HEIC" -> "IMG_0001 (2).HEIC"; "IMG_0001.JPG.json" -> "IMG_0001 (2).JPG.json".
pub fn with_suffix(name: &str, k: u32) -> String {
    if k == 0 {
        return name.to_string();
    }
    match name.find('.') {
        Some(i) if i > 0 => format!("{} ({k}){}", &name[..i], &name[i..]),
        _ => format!("{name} ({k})"),
    }
}

/// The library root (on the same volume) that contains `rel`, deepest first.
fn root_for(conn: &Connection, volume_id: i64, rel: &str) -> Result<Option<i64>> {
    let mut st = conn.prepare("SELECT id, rel_path FROM library_root WHERE volume_id = ?1")?;
    let roots: Vec<(i64, String)> = st
        .query_map([volume_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(roots
        .into_iter()
        .filter(|(_, r)| r.is_empty() || rel == r || rel.starts_with(&format!("{r}/")))
        .max_by_key(|(_, r)| r.len())
        .map(|(id, _)| id))
}

struct Item {
    id: i64,
    file_id: Option<i64>,
    volume_id: i64,
    src_rel: String,
    dst_rel: String,
    size: i64,
    mtime: String,
    status: String,
    action: String,
    dst_volume_id: Option<i64>,
    aside_rel: Option<String>,
    aside_dst_rel: Option<String>,
    hash: Option<String>,
}

enum Outcome {
    Done,
    Skipped(String),
    Failed(String),
}

pub(crate) fn journal(conn: &Connection, item: i64, status: &str) -> Result<()> {
    conn.execute(
        "UPDATE operation_item SET status = ?2, error = NULL WHERE id = ?1",
        params![item, status],
    )?;
    Ok(())
}

/// The source must still be the file that was planned.
pub(crate) fn unchanged(path: &Path, size: i64, mtime: &str) -> Option<String> {
    match std::fs::metadata(path) {
        Ok(m) => {
            let mt = m.modified().map(fmt_time).unwrap_or_default();
            (m.len() as i64 != size || mt != mtime).then(|| "文件在建立计划后被改动过".to_string())
        }
        Err(_) => Some("原文件已不存在".into()),
    }
}

fn ensure_parent(p: &Path) -> Result<()> {
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("无法创建文件夹 {}", parent.display()))?;
    }
    Ok(())
}

fn partial_path(dst: &Path) -> PathBuf {
    let mut s = dst.as_os_str().to_owned();
    s.push(".alight-partial");
    PathBuf::from(s)
}

/// Where a file goes when set aside by operation `op`: the quarantine folder inside the
/// added folder (on the same volume) that holds it.
fn quarantine_path(conn: &Connection, volume_id: i64, rel: &str, op: i64) -> Result<String> {
    let root_id = root_for(conn, volume_id, rel)?.context("文件不在任何已添加的素材文件夹里")?;
    let root: String = conn.query_row("SELECT rel_path FROM library_root WHERE id = ?1", [root_id], |r| {
        r.get(0)
    })?;
    Ok(if root.is_empty() {
        format!("{QUARANTINE_DIR}/{op}/{rel}")
    } else {
        let inner = rel.strip_prefix(&format!("{root}/")).unwrap_or(rel);
        format!("{root}/{QUARANTINE_DIR}/{op}/{inner}")
    })
}

impl Library {
    pub(crate) fn new_op(
        &self,
        conn: &Connection,
        kind: &str,
        undo_of: Option<i64>,
        note: Option<&str>,
    ) -> Result<i64> {
        conn.execute(
            "INSERT INTO operation (kind, status, undo_of, note, created_at) VALUES (?1, 'planned', ?2, ?3, ?4)",
            params![kind, undo_of, note, now()],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub(crate) fn mount_path(&self, mounts: &HashMap<i64, PathBuf>, volume_id: i64, rel: &str) -> String {
        match mounts.get(&volume_id) {
            Some(m) => paths::join(m, rel).to_string_lossy().into_owned(),
            None => rel.to_string(),
        }
    }

    /// Plan moving files into their volume's quarantine. Companion files (the
    /// sidecars of the same photo) come along; a file whose asset has other
    /// non-sidecar files (e.g. the video half of a Live Photo) is refused unless
    /// those are selected too. With `keep_one_copy`, at least one identical copy
    /// must stay outside the plan.
    pub fn plan_quarantine(&self, file_ids: &[i64], keep_one_copy: bool, note: Option<&str>) -> Result<OpView> {
        let mut conn = self.conn()?;
        let mounts = self.refresh_volumes(&conn)?;
        let mut problems = Vec::new();
        let requested: HashSet<i64> = file_ids.iter().copied().collect();

        // Expand to whole assets and validate.
        let mut chosen: Vec<FileRec> = Vec::new();
        let mut seen_assets = HashSet::new();
        let mut seen_files = HashSet::new();
        for &id in file_ids {
            let Some(f) = load_file(&conn, id)? else {
                problems.push(Problem {
                    file_id: Some(id),
                    path: String::new(),
                    reason: "索引里没有这个文件".into(),
                });
                continue;
            };
            let path = self.mount_path(&mounts, f.volume_id, &f.rel_path);
            if f.state != "present" {
                problems.push(Problem {
                    file_id: Some(id),
                    path,
                    reason: "文件已不在原位置".into(),
                });
                continue;
            }
            if !mounts.contains_key(&f.volume_id) {
                problems.push(Problem {
                    file_id: Some(id),
                    path,
                    reason: "所在硬盘没有连接".into(),
                });
                continue;
            }
            let group = match f.asset_id {
                Some(a) if seen_assets.insert(a) => asset_files(&conn, a)?,
                Some(_) => continue,
                None => vec![f.clone()],
            };
            let missing: Vec<&FileRec> = group
                .iter()
                .filter(|g| g.role.as_deref() != Some("sidecar") && !requested.contains(&g.id))
                .collect();
            if !missing.is_empty() {
                problems.push(Problem {
                    file_id: Some(id),
                    path,
                    reason: format!(
                        "和 {} 属于同一组（如 LivePhoto 或 RAW+JPG），需要一起选中",
                        missing.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join("、")
                    ),
                });
                continue;
            }
            for g in group {
                if seen_files.insert(g.id) {
                    chosen.push(g);
                }
            }
        }

        if keep_one_copy {
            let chosen_ids: HashSet<i64> = chosen.iter().map(|f| f.id).collect();
            let mut refused_assets = HashSet::new();
            for f in chosen.iter().filter(|f| f.role.as_deref() != Some("sidecar")) {
                let path = self.mount_path(&mounts, f.volume_id, &f.rel_path);
                let Some(h) = &f.content_hash else {
                    problems.push(Problem {
                        file_id: Some(f.id),
                        path,
                        reason: "还没有确认它和其他文件完全相同".into(),
                    });
                    refused_assets.insert(f.asset_id.unwrap_or(-f.id));
                    continue;
                };
                let others: Vec<i64> = {
                    let mut st = conn.prepare("SELECT id FROM file WHERE content_hash = ?1 AND state = 'present'")?;
                    let rows = st.query_map([h], |r| r.get(0))?;
                    rows.collect::<Result<_, _>>()?
                };
                if !others.iter().any(|o| !chosen_ids.contains(o)) {
                    problems.push(Problem {
                        file_id: Some(f.id),
                        path,
                        reason: "这是最后一份，至少要保留一份".into(),
                    });
                    refused_assets.insert(f.asset_id.unwrap_or(-f.id));
                }
            }
            chosen.retain(|f| !refused_assets.contains(&f.asset_id.unwrap_or(-f.id)));
        }

        let root_rels: HashMap<i64, String> = {
            let mut st =
                conn.prepare("SELECT r.rel_path FROM file f JOIN library_root r ON r.id = f.root_id WHERE f.id = ?1")?;
            let mut m = HashMap::new();
            for f in &chosen {
                m.insert(f.id, st.query_row([f.id], |r| r.get::<_, String>(0))?);
            }
            m
        };
        let tx = conn.transaction()?;
        let op = self.new_op(&tx, "quarantine", None, note)?;
        for (seq, f) in chosen.iter().enumerate() {
            // Quarantine lives inside the added folder the file belongs to.
            let root = &root_rels[&f.id];
            let (qdir, inner) = if root.is_empty() {
                (format!("{QUARANTINE_DIR}/{op}"), f.rel_path.as_str())
            } else {
                let inner = f.rel_path.strip_prefix(&format!("{root}/")).unwrap_or(&f.rel_path);
                (format!("{root}/{QUARANTINE_DIR}/{op}"), inner)
            };
            let dst = format!("{qdir}/{inner}");
            tx.execute(
                "INSERT INTO operation_item (operation_id, seq, file_id, volume_id, src_rel, dst_rel, size, mtime)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![op, seq as i64, f.id, f.volume_id, f.rel_path, dst, f.size, f.mtime],
            )?;
        }
        tx.commit()?;
        let mut v = self.op_view(op)?;
        v.problems = problems;
        Ok(v)
    }

    /// Plan moving whole assets (with RAW, Live Photo video, sidecars) into `dest`,
    /// which must be inside an added library folder on the same drive.
    pub fn plan_move(&self, asset_ids: &[i64], dest: &Path, note: Option<&str>) -> Result<OpView> {
        let mut conn = self.conn()?;
        let mounts = self.refresh_volumes(&conn)?;
        let mut problems = Vec::new();

        // Resolve the destination through its nearest existing ancestor.
        let mut probe = dest.to_path_buf();
        while !probe.exists() {
            probe = probe.parent().context("目标文件夹无效")?.to_path_buf();
        }
        if !probe.is_dir() {
            bail!("目标不是文件夹: {}", probe.display());
        }
        let vinfo = volume::identify(&probe)?;
        let dest_vid: i64 = conn
            .query_row("SELECT id FROM volume WHERE volume_key = ?1", [&vinfo.key], |r| {
                r.get(0)
            })
            .optional()?
            .context("目标文件夹不在任何已添加的素材文件夹里")?;
        let canon = crate::library::strip_verbatim(&std::fs::canonicalize(&probe)?);
        let mut dest_full = canon.clone();
        if let Ok(rest) = dest.strip_prefix(&probe) {
            dest_full.push(rest);
        }
        let dest_rel = paths::to_rel(&vinfo.mount, &dest_full).context("目标路径无效")?;
        if dest_rel.split('/').any(|p| p.eq_ignore_ascii_case(QUARANTINE_DIR)) {
            bail!("不能移动到隔离区里");
        }
        if root_for(&conn, dest_vid, &dest_rel)?.is_none() {
            bail!("目标文件夹必须在已添加的素材文件夹里，这样移动后仍能被索引");
        }

        let mut taken: HashSet<String> = HashSet::new();
        let mut items: Vec<(FileRec, String)> = Vec::new();
        for &aid in asset_ids {
            let files = asset_files(&conn, aid)?;
            let Some(first) = files.first() else {
                problems.push(Problem {
                    file_id: None,
                    path: format!("#{aid}"),
                    reason: "没有可移动的文件".into(),
                });
                continue;
            };
            let path = self.mount_path(&mounts, first.volume_id, &first.rel_path);
            if files.iter().any(|f| !mounts.contains_key(&f.volume_id)) {
                problems.push(Problem {
                    file_id: Some(first.id),
                    path,
                    reason: "所在硬盘没有连接".into(),
                });
                continue;
            }
            if files.iter().any(|f| f.volume_id != dest_vid && f.state != "present") {
                problems.push(Problem {
                    file_id: Some(first.id),
                    path,
                    reason: "文件状态不对，无法复制".into(),
                });
                continue;
            }
            if files.iter().all(|f| f.dir_rel == dest_rel) {
                problems.push(Problem {
                    file_id: Some(first.id),
                    path,
                    reason: "已经在目标文件夹里".into(),
                });
                continue;
            }
            // One suffix for the whole asset so paired files keep matching names.
            let mount = &mounts[&dest_vid];
            let mut k = 0u32;
            let names = loop {
                let names: Vec<String> = files
                    .iter()
                    .map(|f| {
                        let n = with_suffix(&f.name, k);
                        if dest_rel.is_empty() {
                            n
                        } else {
                            format!("{dest_rel}/{n}")
                        }
                    })
                    .collect();
                let free = names
                    .iter()
                    .all(|n| !taken.contains(&n.to_lowercase()) && !paths::join(mount, n).exists());
                if free {
                    break names;
                }
                k += 1;
                if k > 999 {
                    bail!("无法为 {} 找到不重名的文件名", first.name);
                }
            };
            for (f, n) in files.into_iter().zip(names) {
                taken.insert(n.to_lowercase());
                items.push((f, n));
            }
        }

        // Copies to another drive need room there (with a 1 GiB margin).
        let copy_bytes: i64 = items
            .iter()
            .filter(|(f, _)| f.volume_id != dest_vid)
            .map(|(f, _)| f.size)
            .sum();
        if copy_bytes > 0 {
            if let Some(free) = volume::free_space(&probe) {
                if copy_bytes as u64 + (1 << 30) > free {
                    bail!(
                        "目标硬盘空间不够：需要复制 {:.1} GB，只剩 {:.1} GB",
                        copy_bytes as f64 / 1e9,
                        free as f64 / 1e9
                    );
                }
            }
        }

        let tx = conn.transaction()?;
        let op = self.new_op(&tx, "move", None, note)?;
        for (seq, (f, dst)) in items.iter().enumerate() {
            if f.volume_id == dest_vid {
                tx.execute(
                    "INSERT INTO operation_item (operation_id, seq, file_id, volume_id, src_rel, dst_rel, size, mtime)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![op, seq as i64, f.id, f.volume_id, f.rel_path, dst, f.size, f.mtime],
                )?;
            } else {
                let aside = quarantine_path(&tx, f.volume_id, &f.rel_path, op)?;
                tx.execute(
                    "INSERT INTO operation_item (operation_id, seq, file_id, volume_id, src_rel, dst_rel, size, mtime,
                       action, dst_volume_id, aside_rel)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'copy', ?9, ?10)",
                    params![
                        op,
                        seq as i64,
                        f.id,
                        f.volume_id,
                        f.rel_path,
                        dst,
                        f.size,
                        f.mtime,
                        dest_vid,
                        aside
                    ],
                )?;
            }
        }
        tx.commit()?;
        let mut v = self.op_view(op)?;
        v.problems = problems;
        Ok(v)
    }

    pub fn op_view(&self, op: i64) -> Result<OpView> {
        let conn = self.conn()?;
        let mounts = self.refresh_volumes(&conn)?;
        type Head = (String, String, Option<i64>, Option<String>, String, Option<String>);
        let (kind, status, undo_of, note, created_at, finished_at): Head = conn.query_row(
            "SELECT kind, status, undo_of, note, created_at, finished_at FROM operation WHERE id = ?1",
            [op],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )?;
        let mut st = conn.prepare(
            "SELECT seq, file_id, volume_id, src_rel, dst_rel, size, status, error, action, dst_volume_id, aside_rel
             FROM operation_item WHERE operation_id = ?1 ORDER BY seq",
        )?;
        let items: Vec<PlanItem> = st
            .query_map([op], |r| {
                let vid: i64 = r.get(2)?;
                let src: String = r.get(3)?;
                let dst: String = r.get(4)?;
                let action: String = r.get(8)?;
                let dst_vid: Option<i64> = r.get(9)?;
                let aside: Option<String> = r.get(10)?;
                // For an undo of a copy, show the copy being put away as the source.
                let (src_vid, src_rel, dst_vid) = match action.as_str() {
                    "copy" => (vid, src, dst_vid.unwrap_or(vid)),
                    "uncopy" => (dst_vid.unwrap_or(vid), aside.unwrap_or(src), vid),
                    _ => (vid, src, vid),
                };
                let dst = match action.as_str() {
                    "delete" => String::new(),
                    _ => self.mount_path(&mounts, dst_vid, &dst),
                };
                Ok(PlanItem {
                    seq: r.get(0)?,
                    action,
                    file_id: r.get(1)?,
                    src: self.mount_path(&mounts, src_vid, &src_rel),
                    dst,
                    size: r.get(5)?,
                    status: r.get(6)?,
                    error: r.get(7)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        let total_bytes = items.iter().map(|i| i.size).sum();
        let done = items.iter().filter(|i| i.status == "done").count() as i64;
        Ok(OpView {
            undoable: undoable(&kind, &status, done),
            id: op,
            kind,
            status,
            undo_of,
            note,
            created_at,
            finished_at,
            items,
            problems: vec![],
            total_bytes,
        })
    }

    pub fn list_ops(&self, limit: i64) -> Result<Vec<OpSummary>> {
        let conn = self.conn()?;
        let mut st = conn.prepare(
            "SELECT o.id, o.kind, o.status, o.undo_of, o.note, o.created_at, o.finished_at,
                    COUNT(i.id), SUM(i.status = 'done'), SUM(i.status = 'failed'), COALESCE(SUM(i.size), 0)
             FROM operation o LEFT JOIN operation_item i ON i.operation_id = o.id
             WHERE o.status != 'discarded'
             GROUP BY o.id ORDER BY o.id DESC LIMIT ?1",
        )?;
        let rows = st.query_map([limit], |r| {
            let kind: String = r.get(1)?;
            let status: String = r.get(2)?;
            let done = r.get::<_, Option<i64>>(8)?.unwrap_or(0);
            Ok(OpSummary {
                undoable: undoable(&kind, &status, done),
                id: r.get(0)?,
                kind,
                status,
                undo_of: r.get(3)?,
                note: r.get(4)?,
                created_at: r.get(5)?,
                finished_at: r.get(6)?,
                files: r.get(7)?,
                done,
                failed: r.get::<_, Option<i64>>(9)?.unwrap_or(0),
                bytes: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// How far one operation is. Reads only that operation's rows.
    pub fn op_progress(&self, op: i64) -> Result<OpProgress> {
        let conn = self.conn()?;
        let (kind, status): (String, String) =
            conn.query_row("SELECT kind, status FROM operation WHERE id = ?1", [op], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        Ok(conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(status = 'done'), 0), COALESCE(SUM(status = 'failed'), 0),
                    COALESCE(SUM(status = 'skipped'), 0), COALESCE(SUM(size), 0),
                    COALESCE(SUM(CASE WHEN status = 'done' THEN size END), 0)
             FROM operation_item WHERE operation_id = ?1",
            [op],
            |r| {
                Ok(OpProgress {
                    id: op,
                    kind,
                    status,
                    files: r.get(0)?,
                    done: r.get(1)?,
                    failed: r.get(2)?,
                    skipped: r.get(3)?,
                    bytes: r.get(4)?,
                    bytes_done: r.get(5)?,
                })
            },
        )?)
    }

    /// Drop a plan that was never executed.
    pub fn discard_op(&self, op: i64) -> Result<()> {
        let conn = self.conn()?;
        let n = conn.execute(
            "UPDATE operation SET status = 'discarded' WHERE id = ?1 AND status = 'planned'",
            [op],
        )?;
        if n == 0 {
            bail!("只能取消还没执行的计划");
        }
        Ok(())
    }

    /// Execute (or resume) an operation. Each file: verify it is unchanged since
    /// planning, journal `in_progress`, rename without overwrite, journal `done`.
    pub fn execute_op(&self, op: i64) -> Result<OpView> {
        self.execute_op_confirmed(op, false)
    }

    /// `confirm_permanent_delete` must be true to run a purge; it has no effect on other operations.
    pub fn execute_op_confirmed(&self, op: i64, confirm_permanent_delete: bool) -> Result<OpView> {
        if self.progress.snapshot().running {
            bail!("正在扫描，请等扫描结束后再执行");
        }
        let _guard = self.ops_lock.lock().unwrap();
        let mut conn = self.conn()?;
        let mounts = self.refresh_volumes(&conn)?;
        let (kind, status, undo_of): (String, String, Option<i64>) =
            conn.query_row("SELECT kind, status, undo_of FROM operation WHERE id = ?1", [op], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
        if !matches!(status.as_str(), "planned" | "running") {
            bail!("这个操作已经执行过了（状态：{status}）");
        }
        // What a successful item does to the file's state in the index.
        let effective = match (kind.as_str(), undo_of) {
            ("undo", Some(orig)) => {
                let k: String = conn.query_row("SELECT kind FROM operation WHERE id = ?1", [orig], |r| r.get(0))?;
                format!("undo_{k}")
            }
            _ => kind.clone(),
        };
        if kind == "purge" {
            if !confirm_permanent_delete {
                bail!("清空隔离区会永久删除文件，需要明确确认后才能执行");
            }
            if status != "planned" {
                bail!("这次清理已经开始过，请重新建立清理计划");
            }
            conn.execute("UPDATE operation SET status = 'running' WHERE id = ?1", [op])?;
            if let Err(e) = self.execute_purge(&mut conn, &mounts, op) {
                // Never leave a purge "running": record what was deleted, keep the rest in quarantine.
                drop(conn);
                if let Err(e2) = self.close_interrupted_purge(op, "清理中途出错，这个文件没有删除") {
                    // Still marked running; `recover_ops` closes it at the next start.
                    tracing::error!("could not close purge {op} after an error: {e2:#}");
                }
                return Err(e.context("清理中途出错，已经停下；没有删除的文件仍在隔离区，可以重新建立清理计划"));
            }
            let failed: i64 = conn.query_row(
                "SELECT COUNT(*) FROM operation_item WHERE operation_id = ?1 AND status != 'done'",
                [op],
                |r| r.get(0),
            )?;
            conn.execute(
                "UPDATE operation SET status = ?2, finished_at = ?3 WHERE id = ?1",
                params![op, if failed == 0 { "done" } else { "partial" }, now()],
            )?;
            dedupe::run(&mut conn, &mounts, &self.progress)?;
            drop(_guard);
            return self.op_view(op);
        }
        conn.execute("UPDATE operation SET status = 'running' WHERE id = ?1", [op])?;

        let items: Vec<Item> = {
            let mut st = conn.prepare(
                "SELECT id, file_id, volume_id, src_rel, dst_rel, size, mtime, status, action, dst_volume_id,
                        aside_rel, aside_dst_rel, hash
                 FROM operation_item WHERE operation_id = ?1 AND status IN ('planned', 'in_progress') ORDER BY seq",
            )?;
            let rows = st.query_map([op], |r| {
                Ok(Item {
                    id: r.get(0)?,
                    file_id: r.get(1)?,
                    volume_id: r.get(2)?,
                    src_rel: r.get(3)?,
                    dst_rel: r.get(4)?,
                    size: r.get(5)?,
                    mtime: r.get(6)?,
                    status: r.get(7)?,
                    action: r.get(8)?,
                    dst_volume_id: r.get(9)?,
                    aside_rel: r.get(10)?,
                    aside_dst_rel: r.get(11)?,
                    hash: r.get(12)?,
                })
            })?;
            rows.collect::<Result<_, _>>()?
        };

        if kind == "quarantine" || items.iter().any(|i| i.action != "rename") {
            self.write_quarantine_manifest(&conn, &mounts, op)?;
        }

        let mut dirty: BTreeSet<(i64, String)> = BTreeSet::new();
        for it in &items {
            let result = match it.action.as_str() {
                "copy" => self.exec_copy(&conn, &mounts, it),
                "uncopy" => self.exec_uncopy(&conn, &mounts, it),
                _ => self.exec_rename(&conn, &mounts, it),
            };
            let outcome = match result {
                Ok(o) => o,
                Err(e) => Outcome::Failed(format!("{e:#}")),
            };
            let (status, err) = match &outcome {
                Outcome::Done => ("done", None),
                Outcome::Skipped(m) => ("skipped", Some(m.as_str())),
                Outcome::Failed(m) => ("failed", Some(m.as_str())),
            };
            if !matches!(outcome, Outcome::Done) {
                conn.execute(
                    "UPDATE operation_item SET status = ?2, error = ?3 WHERE id = ?1",
                    params![it.id, status, err],
                )?;
                continue;
            }

            // Record the new location in the same transaction as the journal entry.
            let (new_vid, new_rel) = match it.action.as_str() {
                "copy" => (it.dst_volume_id.unwrap_or(it.volume_id), it.dst_rel.clone()),
                _ => (it.volume_id, it.dst_rel.clone()),
            };
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE operation_item SET status = 'done', error = NULL WHERE id = ?1",
                [it.id],
            )?;
            if let Some(fid) = it.file_id {
                let name = new_rel.rsplit('/').next().unwrap_or(&new_rel).to_string();
                let (stem, _) = paths::split_name(&name);
                let dir = paths::parent_rel(&new_rel).to_string();
                let state = match effective.as_str() {
                    "quarantine" => "quarantined",
                    _ => "present",
                };
                let root = if state == "present" {
                    root_for(&tx, new_vid, &new_rel)?
                } else {
                    None
                };
                // A copy is a new file on disk with its own file ID.
                let disk_id = if new_vid != it.volume_id || it.action == "uncopy" {
                    mounts.get(&new_vid).and_then(|m| {
                        let p = paths::join(m, &new_rel);
                        std::fs::metadata(&p).ok().and_then(|md| volume::file_id(&p, &md))
                    })
                } else {
                    None
                };
                let (old_vid, old_dir): (i64, String) =
                    tx.query_row("SELECT volume_id, dir_rel FROM file WHERE id = ?1", [fid], |r| {
                        Ok((r.get(0)?, r.get(1)?))
                    })?;
                tx.execute(
                    "UPDATE file SET volume_id = ?2, rel_path = ?3, dir_rel = ?4, name = ?5, stem_lower = ?6, state = ?7,
                       root_id = COALESCE(?8, root_id), file_id = COALESCE(?9, file_id) WHERE id = ?1",
                    params![fid, new_vid, new_rel, dir, name, stem, state, root, disk_id],
                )?;
                dirty.insert((old_vid, old_dir));
                dirty.insert((new_vid, dir));
            }
            tx.commit()?;
        }

        let failed: i64 = conn.query_row(
            "SELECT COUNT(*) FROM operation_item WHERE operation_id = ?1 AND status IN ('failed', 'planned', 'in_progress')",
            [op],
            |r| r.get(0),
        )?;
        let final_status = if failed == 0 { "done" } else { "partial" };
        conn.execute(
            "UPDATE operation SET status = ?2, finished_at = ?3 WHERE id = ?1",
            params![op, final_status, now()],
        )?;
        if let (Some(orig), "done") = (undo_of, final_status) {
            conn.execute("UPDATE operation SET status = 'undone' WHERE id = ?1", [orig])?;
        }

        // Keep assets and duplicate groups in step with the new layout.
        for (vid, dir) in &dirty {
            if !dir.split('/').any(|p| p == QUARANTINE_DIR) {
                self.regroup_dir(&mut conn, mounts.get(vid).map(PathBuf::as_path), *vid, dir)?;
            }
        }
        dedupe::run(&mut conn, &mounts, &self.progress)?;
        drop(_guard);
        self.op_view(op)
    }

    fn mount<'a>(&self, mounts: &'a HashMap<i64, PathBuf>, vid: i64) -> Result<&'a PathBuf> {
        mounts.get(&vid).context("硬盘没有连接")
    }

    /// Same-volume rename, never overwriting.
    fn exec_rename(&self, conn: &Connection, mounts: &HashMap<i64, PathBuf>, it: &Item) -> Result<Outcome> {
        let mount = self.mount(mounts, it.volume_id)?;
        let src = paths::join(mount, &it.src_rel);
        let dst = paths::join(mount, &it.dst_rel);
        if it.status == "in_progress" {
            // Interrupted last time: look at the disk to see how far it got.
            match (src.exists(), dst.exists()) {
                (false, true) => return Ok(Outcome::Done),
                (true, false) => {}
                (true, true) => return Ok(Outcome::Failed("原位置和目标位置都有文件，请手动检查".into())),
                (false, false) => return Ok(Outcome::Failed("原位置和目标位置都找不到文件".into())),
            }
        }
        if let Some(why) = unchanged(&src, it.size, &it.mtime) {
            return Ok(Outcome::Skipped(why));
        }
        if dst.exists() {
            return Ok(Outcome::Skipped("目标位置已有同名文件".into()));
        }
        ensure_parent(&dst)?;
        journal(conn, it.id, "in_progress")?;
        fsops::rename_noreplace(&src, &dst).context("移动失败")?;
        Ok(Outcome::Done)
    }

    /// Cross-volume move: copy to the other drive, verify by hash, then set the original aside
    /// in its own drive's quarantine. Nothing is deleted.
    fn exec_copy(&self, conn: &Connection, mounts: &HashMap<i64, PathBuf>, it: &Item) -> Result<Outcome> {
        let src_mount = self.mount(mounts, it.volume_id)?;
        let dst_mount = self.mount(mounts, it.dst_volume_id.context("missing target drive")?)?;
        let src = paths::join(src_mount, &it.src_rel);
        let aside = paths::join(src_mount, it.aside_rel.as_deref().context("missing aside path")?);
        let dst = paths::join(dst_mount, &it.dst_rel);
        let tmp = partial_path(&dst);

        if it.status == "in_progress" {
            match (src.exists(), aside.exists(), dst.exists()) {
                (false, true, true) => return Ok(Outcome::Done),
                (true, false, true) => {
                    // Copied but the original was not set aside yet: check the copy, then finish.
                    let ok = it
                        .hash
                        .as_deref()
                        .is_some_and(|h| fsops::hash_file(&dst).map(|d| d == h).unwrap_or(false));
                    if !ok {
                        return Ok(Outcome::Failed("目标位置的副本无法确认完整，请手动检查".into()));
                    }
                    ensure_parent(&aside)?;
                    fsops::rename_noreplace(&src, &aside).context("复制完成，但无法把原文件移入隔离区")?;
                    return Ok(Outcome::Done);
                }
                (true, false, false) => {
                    let _ = std::fs::remove_file(&tmp); // our own partial copy
                }
                _ => return Ok(Outcome::Failed("中断后的状态无法自动判断，请手动检查".into())),
            }
        }
        if let Some(why) = unchanged(&src, it.size, &it.mtime) {
            return Ok(Outcome::Skipped(why));
        }
        if dst.exists() {
            return Ok(Outcome::Skipped("目标位置已有同名文件".into()));
        }
        if aside.exists() {
            return Ok(Outcome::Failed("隔离区里已有同名文件".into()));
        }
        ensure_parent(&dst)?;
        ensure_parent(&aside)?;
        journal(conn, it.id, "in_progress")?;
        let hash = fsops::copy_verified(&src, &tmp).context("复制失败")?;
        conn.execute(
            "UPDATE operation_item SET hash = ?2 WHERE id = ?1",
            params![it.id, hash],
        )?;
        if let Err(e) = fsops::rename_noreplace(&tmp, &dst) {
            let _ = std::fs::remove_file(&tmp);
            return Err(anyhow::Error::new(e).context("无法放到目标位置"));
        }
        fsops::rename_noreplace(&src, &aside).context("复制完成，但无法把原文件移入隔离区")?;
        Ok(Outcome::Done)
    }

    /// Undo of a copy: put the original back, then set the copy aside on its drive.
    fn exec_uncopy(&self, conn: &Connection, mounts: &HashMap<i64, PathBuf>, it: &Item) -> Result<Outcome> {
        let orig_mount = self.mount(mounts, it.volume_id)?;
        let copy_vid = it.dst_volume_id.context("missing copy drive")?;
        let copy_mount = self.mount(mounts, copy_vid)?;
        let aside = paths::join(orig_mount, &it.src_rel);
        let orig = paths::join(orig_mount, &it.dst_rel);
        let copy = paths::join(copy_mount, it.aside_rel.as_deref().context("missing copy path")?);
        let copy_aside = paths::join(
            copy_mount,
            it.aside_dst_rel.as_deref().context("missing copy aside path")?,
        );

        let restored = !aside.exists() && orig.exists();
        let copy_put_away = !copy.exists() && copy_aside.exists();
        if it.status == "in_progress" && restored && copy_put_away {
            return Ok(Outcome::Done);
        }
        if !restored {
            if !aside.exists() {
                return Ok(Outcome::Failed("隔离区里找不到原文件".into()));
            }
            if orig.exists() {
                return Ok(Outcome::Skipped("原位置已有同名文件".into()));
            }
            ensure_parent(&orig)?;
            journal(conn, it.id, "in_progress")?;
            fsops::rename_noreplace(&aside, &orig).context("无法把原文件放回原处")?;
        }
        if !copy_put_away {
            if copy.exists() {
                ensure_parent(&copy_aside)?;
                journal(conn, it.id, "in_progress")?;
                fsops::rename_noreplace(&copy, &copy_aside).context("原文件已放回，但无法把副本移入隔离区")?;
            }
        }
        Ok(Outcome::Done)
    }

    /// Reverse the finished items of an operation, newest first.
    pub fn undo_op(&self, op: i64) -> Result<OpView> {
        let mut conn = self.conn()?;
        let (kind, status): (String, String) =
            conn.query_row("SELECT kind, status FROM operation WHERE id = ?1", [op], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        if kind == "undo" {
            bail!("撤销操作本身不能再撤销");
        }
        if kind == "purge" {
            bail!("清空隔离区是永久删除，无法撤销");
        }
        if status == "purged" {
            bail!("这次操作放进隔离区的文件已经被永久删除，无法撤销");
        }
        if !matches!(status.as_str(), "done" | "partial") {
            bail!("这个操作不能撤销（状态：{status}）");
        }
        let pending: Option<i64> = conn
            .query_row(
                "SELECT id FROM operation WHERE undo_of = ?1 AND status IN ('planned', 'running')",
                [op],
                |r| r.get(0),
            )
            .optional()?;
        let undo = match pending {
            Some(u) => u,
            None => {
                let tx = conn.transaction()?;
                let u = self.new_op(&tx, "undo", Some(op), None)?;
                type Done = (
                    Option<i64>,
                    i64,
                    String,
                    String,
                    i64,
                    String,
                    String,
                    Option<i64>,
                    Option<String>,
                );
                let done: Vec<Done> = {
                    let mut st = tx.prepare(
                        "SELECT file_id, volume_id, src_rel, dst_rel, size, mtime, action, dst_volume_id, aside_rel
                         FROM operation_item WHERE operation_id = ?1 AND status = 'done' ORDER BY seq DESC",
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
                            r.get(8)?,
                        ))
                    })?;
                    rows.collect::<Result<_, _>>()?
                };
                for (seq, (fid, vid, src, dst, size, mtime, action, dvid, aside)) in done.into_iter().enumerate() {
                    if action == "copy" {
                        let copy_vid = dvid.context("missing target drive")?;
                        let copy_aside = quarantine_path(&tx, copy_vid, &dst, u)?;
                        tx.execute(
                            "INSERT INTO operation_item (operation_id, seq, file_id, volume_id, src_rel, dst_rel, size, mtime,
                               action, dst_volume_id, aside_rel, aside_dst_rel)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'uncopy', ?9, ?10, ?11)",
                            params![u, seq as i64, fid, vid, aside, src, size, mtime, copy_vid, dst, copy_aside],
                        )?;
                    } else {
                        tx.execute(
                            "INSERT INTO operation_item (operation_id, seq, file_id, volume_id, src_rel, dst_rel, size, mtime)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                            params![u, seq as i64, fid, vid, dst, src, size, mtime],
                        )?;
                    }
                }
                tx.commit()?;
                u
            }
        };
        self.execute_op(undo)
    }

    /// Resume operations that were interrupted (power loss, crash).
    pub fn recover_ops(&self) -> Result<Vec<i64>> {
        let conn = self.conn()?;
        let running: Vec<(i64, String)> = {
            let mut st = conn.prepare("SELECT id, kind FROM operation WHERE status = 'running' ORDER BY id")?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<Result<_, _>>()?
        };
        drop(conn);
        let mut ids = Vec::new();
        for (id, kind) in running {
            if kind == "purge" {
                // Permanent deletion never continues without the user asking again.
                self.close_interrupted_purge(id, "程序中断，这个文件没有删除")?;
            } else {
                self.execute_op(id)?;
            }
            ids.push(id);
        }
        Ok(ids)
    }

    /// Bytes currently held in quarantine.
    pub fn quarantine_bytes(&self) -> Result<i64> {
        let conn = self.conn()?;
        Ok(conn.query_row(
            "SELECT COALESCE(SUM(size), 0) FROM file WHERE state = 'quarantined'",
            [],
            |r| r.get(0),
        )?)
    }

    /// A JSON list next to the quarantined files, so they can be put back by hand
    /// even if the library database is lost.
    fn write_quarantine_manifest(&self, conn: &Connection, mounts: &HashMap<i64, PathBuf>, op: i64) -> Result<()> {
        // (volume, original, set-aside path) for every file this operation puts into quarantine.
        let mut st = conn.prepare(
            "SELECT volume_id, src_rel, dst_rel, size, mtime FROM operation_item
               WHERE operation_id = ?1 AND action = 'rename'
             UNION ALL
             SELECT volume_id, src_rel, aside_rel, size, mtime FROM operation_item
               WHERE operation_id = ?1 AND action = 'copy'
             UNION ALL
             SELECT dst_volume_id, aside_rel, aside_dst_rel, size, mtime FROM operation_item
               WHERE operation_id = ?1 AND action = 'uncopy'",
        )?;
        let marker = format!("{QUARANTINE_DIR}/{op}/");
        let mut per_dir: HashMap<(i64, String), Vec<serde_json::Value>> = HashMap::new();
        let rows = st.query_map([op], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;
        for row in rows {
            let (vid, src, dst, size, mtime) = row?;
            let Some(i) = dst.find(&marker) else { continue };
            let qdir = dst[..i + marker.len() - 1].to_string();
            per_dir
                .entry((vid, qdir))
                .or_default()
                .push(serde_json::json!({ "original": src, "quarantined": dst, "size": size, "mtime": mtime }));
        }
        for ((vid, qdir), files) in per_dir {
            let Some(mount) = mounts.get(&vid) else { continue };
            let dir = paths::join(mount, &qdir);
            std::fs::create_dir_all(&dir)?;
            let manifest = serde_json::json!({
                "app": "Alight",
                "operation": op,
                "created_at": now(),
                "note": "Files moved here by Alight instead of being deleted. Paths are relative to the drive root; move a file back to 'original' to restore it.",
                "files": files,
            });
            let path = dir.join("manifest.json");
            if !path.exists() {
                std::fs::write(&path, serde_json::to_vec_pretty(&manifest)?)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suffixes_keep_pairs_matching() {
        assert_eq!(with_suffix("IMG_0001.HEIC", 0), "IMG_0001.HEIC");
        assert_eq!(with_suffix("IMG_0001.HEIC", 2), "IMG_0001 (2).HEIC");
        assert_eq!(with_suffix("IMG_0001.JPG.json", 2), "IMG_0001 (2).JPG.json");
        assert_eq!(with_suffix("README", 1), "README (1)");
        assert_eq!(with_suffix(".hidden", 1), ".hidden (1)");
    }
}
