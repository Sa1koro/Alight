//! Keep related exact matches on the same page, even if a photo's RAW and JPEG
//! fall at opposite ends of the size ordering. Existing file-level clients use
//! the original /api/duplicates response without `stacked=true`.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use alight_core::paths;
use anyhow::Result;
use rusqlite::Connection;
use serde::Serialize;
use serde_json::{json, Value};

#[derive(Serialize)]
struct Part {
    file_id: i64,
    name: String,
    size: i64,
    group_id: Option<i64>,
    sidecar: bool,
}

#[derive(Serialize)]
struct Stack {
    id: i64,
    asset_id: Option<i64>,
    folder: String,
    files: Vec<Part>,
    online: bool,
    suggested_keep: bool,
    blocked: Option<String>,
    #[serde(skip)]
    modified: String,
}

impl Stack {
    fn media(&self) -> impl Iterator<Item = &Part> {
        self.files.iter().filter(|p| !p.sidecar)
    }

    fn matches(&self) -> impl Iterator<Item = i64> + '_ {
        self.media().filter_map(|p| p.group_id)
    }
}

#[derive(Serialize)]
struct Family {
    id: i64,
    stacks: Vec<Stack>,
    bytes: i64,
}

fn suggestions(mut stacks: Vec<Stack>) -> Family {
    // Count different *assets*, so a second matching file within the same
    // asset can never qualify as the copy that will be left behind.
    let mut copies = HashMap::<i64, usize>::new();
    for stack in stacks.iter().filter(|s| s.online) {
        for group in stack.matches().collect::<HashSet<_>>() {
            *copies.entry(group).or_default() += 1;
        }
    }
    for stack in stacks.iter_mut().filter(|s| s.online) {
        let unique = stack
            .media()
            .find(|file| file.group_id.and_then(|id| copies.get(&id)).copied().unwrap_or(0) < 2);
        stack.blocked = unique.map(|file| format!("{} 仅此一份可用", file.name));
    }
    // Retain mandatory and complete sets first. Per-file keep suggestions can
    // disagree when two copies have different timestamps for their companions.
    stacks.sort_by_key(|s| {
        (
            !s.online,
            s.blocked.is_none(),
            Reverse(s.media().count()),
            Reverse(s.files.len()),
            s.modified.clone(),
            s.folder.len(),
            s.id,
        )
    });
    let mut retained = HashSet::new();
    let mut bytes = 0;
    for stack in &mut stacks {
        if !stack.online {
            continue;
        }
        if stack.blocked.is_some() || !stack.matches().all(|id| retained.contains(&id)) {
            retained.extend(stack.matches());
        } else {
            stack.suggested_keep = false;
            bytes += stack.files.iter().map(|p| p.size).sum::<i64>();
        }
    }
    Family {
        id: stacks.iter().map(|s| s.id).min().unwrap(),
        stacks,
        bytes,
    }
}

