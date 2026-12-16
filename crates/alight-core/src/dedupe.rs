//! Stage 5: exact duplicates across all volumes.
//! size -> quick hash -> full BLAKE3, so most files are never read in full.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::Result;
use rayon::prelude::*;
use rusqlite::{params, Connection};

use crate::db::now;
use crate::gate::OpsGate;
use crate::hashing;
use crate::paths;
use crate::progress::Progress;

struct Cand {
    id: i64,
    volume_id: i64,
    rel: String,
}

fn hash_missing(
    conn: &mut Connection,
    mounts: &HashMap<i64, PathBuf>,
    progress: &Progress,
    gate: Option<&OpsGate>,
    sql: &str,
    column: &str,
    f: impl Fn(&std::path::Path, u64) -> Result<String> + Sync,
) -> Result<()> {
    let cands: Vec<(Cand, u64)> = {
        let mut st = conn.prepare(sql)?;
        let rows = st.query_map([], |r| {
            Ok((
                Cand {
                    id: r.get(0)?,
                    volume_id: r.get(1)?,
                    rel: r.get(2)?,
                },
                r.get::<_, i64>(3)? as u64,
            ))
        })?;
        rows.collect::<Result<_, _>>()?
    };
    let cands: Vec<_> = cands
        .into_iter()
        .filter(|(c, _)| mounts.contains_key(&c.volume_id))
        .collect();
    progress.add_total(cands.len() as u64);
    let hash = |(c, size): &(Cand, u64)| {
        let path = paths::join(&mounts[&c.volume_id], &c.rel);
        let h = f(&path, *size)
            .map_err(|e| progress.error(format!("无法读取 {}: {e}", path.display())))
            .ok();
        progress.inc(1);
        h
    };
    let mut save = |results: Vec<(usize, Option<String>)>| -> Result<()> {
        let tx = conn.transaction()?;
        for (i, h) in results {
            if let Some(h) = h {
                tx.execute(
                    &format!("UPDATE file SET {column} = ?2 WHERE id = ?1"),
                    params![cands[i].0.id, h],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    };
    match gate {
        Some(gate) => gate.sliced(&cands, 256, || progress.cancelled(), hash, save)?,
        // Called by a file operation, which already holds the gate.
        None => {
            for (start, chunk) in cands.chunks(256).enumerate() {
                if progress.cancelled() {
                    break;
                }
                let results = chunk
                    .par_iter()
                    .enumerate()
                    .map(|(i, cand)| (start * 256 + i, hash(cand)))
                    .collect();
                save(results)?;
            }
        }
    }
    Ok(())
}

/// `gate`: the indexing pipeline passes it to step aside for file operations; a file
/// operation, which already holds it, passes None.
pub fn run(
    conn: &mut Connection,
    mounts: &HashMap<i64, PathBuf>,
    progress: &Progress,
    gate: Option<&OpsGate>,
) -> Result<usize> {
    progress.set_stage("查找重复文件", 0);
    hash_missing(
        conn,
        mounts,
        progress,
        gate,
        "SELECT id, volume_id, rel_path, size FROM file
         WHERE state = 'present' AND cloud = 0 AND quick_hash IS NULL AND size > 0 AND media_class != 'sidecar'
           AND size IN (SELECT size FROM file WHERE state = 'present' AND cloud = 0 AND size > 0 AND media_class != 'sidecar'
                        GROUP BY size HAVING COUNT(*) > 1)",
        "quick_hash",
        hashing::quick_hash,
    )?;
    hash_missing(
        conn,
        mounts,
        progress,
        gate,
        "SELECT id, volume_id, rel_path, size FROM file
         WHERE state = 'present' AND cloud = 0 AND content_hash IS NULL AND quick_hash IS NOT NULL
           AND quick_hash IN (SELECT quick_hash FROM file WHERE state = 'present' AND cloud = 0 AND quick_hash IS NOT NULL
                              GROUP BY quick_hash HAVING COUNT(*) > 1)",
        "content_hash",
        |p, _| hashing::content_hash(p),
    )?;

    rebuild_groups(conn)
}

/// Rebuild exact groups from scratch from the hashes already known; they are cheap to recompute.
/// No file is read.
pub fn rebuild_groups(conn: &mut Connection) -> Result<usize> {
    let tx = conn.transaction()?;
    tx.execute("DELETE FROM dup_group WHERE kind = 'exact'", [])?;
    let groups: Vec<(String, i64)> = {
        let mut st = tx.prepare(
            "SELECT content_hash, MAX(size) FROM file WHERE state = 'present' AND cloud = 0 AND content_hash IS NOT NULL
             GROUP BY content_hash HAVING COUNT(*) > 1",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    let ts = now();
    for (hash, size) in &groups {
        tx.execute(
            "INSERT INTO dup_group (kind, key, size, created_at) VALUES ('exact', ?1, ?2, ?3)",
            params![hash, size, ts],
        )?;
        let gid = tx.last_insert_rowid();
        // Keep suggestion: the oldest copy, then the shortest path. The user always decides.
        let keep: i64 = tx.query_row(
            "SELECT id FROM file WHERE content_hash = ?1 AND state = 'present'
             ORDER BY mtime ASC, length(rel_path) ASC, id ASC LIMIT 1",
            [hash],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT INTO dup_member (group_id, file_id, suggested_keep, reason)
             SELECT ?1, id, id = ?2, CASE WHEN id = ?2 THEN '修改时间最早、路径最短' ELSE '与保留项内容完全相同' END
             FROM file WHERE content_hash = ?3 AND state = 'present'",
            params![gid, keep, hash],
        )?;
    }
    tx.commit()?;
    Ok(groups.len())
}
