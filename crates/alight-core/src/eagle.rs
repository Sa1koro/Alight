//! Import tags, folders (as albums), notes and ratings from an Eagle library.
//!
//! Eagle keeps its own copy of every file in `<name>.library/images/<id>.info/`. We never copy or
//! change anything: each Eagle item is matched to a file already indexed by Alight by content
//! (same size, then same BLAKE3 hash), and only database rows are written. The Eagle library is
//! only read.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::library::Library;
use crate::{hashing, paths, tags};

#[derive(Deserialize, Default)]
#[serde(default)]
struct Item {
    id: String,
    name: String,
    ext: String,
    size: i64,
    tags: Vec<String>,
    folders: Vec<String>,
    annotation: String,
    star: Option<i64>,
    #[serde(rename = "isDeleted")]
    is_deleted: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Folder {
    id: String,
    name: String,
    children: Vec<Folder>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct LibMeta {
    folders: Vec<Folder>,
}

#[derive(Serialize, Debug, Default)]
pub struct EagleReport {
    pub library: String,
    pub items: usize,
    pub matched: usize,
    pub unmatched: usize,
    pub tags_applied: usize,
    pub albums_applied: usize,
    pub notes_applied: usize,
    pub ratings_applied: usize,
    pub dry_run: bool,
    /// A few unmatched Eagle file names, for the user to look at.
    pub unmatched_examples: Vec<String>,
}

fn folder_names(list: &[Folder], prefix: &str, out: &mut HashMap<String, String>) {
    for f in list {
        let full = if prefix.is_empty() {
            f.name.clone()
        } else {
            format!("{prefix}/{}", f.name)
        };
        out.insert(f.id.clone(), full.clone());
        folder_names(&f.children, &full, out);
    }
}

/// Accepts the `.library` folder itself or a folder containing exactly one.
fn find_library(path: &Path) -> Result<PathBuf> {
    if path.join("images").is_dir() && path.join("metadata.json").is_file() {
        return Ok(path.to_path_buf());
    }
    let libs: Vec<PathBuf> = std::fs::read_dir(path)
        .with_context(|| format!("无法打开 {}", path.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("library")) && p.join("images").is_dir())
        .collect();
    match libs.len() {
        1 => Ok(libs.into_iter().next().unwrap()),
        0 => bail!("这里不是 Eagle 素材库（找不到 .library 文件夹）"),
        _ => bail!("这里有多个 Eagle 素材库，请直接选其中一个 .library 文件夹"),
    }
}

impl Library {
    /// Match the items of an Eagle library to indexed files and copy their organisation over.
    /// With `dry_run`, only report what would happen.
    pub fn import_eagle(&self, path: &Path, dry_run: bool) -> Result<EagleReport> {
        let lib_dir = find_library(path)?;
        let mut report = EagleReport {
            library: lib_dir.to_string_lossy().into_owned(),
            dry_run,
            ..Default::default()
        };
        let meta: LibMeta = std::fs::read(lib_dir.join("metadata.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let mut folders = HashMap::new();
        folder_names(&meta.folders, "", &mut folders);

        let mut conn = self.conn()?;
        let mounts = self.refresh_volumes(&conn)?;
        let mut hash_cache: HashMap<i64, Option<String>> = HashMap::new();
        // Matching reads (and hashes) files, so it runs outside any write transaction.
        let mut matches: Vec<(i64, Item)> = Vec::new();
        let entries = std::fs::read_dir(lib_dir.join("images"))?;
        for e in entries.flatten() {
            if self.progress.cancelled() {
                break;
            }
            let info = e.path();
            let Ok(bytes) = std::fs::read(info.join("metadata.json")) else {
                continue;
            };
            let Ok(item) = serde_json::from_slice::<Item>(&bytes) else {
                continue;
            };
            if item.is_deleted || item.id.is_empty() {
                continue;
            }
            report.items += 1;
            let file_name = if item.ext.is_empty() {
                item.name.clone()
            } else {
                format!("{}.{}", item.name, item.ext)
            };
            let eagle_file = info.join(&file_name);

            // Candidates: indexed, present files of the same size.
            let candidates: Vec<(i64, i64, String, Option<String>, Option<i64>)> = {
                let mut st = conn.prepare_cached(
                    "SELECT id, volume_id, rel_path, content_hash, asset_id FROM file
                     WHERE size = ?1 AND state = 'present' AND cloud = 0 AND asset_id IS NOT NULL LIMIT 50",
                )?;
                let rows = st.query_map([item.size], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })?;
                rows.collect::<Result<_, _>>()?
            };
            let mut asset: Option<i64> = None;
            if !candidates.is_empty() && item.size > 0 {
                if let Ok(eh) = hashing::content_hash(&eagle_file) {
                    for (fid, vid, rel, known, aid) in &candidates {
                        let h = match known {
                            Some(h) => Some(h.clone()),
                            None => hash_cache
                                .entry(*fid)
                                .or_insert_with(|| {
                                    mounts
                                        .get(vid)
                                        .and_then(|m| hashing::content_hash(&paths::join(m, rel)).ok())
                                })
                                .clone(),
                        };
                        if h.as_deref() == Some(eh.as_str()) {
                            asset = *aid;
                            break;
                        }
                    }
                }
            }
            let Some(asset) = asset else {
                report.unmatched += 1;
                if report.unmatched_examples.len() < 20 {
                    report.unmatched_examples.push(file_name);
                }
                continue;
            };
            report.matched += 1;
            matches.push((asset, item));
        }

        let tx = conn.transaction()?;
        for (asset, item) in matches {
            for t in item.tags.iter().filter(|t| !t.trim().is_empty()) {
                report.tags_applied += 1;
                if !dry_run {
                    let tid = tags::tag_id(&tx, t)?;
                    tx.prepare_cached(
                        "INSERT OR IGNORE INTO asset_tag (asset_id, tag_id, source) VALUES (?1, ?2, 'eagle')",
                    )?
                    .execute(params![asset, tid])?;
                }
            }
            for fid in &item.folders {
                let Some(name) = folders.get(fid) else { continue };
                report.albums_applied += 1;
                if !dry_run {
                    let cid = tags::album_id(&tx, name)?;
                    tx.prepare_cached(
                        "INSERT OR IGNORE INTO collection_asset (collection_id, asset_id) VALUES (?1, ?2)",
                    )?
                    .execute(params![cid, asset])?;
                }
            }
            let note = item.annotation.trim();
            if !note.is_empty() {
                let existing: Option<String> = tx
                    .query_row("SELECT notes FROM asset WHERE id = ?1", [asset], |r| r.get(0))
                    .optional()?
                    .flatten();
                if !existing.as_deref().unwrap_or("").contains(note) {
                    report.notes_applied += 1;
                    if !dry_run {
                        let merged = match existing.filter(|e| !e.trim().is_empty()) {
                            Some(e) => format!("{e}\n\n{note}"),
                            None => note.to_string(),
                        };
                        tx.execute("UPDATE asset SET notes = ?2 WHERE id = ?1", params![asset, merged])?;
                    }
                }
            }
            if let Some(star) = item.star.filter(|s| (1..=5).contains(s)) {
                report.ratings_applied += 1;
                if !dry_run {
                    tx.execute(
                        "UPDATE asset SET rating = ?2 WHERE id = ?1 AND rating = 0",
                        params![asset, star],
                    )?;
                }
            }
        }
        // Hashes computed for matching are kept: they also speed up duplicate detection.
        for (fid, h) in &hash_cache {
            if let Some(h) = h {
                tx.execute(
                    "UPDATE file SET content_hash = ?2 WHERE id = ?1 AND content_hash IS NULL",
                    params![fid, h],
                )?;
            }
        }
        tx.commit()?;
        Ok(report)
    }
}