pub fn page(conn: &Connection, mounts: &HashMap<i64, PathBuf>, offset: i64, limit: i64) -> Result<Value> {
    // Include unmatched companions and sidecars in the same snapshot as the
    // duplicated files, so the page describes exactly what will be planned.
    let mut stmt = conn.prepare(
        "WITH matches AS MATERIALIZED (
            SELECT m.file_id, m.group_id, f.asset_id FROM dup_member m
            JOIN dup_group g ON g.id = m.group_id AND g.kind = 'exact'
            JOIN file f ON f.id = m.file_id AND f.state = 'present'
                 AND f.content_hash = g.key AND f.media_class != 'sidecar'
         ) SELECT f.id, f.asset_id, f.name, f.size, m.group_id, f.media_class, f.volume_id,
                  f.dir_rel, v.last_mount, f.cloud, f.mtime
           FROM file f JOIN volume v ON v.id = f.volume_id
           LEFT JOIN matches m ON m.file_id = f.id
           WHERE f.state = 'present' AND (f.asset_id IN (SELECT asset_id FROM matches)
                  OR (f.asset_id IS NULL AND f.id IN (SELECT file_id FROM matches)))
           ORDER BY f.id",
    )?;
    let mut by_asset = HashMap::<i64, Stack>::new();
    let mut by_match = HashMap::<i64, Vec<i64>>::new();
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let file_id: i64 = r.get(0)?;
        let asset_id: Option<i64> = r.get(1)?;
        let key = asset_id.unwrap_or(-file_id);
        let group_id: Option<i64> = r.get(4)?;
        let vid: i64 = r.get(6)?;
        let dir: String = r.get(7)?;
        let last_mount: Option<String> = r.get(8)?;
        let stack = by_asset.entry(key).or_insert_with(|| {
            let mount = mounts.get(&vid).cloned().or_else(|| last_mount.map(PathBuf::from));
            Stack {
                id: file_id,
                asset_id,
                folder: mount
                    .map(|m| paths::join(&m, &dir).display().to_string())
                    .unwrap_or(dir),
                files: Vec::new(),
                online: true,
                blocked: None,
                suggested_keep: true,
                modified: String::new(),
            }
        });
        if !mounts.contains_key(&vid) || r.get::<_, bool>(9)? {
            stack.online = false;
            stack.blocked = Some(
                if mounts.contains_key(&vid) {
                    "仅云端"
                } else {
                    "硬盘离线"
                }
                .into(),
            );
        }
        let sidecar = r.get::<_, String>(5)? == "sidecar";
        let modified: String = r.get(10)?;
        if !sidecar && (stack.modified.is_empty() || modified < stack.modified) {
            stack.modified = modified;
        }
        stack.files.push(Part {
            file_id,
            name: r.get(2)?,
            size: r.get(3)?,
            group_id,
            sidecar,
        });
        if let Some(id) = group_id {
            by_match.entry(id).or_default().push(key);
        }
    }

    // Traverse each match once. E.g. a complete JPEG+RAW pair links the folder
    // holding only the JPEG to another folder holding only the RAW.
    let mut families = Vec::new();
    for key in by_asset.keys().copied().collect::<Vec<_>>() {
        if !by_asset.contains_key(&key) {
            continue;
        }
        let mut pending = vec![key];
        let mut stacks = Vec::new();
        while let Some(next) = pending.pop() {
            let Some(stack) = by_asset.remove(&next) else { continue };
            for id in stack.matches() {
                if let Some(related) = by_match.remove(&id) {
                    pending.extend(related);
                }
            }
            stacks.push(stack);
        }
        if stacks.len() > 1 {
            families.push(suggestions(stacks));
        }
    }
    families.sort_by_key(|g| (Reverse(g.bytes), g.id));
    let total = families.len();
    let wasted = families.iter().map(|g| g.bytes).sum::<i64>();
    let start = (offset.max(0) as usize).min(total);
    let end = (start + limit.clamp(1, 500) as usize).min(total);
    Ok(json!({"total": total, "wasted_bytes": wasted, "groups": &families[start..end]}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE volume (id INTEGER PRIMARY KEY, last_mount TEXT);
             CREATE TABLE file (id INTEGER PRIMARY KEY, asset_id INTEGER, volume_id INTEGER, name TEXT,
                size INTEGER, content_hash TEXT, media_class TEXT, mtime TEXT, dir_rel TEXT,
                cloud INTEGER DEFAULT 0, state TEXT DEFAULT 'present');
             CREATE TABLE dup_group (id INTEGER PRIMARY KEY, key TEXT, kind TEXT DEFAULT 'exact');
             CREATE TABLE dup_member (group_id INTEGER, file_id INTEGER);
             INSERT INTO volume VALUES (1,'A'),(2,'B');
             INSERT INTO file (id,asset_id,volume_id,name,size,content_hash,media_class,mtime,dir_rel) VALUES
                (1,1,1,'a.jpg',100,'jpg','photo','2020','original'),
                (2,1,1,'a.dng',40000000,'raw','raw','2022','original'),
                (3,2,2,'b.jpg',100,'jpg','photo','2021','backup'),
                (4,2,2,'b.dng',40000000,'raw','raw','2019','backup'),
                (5,2,2,'b.xmp',20,NULL,'sidecar','2022','backup'),
                (6,3,1,'c.heic',8000,'still','photo','2020','original'),
                (7,3,1,'c.mov',500000,'motion','video','2020','original'),
                (8,4,2,'d.heic',8000,'still','photo','2021','backup'),
                (9,5,2,'e.mov',500000,'motion','video','2021','other');
             INSERT INTO dup_group(key) VALUES ('jpg'),('raw'),('still'),('motion');
             INSERT INTO dup_member SELECT g.id, f.id FROM file f JOIN dup_group g ON f.content_hash=g.key;",
        )
        .unwrap();
        c
    }

    #[test]
    fn paging_keeps_pairs_and_related_partial_copies_together() {
        let c = fixture();
        let mounts = HashMap::from([(1, PathBuf::from("A")), (2, PathBuf::from("B"))]);
        let first = page(&c, &mounts, 0, 1).unwrap();
        assert_eq!(first["total"], 2);
        assert_eq!(first["wasted_bytes"], 40_508_100);
        let pair = &first["groups"][0]["stacks"];
        assert_eq!(pair.as_array().unwrap().len(), 2);
        assert_eq!(pair[0]["asset_id"], 2);
        assert_eq!(pair[0]["files"][2]["sidecar"], true);
        assert_eq!(pair[0]["suggested_keep"], true);
        assert_eq!(pair[1]["suggested_keep"], false);
        let second = page(&c, &mounts, 1, 1).unwrap();
        let live = &second["groups"][0]["stacks"];
        assert_eq!(live.as_array().unwrap().len(), 3);
        assert_eq!(live[0]["asset_id"], 3);
        assert_eq!(live[0]["suggested_keep"], true);
        assert_eq!(live[1]["suggested_keep"], false);
        assert_eq!(live[2]["suggested_keep"], false);
    }

    #[test]
    fn stale_hashes_unique_originals_and_offline_copies_are_not_suggested() {
        let c = fixture();
        let mut mounts = HashMap::from([(1, PathBuf::from("A"))]);
        assert_eq!(page(&c, &mounts, 0, 10).unwrap()["wasted_bytes"], 0);
        mounts.insert(2, PathBuf::from("B"));
        c.execute_batch(
            "UPDATE file SET content_hash = NULL WHERE id = 4;
                         UPDATE file SET state = 'missing' WHERE id = 9;",
        )
        .unwrap();
        let result = page(&c, &mounts, 0, 10).unwrap();
        assert_eq!(result["wasted_bytes"], 8000);
        assert_eq!(result["groups"][0]["stacks"][0]["blocked"], "c.mov 仅此一份可用");
        c.execute_batch("UPDATE file SET content_hash = 'changed' WHERE id = 3;")
            .unwrap();
        assert_eq!(page(&c, &mounts, 0, 10).unwrap()["total"], 1);
    }
}
