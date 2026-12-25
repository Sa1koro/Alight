//! What local AI models found in the pictures: vectors for search by description, faces and the
//! people they belong to, text. The models themselves run in the server (crate `alight-ml`); this is
//! the bookkeeping: which pictures are still to do, storing, searching and grouping results.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{bail, Context, Result};
use image::RgbImage;
use rayon::prelude::*;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Value};

use crate::db::now;
use crate::library::{short_error, source_row, SourceRow, SOURCE_COLS};
use crate::query::{Filter, VISIBLE};
use crate::vector::{dot, from_bytes, norm, quantize, to_bytes};
use crate::{thumbs, Library};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Task {
    Clip,
    Faces,
    Text,
}

impl Task {
    pub const ALL: [Task; 3] = [Task::Clip, Task::Faces, Task::Text];

    pub fn key(self) -> &'static str {
        match self {
            Task::Clip => "clip",
            Task::Faces => "faces",
            Task::Text => "text",
        }
    }
    /// Which assets it makes sense for. One frame of a video can show faces and scenes, but says
    /// little about the text in it.
    fn kinds(self) -> &'static str {
        match self {
            Task::Text => "a.kind IN ('photo', 'live')",
            _ => "a.kind IN ('photo', 'live', 'video', 'pano360')",
        }
    }
    /// SQL for "the stored result is current"; `?` is the model.
    fn current(self) -> String {
        format!(
            "EXISTS (SELECT 1 FROM smart_state s WHERE s.asset_id = a.id AND s.task = '{}'
                     AND s.version = ? || '|' || {PICTURE_KEY})",
            self.key()
        )
    }
}

/// The same as `SourceRow::picture_key`.
const PICTURE_KEY: &str =
    "COALESCE(a.thumb_key, '') || CASE WHEN a.picture_edit IS NULL THEN '' ELSE '|edit ' || a.picture_edit END";

/// Cosine similarity from which two faces count as the same person (Immich's default, for buffalo_l).
const SAME_PERSON: f32 = 0.5;
/// This many alike faces make a person; fewer are left ungrouped.
const MIN_FACES: usize = 3;

/// One picture to look at.
pub struct Job {
    pub asset_id: i64,
    pub tasks: Vec<Task>,
    row: SourceRow,
}

pub struct FoundFace {
    /// Left, top, right, bottom as fractions of the picture.
    pub rect: [f32; 4],
    pub score: f32,
    pub vector: Vec<f32>,
}

#[derive(Serialize)]
pub struct FoundLine {
    pub text: String,
    #[serde(rename = "box")]
    pub corners: [[f32; 2]; 4],
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Counts {
    pub total: i64,
    pub done: i64,
    pub failed: i64,
}

#[derive(Debug, Serialize)]
pub struct PersonRow {
    pub id: i64,
    pub name: String,
    pub hidden: bool,
    /// Face shown for the person.
    pub face: Option<i64>,
    /// Photos the person is in.
    pub count: i64,
}

/// Search vectors kept in memory, all in one block.
#[derive(Default)]
struct ClipIndex {
    ids: Vec<i64>,
    at: HashMap<i64, usize>,
    size: usize,
    data: Vec<i8>,
    norms: Vec<f32>,
}

impl ClipIndex {
    fn put(&mut self, id: i64, v: &[i8]) {
        if self.ids.is_empty() {
            self.size = v.len();
        }
        if v.len() != self.size || v.is_empty() {
            return;
        }
        match self.at.get(&id) {
            Some(&i) => {
                self.data[i * self.size..][..self.size].copy_from_slice(v);
                self.norms[i] = norm(v);
            }
            None => {
                self.at.insert(id, self.ids.len());
                self.ids.push(id);
                self.data.extend_from_slice(v);
                self.norms.push(norm(v));
            }
        }
    }
}

#[derive(Default)]
pub struct Memory {
    clip: Mutex<Option<ClipIndex>>,
}

impl Memory {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<ClipIndex>> {
        self.clip.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn placeholders(n: usize) -> String {
    vec!["?"; n].join(",")
}

impl Library {
    // ---------- work ----------

    /// Pictures with something to do, newest first, below asset id `before`. Tasks come with the
    /// name of their model. Pictures on drives that are not connected come along; `smart_picture`
    /// says so for each.
    pub fn smart_jobs(&self, tasks: &[(Task, String)], before: i64, limit: usize) -> Result<Vec<Job>> {
        if tasks.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.conn()?;
        let open: Vec<String> = tasks
            .iter()
            .map(|(t, _)| format!("({} AND NOT {})", t.kinds(), t.current()))
            .collect();
        let sql = format!(
            "SELECT {SOURCE_COLS}, {} FROM asset a JOIN file f ON f.id = a.primary_file_id
             WHERE a.id < ? AND f.state = 'present' AND ({}) ORDER BY a.id DESC LIMIT {limit}",
            open.join(", "),
            open.join(" OR ")
        );
        let models = || tasks.iter().map(|(_, m)| rusqlite::types::Value::Text(m.clone()));
        let args = models()
            .chain([rusqlite::types::Value::Integer(before)])
            .chain(models());
        let mut st = conn.prepare(&sql)?;
        let cols = st.column_count() - tasks.len();
        let rows = st.query_map(rusqlite::params_from_iter(args), |r| {
            let row = source_row(r)?;
            let mut todo = Vec::new();
            for (i, (t, _)) in tasks.iter().enumerate() {
                if r.get::<_, bool>(cols + i)? {
                    todo.push(*t);
                }
            }
            Ok(Job {
                asset_id: row.asset_id,
                tasks: todo,
                row,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The picture for a job, or None when the file cannot be reached now. `edge` is the size of an
    /// ordinary photo's long side; long screenshots and panoramas get more, or their text would be
    /// too small. For search alone the thumbnail is enough: no need to read the original again.
    pub fn smart_picture(&self, job: &Job, edge: u32) -> Result<Option<RgbImage>> {
        if job.tasks == [Task::Clip] && job.row.thumb_status == "ok" {
            let p = thumbs::cache_path(&self.cache_dir, "thumbs", job.asset_id);
            if let Ok(img) = image::open(p) {
                return Ok(Some(img.into_rgb8()));
            }
        }
        let long = job.row.size.map_or(1.0, |(w, h)| w.max(h) as f32 / w.min(h) as f32);
        let edge = (edge as f32 * (long / 2.0).clamp(1.0, 8.0)) as u32;
        if job.row.cloud {
            return Ok(None);
        }
        // Not while a file operation runs: an open file cannot be moved on Windows.
        let _hold = self.ops_gate.shared();
        let conn = self.conn()?;
        let Some(src) = job.row.locate(|v| self.locate_volume(&conn, v)) else {
            return Ok(None);
        };
        if !src.path.is_file() {
            return Ok(None);
        }
        Ok(Some(thumbs::picture(&src.as_source(), edge)?.into_rgb8()))
    }

    fn mark(conn: &Connection, job: &Job, task: Task, model: &str, error: Option<&str>) -> Result<()> {
        conn.prepare_cached(
            "INSERT OR REPLACE INTO smart_state (asset_id, task, version, error)
             SELECT id, ?2, ?3, ?4 FROM asset WHERE id = ?1",
        )?
        .execute(params![
            job.asset_id,
            task.key(),
            format!("{model}|{}", job.row.picture_key()),
            error
        ])?;
        Ok(())
    }

    /// It does not work for this picture. It is tried again only when the picture or model changes,
    /// or when the user asks.
    pub fn save_smart_error(&self, job: &Job, task: Task, model: &str, e: &anyhow::Error) -> Result<()> {
        Self::mark(&self.conn()?, job, task, model, Some(&short_error(e)))
    }

    /// Whether the asset is still there; it can go away while the models look at its picture.
    fn exists(conn: &Connection, id: i64) -> Result<bool> {
        Ok(conn.prepare_cached("SELECT 1 FROM asset WHERE id = ?1")?.exists([id])?)
    }

    pub fn save_clip(&self, job: &Job, model: &str, vector: &[f32]) -> Result<()> {
        let v = quantize(vector);
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !Self::exists(&tx, job.asset_id)? {
            return Ok(());
        }
        tx.execute(
            "INSERT OR REPLACE INTO smart_clip (asset_id, vector) VALUES (?1, ?2)",
            params![job.asset_id, to_bytes(&v)],
        )?;
        Self::mark(&tx, job, Task::Clip, model, None)?;
        // Before the commit is visible, so that a search in between loads one or the other.
        if let Some(ix) = self.smart.lock().as_mut() {
            ix.put(job.asset_id, &v);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn save_text(&self, job: &Job, model: &str, lines: &[FoundLine]) -> Result<()> {
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !Self::exists(&tx, job.asset_id)? {
            return Ok(());
        }
        tx.execute("DELETE FROM smart_text WHERE asset_id = ?1", [job.asset_id])?;
        if !lines.is_empty() {
            let text: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
            tx.execute(
                "INSERT INTO smart_text (asset_id, text, lines) VALUES (?1, ?2, ?3)",
                params![job.asset_id, text.join("\n"), serde_json::to_string(lines)?],
            )?;
        }
        Self::mark(&tx, job, Task::Text, model, None)?;
        tx.commit()?;
        Ok(())
    }

    /// Faces found again keep their number and their person.
    pub fn save_faces(&self, job: &Job, model: &str, faces: &[FoundFace]) -> Result<()> {
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !Self::exists(&tx, job.asset_id)? {
            return Ok(());
        }
        let mut old: Vec<(i64, Vec<i8>)> = tx
            .prepare_cached("SELECT id, vector FROM smart_face WHERE asset_id = ?1")?
            .query_map([job.asset_id], |r| {
                Ok((r.get(0)?, from_bytes(r.get_ref(1)?.as_blob()?)))
            })?
            .collect::<Result<_, _>>()?;
        for f in faces {
            let v = quantize(&f.vector);
            let known = old
                .iter()
                .enumerate()
                .filter(|(_, (_, o))| o.len() == v.len())
                .map(|(i, (_, o))| (i, crate::vector::cosine(o, &v)))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .filter(|(_, c)| *c >= 0.6);
            let [x0, y0, x1, y1] = f.rect.map(|c| c.clamp(0.0, 1.0));
            match known {
                Some((i, _)) => {
                    let (id, _) = old.swap_remove(i);
                    tx.execute(
                        "UPDATE smart_face SET x0 = ?2, y0 = ?3, x1 = ?4, y1 = ?5, score = ?6, vector = ?7 WHERE id = ?1",
                        params![id, x0, y0, x1, y1, f.score, to_bytes(&v)],
                    )?;
                }
                None => {
                    tx.execute(
                        "INSERT INTO smart_face (asset_id, x0, y0, x1, y1, score, vector) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![job.asset_id, x0, y0, x1, y1, f.score, to_bytes(&v)],
                    )?;
                }
            }
        }
        for (id, _) in old {
            tx.execute("DELETE FROM smart_face WHERE id = ?1", [id])?;
        }
        Self::mark(&tx, job, Task::Faces, model, None)?;
        tx.commit()?;
        Ok(())
    }

    pub fn smart_counts(&self, task: Task, model: &str) -> Result<Counts> {
        let conn = self.conn()?;
        Ok(conn.query_row(
            &format!(
                "SELECT COUNT(*), COUNT(s.task), COUNT(s.error) FROM asset a
                 JOIN file f ON f.id = a.primary_file_id AND f.state = 'present'
                 LEFT JOIN smart_state s ON s.asset_id = a.id AND s.task = '{}' AND s.version = ?1 || '|' || {PICTURE_KEY}
                 WHERE {}",
                task.key(),
                task.kinds()
            ),
            [model],
            |r| {
                Ok(Counts {
                    total: r.get(0)?,
                    done: r.get(1)?,
                    failed: r.get(2)?,
                })
            },
        )?)
    }

    /// Forget vectors made with another model than this one: they cannot be compared.
    pub fn keep_clip_of(&self, model: &str) -> Result<()> {
        let n = self.conn()?.execute(
            "DELETE FROM smart_clip WHERE asset_id IN
               (SELECT asset_id FROM smart_state WHERE task = 'clip' AND substr(version, 1, length(?1) + 1) != ?1 || '|')",
            [model],
        )?;
        if n > 0 {
            *self.smart.lock() = None;
        }
        Ok(())
    }

    /// Pictures the models could not work with.
    pub fn smart_failures(&self, limit: usize) -> Result<Vec<Value>> {
        let conn = self.conn()?;
        let mut st = conn.prepare(
            "SELECT s.asset_id, s.task, s.error, f.name FROM smart_state s JOIN asset a ON a.id = s.asset_id
             LEFT JOIN file f ON f.id = a.primary_file_id WHERE s.error IS NOT NULL ORDER BY s.asset_id DESC LIMIT ?1",
        )?;
        let rows = st.query_map([limit as i64], |r| {
            Ok(json!({
                "asset": r.get::<_, i64>(0)?, "task": r.get::<_, String>(1)?,
                "error": r.get::<_, String>(2)?, "name": r.get::<_, Option<String>>(3)?,
            }))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Let failed pictures be tried again.
    pub fn retry_smart(&self) -> Result<usize> {
        Ok(self
            .conn()?
            .execute("DELETE FROM smart_state WHERE error IS NOT NULL", [])?)
    }

    /// Throw away what a task found. For faces that includes the people.
    pub fn clear_smart(&self, task: Task) -> Result<()> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        match task {
            Task::Clip => {
                *self.smart.lock() = None;
                tx.execute_batch("DELETE FROM smart_clip")?;
            }
            Task::Faces => tx.execute_batch("DELETE FROM smart_face; DELETE FROM person;")?,
            Task::Text => tx.execute_batch("DELETE FROM smart_text")?,
        }
        tx.execute("DELETE FROM smart_state WHERE task = ?1", [task.key()])?;
        tx.commit()?;
        Ok(())
    }

    // ---------- search ----------

    /// Assets in the filter whose pictures are closest to a vector, best first, with their closeness.
    pub fn nearest(&self, vector: &[i8], filter: &Filter, limit: usize) -> Result<Vec<(i64, f32)>> {
        let conn = self.conn()?;
        let mut guard = self.smart.lock();
        if guard.is_none() {
            let mut ix = ClipIndex::default();
            let mut st = conn.prepare("SELECT asset_id, vector FROM smart_clip")?;
            let mut rows = st.query([])?;
            while let Some(r) = rows.next()? {
                ix.put(r.get(0)?, &from_bytes(r.get_ref(1)?.as_blob()?));
            }
            *guard = Some(ix);
        }
        let ix = guard.as_ref().context("no index")?;
        if ix.ids.is_empty() {
            return Ok(Vec::new());
        }
        if vector.len() != ix.size {
            // Made with another model; the new vectors are not there yet.
            return Ok(Vec::new());
        }
        let n = norm(vector);
        let mut hits: Vec<(i64, f32)> = ix
            .data
            .par_chunks(ix.size)
            .with_min_len(512)
            .zip(ix.norms.par_iter())
            .zip(ix.ids.par_iter())
            .map(|((v, m), id)| (*id, dot(v, vector) as f32 / (n * m)))
            .collect();
        drop(guard);
        hits.par_sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
        // Best first until enough pass the filter.
        let (w, p) = filter.sql();
        let mut out = Vec::new();
        for part in hits.chunks(900) {
            let ids = part.iter().map(|(id, _)| rusqlite::types::Value::Integer(*id));
            let ok: HashSet<i64> = conn
                .prepare_cached(&format!(
                    "SELECT a.id FROM asset a WHERE {w} AND a.id IN ({})",
                    placeholders(part.len())
                ))?
                .query_map(rusqlite::params_from_iter(p.iter().cloned().chain(ids)), |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            out.extend(part.iter().filter(|(id, _)| ok.contains(id)));
            if out.len() >= limit {
                break;
            }
        }
        out.truncate(limit);
        Ok(out)
    }

    pub fn clip_vector(&self, asset_id: i64) -> Result<Option<Vec<i8>>> {
        Ok(self
            .conn()?
            .query_row("SELECT vector FROM smart_clip WHERE asset_id = ?1", [asset_id], |r| {
                Ok(from_bytes(r.get_ref(0)?.as_blob()?))
            })
            .optional()?)
    }

    /// People and text of one asset, for its details.
    pub fn smart_detail(conn: &Connection, asset_id: i64) -> Result<Value> {
        let faces: Vec<Value> = conn
            .prepare_cached(
                "SELECT f.id, f.person_id, COALESCE(p.name, ''), f.x0, f.y0, f.x1, f.y1 FROM smart_face f
                 LEFT JOIN person p ON p.id = f.person_id WHERE f.asset_id = ?1 ORDER BY f.x0",
            )?
            .query_map([asset_id], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?, "person": r.get::<_, Option<i64>>(1)?, "name": r.get::<_, String>(2)?,
                    "rect": [r.get::<_, f64>(3)?, r.get::<_, f64>(4)?, r.get::<_, f64>(5)?, r.get::<_, f64>(6)?],
                }))
            })?
            .collect::<Result<_, _>>()?;
        let text: Option<String> = conn
            .query_row("SELECT text FROM smart_text WHERE asset_id = ?1", [asset_id], |r| {
                r.get(0)
            })
            .optional()?;
        let similar = conn
            .prepare_cached("SELECT 1 FROM smart_clip WHERE asset_id = ?1")?
            .exists([asset_id])?;
        Ok(json!({ "faces": faces, "text": text, "similar": similar }))
    }

    // ---------- people ----------

    /// Put faces that belong to nobody yet with the people they look like, and make new people of
    /// faces that are alike. Named or corrected people are never changed. Returns how many faces
    /// found their place.
    pub fn group_faces(&self, stop: impl Fn() -> bool) -> Result<usize> {
        struct F {
            id: i64,
            person: Option<i64>,
            fixed: bool,
        }
        let mut conn = self.conn()?;
        let mut faces: Vec<F> = Vec::new();
        let mut data: Vec<i8> = Vec::new();
        let mut size = 0;
        {
            let mut st = conn.prepare("SELECT id, person_id, fixed, vector FROM smart_face ORDER BY id")?;
            let mut rows = st.query([])?;
            while let Some(r) = rows.next()? {
                let v = r.get_ref(3)?.as_blob()?;
                if size == 0 {
                    size = v.len();
                }
                if v.len() != size || size == 0 {
                    continue;
                }
                data.extend(v.iter().map(|b| *b as i8));
                faces.push(F {
                    id: r.get(0)?,
                    person: r.get(1)?,
                    fixed: r.get(2)?,
                });
            }
        }
        if size == 0 {
            return Ok(0);
        }
        let norms: Vec<f32> = data.par_chunks(size).map(norm).collect();
        let vec_of = |i: usize| &data[i * size..][..size];
        let open: Vec<usize> = (0..faces.len())
            .filter(|&i| faces[i].person.is_none() && !faces[i].fixed)
            .collect();
        let mut placed: Vec<(i64, i64)> = Vec::new();
        let mut later: Vec<(usize, Vec<(usize, f32)>)> = Vec::new();
        // New people are counted down from -1 until they are written.
        let mut new = 0i64;
        let best = |faces: &[F], near: &[(usize, f32)]| {
            near.iter()
                .filter_map(|(j, c)| faces[*j].person.map(|p| (p, *c)))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|b| b.0)
        };
        // Compare in blocks that fit the processor's cache; who belongs together does not depend
        // on the order, only the assignment below does.
        for block in open.chunks(64) {
            if stop() {
                break;
            }
            let parts: Vec<Vec<(usize, usize, f32)>> = (0..faces.len())
                .collect::<Vec<_>>()
                .par_chunks(256)
                .map(|js| {
                    let mut hits = Vec::new();
                    for (k, &i) in block.iter().enumerate() {
                        for &j in js {
                            let c = dot(vec_of(i), vec_of(j)) as f32 / (norms[i] * norms[j]);
                            if c >= SAME_PERSON {
                                hits.push((k, j, c));
                            }
                        }
                    }
                    hits
                })
                .collect();
            let mut near: Vec<Vec<(usize, f32)>> = vec![Vec::new(); block.len()];
            for (k, j, c) in parts.into_iter().flatten() {
                near[k].push((j, c));
            }
            for (&i, near) in block.iter().zip(near) {
                if near.len() < MIN_FACES {
                    // Maybe one of its few neighbours finds a person further on.
                    if near.len() > 1 {
                        later.push((i, near));
                    }
                    continue;
                }
                let person = match best(&faces, &near) {
                    Some(p) => p,
                    None => {
                        new -= 1;
                        new
                    }
                };
                faces[i].person = Some(person);
                placed.push((faces[i].id, person));
            }
        }
        for (i, near) in later {
            if let Some(p) = best(&faces, &near) {
                faces[i].person = Some(p);
                placed.push((faces[i].id, p));
            }
        }
        // The user may have changed faces and people in the meantime; that counts.
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut ids: HashMap<i64, i64> = HashMap::new();
        for (face, person) in &placed {
            let id = match ids.get(person) {
                Some(id) => *id,
                None if *person > 0 => *person,
                None => {
                    tx.execute("INSERT INTO person (created_at) VALUES (?1)", [now()])?;
                    ids.insert(*person, tx.last_insert_rowid());
                    tx.last_insert_rowid()
                }
            };
            tx.prepare_cached(
                "UPDATE smart_face SET person_id = ?2 WHERE id = ?1 AND person_id IS NULL AND NOT fixed
                   AND EXISTS (SELECT 1 FROM person WHERE id = ?2)",
            )?
            .execute([*face, id])?;
        }
        tidy_people(&tx)?;
        tx.commit()?;
        Ok(placed.len())
    }

    /// People with at least one visible photo, those with a name first, then by number of photos.
    pub fn people(&self, hidden: bool) -> Result<Vec<PersonRow>> {
        let conn = self.conn()?;
        let mut st = conn.prepare(&format!(
            "SELECT p.id, p.name, p.hidden,
                    COALESCE((SELECT c.id FROM smart_face c WHERE c.id = p.cover_face AND c.person_id = p.id),
                             (SELECT c.id FROM smart_face c WHERE c.person_id = p.id
                              ORDER BY c.score * MIN(0.3, (c.x1 - c.x0) + (c.y1 - c.y0)) DESC LIMIT 1)),
                    x.n
             FROM person p JOIN (SELECT f.person_id AS pid, COUNT(DISTINCT f.asset_id) AS n FROM smart_face f
                                 JOIN asset a ON a.id = f.asset_id WHERE f.person_id IS NOT NULL AND {VISIBLE}
                                 GROUP BY f.person_id) x ON x.pid = p.id
             WHERE p.hidden = ?1 ORDER BY p.name = '', x.n DESC, p.id"
        ))?;
        let rows = st.query_map([hidden], |r| {
            Ok(PersonRow {
                id: r.get(0)?,
                name: r.get(1)?,
                hidden: r.get(2)?,
                face: r.get(3)?,
                count: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn update_person(&self, id: i64, name: Option<&str>, hidden: Option<bool>, cover: Option<i64>) -> Result<()> {
        let n = self.conn()?.execute(
            "UPDATE person SET name = COALESCE(?2, name), hidden = COALESCE(?3, hidden),
               cover_face = COALESCE(?4, cover_face) WHERE id = ?1",
            params![id, name.map(str::trim), hidden, cover],
        )?;
        if n == 0 {
            bail!("没有这个人物");
        }
        Ok(())
    }

    /// Everyone in `from` turns out to be `into`. A name is kept, whoever has it.
    pub fn merge_people(&self, into: i64, from: &[i64]) -> Result<()> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        for &id in from.iter().filter(|id| **id != into) {
            tx.execute("UPDATE smart_face SET person_id = ?1 WHERE person_id = ?2", [into, id])?;
            tx.execute(
                "UPDATE person SET name = COALESCE((SELECT name FROM person WHERE id = ?2), '') WHERE id = ?1 AND name = ''",
                [into, id],
            )?;
            tx.execute("DELETE FROM person WHERE id = ?1", [id])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The user says who these faces are: a person, somebody new (person 0, with an optional name),
    /// or nobody. Returns the person.
    pub fn assign_faces(&self, faces: &[i64], person: Option<i64>, name: Option<&str>) -> Result<Option<i64>> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let person = match person {
            Some(0) => {
                tx.execute(
                    "INSERT INTO person (name, created_at) VALUES (?1, ?2)",
                    params![name.unwrap_or("").trim(), now()],
                )?;
                Some(tx.last_insert_rowid())
            }
            p => p,
        };
        for f in faces {
            tx.execute(
                "UPDATE smart_face SET person_id = ?2, fixed = 1 WHERE id = ?1",
                params![f, person],
            )?;
        }
        tidy_people(&tx)?;
        tx.commit()?;
        Ok(person)
    }

    /// The person is not in these photos after all. Returns how many faces that changed.
    pub fn remove_from_person(&self, person: i64, assets: &[i64]) -> Result<usize> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let mut n = 0;
        for a in assets {
            n += tx.execute(
                "UPDATE smart_face SET person_id = NULL, fixed = 1 WHERE person_id = ?1 AND asset_id = ?2",
                [person, *a],
            )?;
        }
        tidy_people(&tx)?;
        tx.commit()?;
        Ok(n)
    }

    /// A square picture of one face, cached.
    pub fn face_picture(&self, face: i64) -> Result<PathBuf> {
        let conn = self.conn()?;
        let (asset, rect): (i64, [f64; 4]) = conn
            .query_row(
                "SELECT asset_id, x0, y0, x1, y1 FROM smart_face WHERE id = ?1",
                [face],
                |r| Ok((r.get(0)?, [r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?])),
            )
            .optional()?
            .context("没有这张脸")?;
        let row = self.asset_source(&conn, asset)?.context("没有这个项目")?;
        let out = thumbs::cache_path(&self.cache_dir, "faces", face);
        let stamp = out.with_extension("key");
        let key = format!("{asset}|{rect:?}|{}", row.picture_key());
        if out.is_file() && std::fs::read_to_string(&stamp).is_ok_and(|k| k == key) {
            return Ok(out);
        }
        let job = Job {
            asset_id: asset,
            tasks: vec![Task::Faces],
            row,
        };
        // Detailed enough for the face, not more.
        let share = (rect[2] - rect[0]).max(rect[3] - rect[1]).max(0.01);
        let edge = (260.0 / share).clamp(480.0, 6000.0) as u32;
        let img = match self.smart_picture(&job, edge)? {
            Some(img) => img,
            None => image::open(thumbs::cache_path(&self.cache_dir, "thumbs", asset))
                .context("所在硬盘没有连接")?
                .into_rgb8(),
        };
        save_face(&img, rect, &out)?;
        let _ = std::fs::write(&stamp, key);
        Ok(out)
    }
}

fn save_face(img: &RgbImage, rect: [f64; 4], out: &Path) -> Result<()> {
    let (w, h) = (img.width() as f64, img.height() as f64);
    let (cx, cy) = ((rect[0] + rect[2]) / 2.0 * w, (rect[1] + rect[3]) / 2.0 * h);
    // Some room around the face, as far as the picture goes.
    let side = (((rect[2] - rect[0]) * w).max((rect[3] - rect[1]) * h) * 1.5)
        .min(w)
        .min(h)
        .max(1.0);
    let x = (cx - side / 2.0).clamp(0.0, w - side) as u32;
    let y = (cy - side / 2.0).clamp(0.0, h - side) as u32;
    let crop = image::imageops::crop_imm(img, x, y, side as u32, side as u32).to_image();
    let small = image::DynamicImage::ImageRgb8(crop).thumbnail(200, 200);
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir)?;
    }
    small.save(out)?;
    Ok(())
}

/// People nobody named and who have no faces left are of no use.
fn tidy_people(conn: &Connection) -> Result<()> {
    conn.execute(
        "DELETE FROM person WHERE name = '' AND NOT EXISTS (SELECT 1 FROM smart_face f WHERE f.person_id = person.id)",
        [],
    )?;
    Ok(())
}

/// Results move to the asset that takes over another one's files.
pub(crate) fn merge(conn: &Connection, from: i64, into: i64) -> Result<()> {
    conn.prepare_cached(
        "UPDATE smart_face SET asset_id = ?2 WHERE asset_id = ?1
           AND NOT EXISTS (SELECT 1 FROM smart_face x WHERE x.asset_id = ?2)",
    )?
    .execute([from, into])?;
    for table in ["smart_state", "smart_clip", "smart_text"] {
        conn.prepare_cached(&format!(
            "UPDATE OR IGNORE {table} SET asset_id = ?2 WHERE asset_id = ?1"
        ))?
        .execute([from, into])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(dir.path()).unwrap();
        let c = lib.conn().unwrap();
        c.execute_batch(
            "INSERT INTO volume (id, volume_key, online) VALUES (1, 'v', 1);
             INSERT INTO library_root (id, volume_id, rel_path, added_at) VALUES (1, 1, '', '');
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 9)
             INSERT INTO asset (id, kind, volume_id, dir_rel, thumb_key, primary_file_id, created_at, updated_at)
               SELECT i, CASE WHEN i = 9 THEN 'video' ELSE 'photo' END, 1, '', 'k' || i, i, '', '' FROM n;",
        )
        .unwrap();
        c.execute_batch(
            "INSERT INTO file (id, volume_id, root_id, rel_path, dir_rel, name, stem_lower, ext, media_class, size, mtime, asset_id, role)
               SELECT id, 1, 1, id || '.jpg', '', id || '.jpg', id, 'jpg', 'image', 1, '', id, 'primary' FROM asset;",
        )
        .unwrap();
        drop(c);
        (dir, lib)
    }
    fn job(lib: &Library, task: Task, model: &str, id: i64) -> Job {
        lib.smart_jobs(&[(task, model.into())], id + 1, 1).unwrap().remove(0)
    }
    /// A direction for person `p`, a little different for every `i`.
    fn face(p: usize, i: usize) -> FoundFace {
        let mut v = vec![0.0f32; 64];
        v[p] = 1.0;
        v[20 + i] = 0.4;
        FoundFace {
            rect: [0.1, 0.1, 0.3, 0.3],
            score: 0.9,
            vector: v,
        }
    }
    fn who(lib: &Library, asset: i64) -> Vec<Option<i64>> {
        let c = lib.conn().unwrap();
        let mut st = c
            .prepare("SELECT person_id FROM smart_face WHERE asset_id = ?1 ORDER BY id")
            .unwrap();
        let r = st.query_map([asset], |r| r.get(0)).unwrap();
        r.map(|x| x.unwrap()).collect()
    }

    #[test]
    fn work_is_done_once_per_model_and_picture() {
        let (_d, lib) = library();
        let tasks = [(Task::Clip, "m1".to_string()), (Task::Text, "t1".to_string())];
        let jobs = lib.smart_jobs(&tasks, i64::MAX, 100).unwrap();
        assert_eq!(jobs.len(), 9);
        // The video has no text to read.
        assert_eq!((jobs[0].asset_id, jobs[0].tasks.as_slice()), (9, &[Task::Clip][..]));
        assert_eq!(jobs[1].tasks, [Task::Clip, Task::Text]);
        for j in &jobs {
            lib.save_clip(j, "m1", &[1.0, j.asset_id as f32]).unwrap();
        }
        lib.save_smart_error(&jobs[1], Task::Text, "t1", &anyhow::anyhow!("broken"))
            .unwrap();
        let left = lib.smart_jobs(&tasks, i64::MAX, 100).unwrap();
        assert_eq!(left.len(), 7);
        assert!(left.iter().all(|j| j.tasks == [Task::Text]));
        assert_eq!(
            lib.smart_counts(Task::Text, "t1").unwrap(),
            Counts {
                total: 8,
                done: 1,
                failed: 1
            }
        );
        assert_eq!(lib.retry_smart().unwrap(), 1);
        // Another model, or a picture that was turned.
        assert_eq!(
            lib.smart_jobs(&[(Task::Clip, "m2".into())], i64::MAX, 100)
                .unwrap()
                .len(),
            9
        );
        lib.edit_pictures(&[4], &crate::picture::PictureChange::Turn(1))
            .unwrap();
        let again = lib.smart_jobs(&tasks[..1], i64::MAX, 100).unwrap();
        assert_eq!(again.iter().map(|j| j.asset_id).collect::<Vec<_>>(), [4]);
        lib.save_clip(&again[0], "m1", &[1.0, 4.0]).unwrap();
        assert!(lib.smart_jobs(&tasks[..1], i64::MAX, 100).unwrap().is_empty());
    }

    #[test]
    fn finds_the_closest_pictures() {
        let (_d, lib) = library();
        for id in 1..=5 {
            let j = job(&lib, Task::Clip, "m", id);
            let a = id as f32 * 0.3;
            lib.save_clip(&j, "m", &[a.cos(), a.sin(), 0.0]).unwrap();
        }
        let q = quantize(&[(0.65f32).cos(), (0.65f32).sin(), 0.0]);
        let ids = |f: &Filter| -> Vec<i64> { lib.nearest(&q, f, 3).unwrap().iter().map(|h| h.0).collect() };
        assert_eq!(ids(&Filter::default()), [2, 3, 1]);
        // The filter applies, and new results show up without loading everything again.
        lib.conn()
            .unwrap()
            .execute("UPDATE asset SET favorite = 1 WHERE id IN (3, 5, 7)", [])
            .unwrap();
        let fav = Filter {
            favorite: Some("1".into()),
            ..Default::default()
        };
        assert_eq!(ids(&fav), [3, 5]);
        let j = job(&lib, Task::Clip, "m", 7);
        lib.save_clip(&j, "m", &[(0.64f32).cos(), (0.64f32).sin(), 0.0])
            .unwrap();
        assert_eq!(ids(&fav), [7, 3, 5]);
        assert!(lib.nearest(&[1, 2], &fav, 3).unwrap().is_empty());
    }

    #[test]
    fn groups_faces_and_keeps_corrections() {
        let (_d, lib) = library();
        // Person 0 in photos 1..=4, person 1 in 3..=5, somebody seen only once in 6.
        for id in 1..=6usize {
            let mut f = Vec::new();
            if id <= 4 {
                f.push(face(0, id));
            }
            if (3..=5).contains(&id) {
                f.push(face(1, id));
            }
            if id == 6 {
                f.push(face(2, id));
            }
            lib.save_faces(&job(&lib, Task::Faces, "f", id as i64), "f", &f)
                .unwrap();
        }
        assert_eq!(lib.group_faces(|| false).unwrap(), 7);
        let people = lib.people(false).unwrap();
        assert_eq!(people.iter().map(|p| p.count).collect::<Vec<_>>(), [4, 3]);
        let (a, b) = (people[0].id, people[1].id);
        assert_eq!(who(&lib, 3), [Some(a), Some(b)]);
        assert_eq!(who(&lib, 6), [None]);
        lib.update_person(a, Some(" 小明 "), None, None).unwrap();

        // Not him: stays that way when grouping runs again.
        let c = lib.conn().unwrap();
        let wrong: i64 = c
            .query_row(
                "SELECT id FROM smart_face WHERE asset_id = 4 AND person_id = ?1",
                [a],
                |r| r.get(0),
            )
            .unwrap();
        lib.assign_faces(&[wrong], None, None).unwrap();
        assert_eq!(lib.group_faces(|| false).unwrap(), 0);
        assert_eq!(who(&lib, 4), [None, Some(b)]);

        // Looking at a photo again keeps who is in it.
        lib.save_faces(&job(&lib, Task::Faces, "f2", 3), "f2", &[face(1, 3), face(0, 3)])
            .unwrap();
        assert_eq!(who(&lib, 3), [Some(a), Some(b)]);

        // Search by person: both have to be there.
        let count = |p: String| {
            let f = Filter {
                person: Some(p),
                ..Default::default()
            };
            let (w, args) = f.sql();
            c.query_row(
                &format!("SELECT COUNT(*) FROM asset a WHERE {w}"),
                rusqlite::params_from_iter(args),
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
        };
        assert_eq!((count(a.to_string()), count(format!("{a}|{b}"))), (3, 1));

        lib.merge_people(b, &[a]).unwrap();
        let people = lib.people(false).unwrap();
        assert_eq!((people.len(), people[0].name.as_str(), people[0].count), (1, "小明", 5));
        let new = lib.assign_faces(&[wrong], Some(0), Some("小红")).unwrap().unwrap();
        assert_eq!(who(&lib, 4)[0], Some(new));
    }

    #[test]
    fn text_is_searchable() {
        let (_d, lib) = library();
        let line = |t: &str| FoundLine {
            text: t.into(),
            corners: [[0.0; 2]; 4],
        };
        lib.save_text(
            &job(&lib, Task::Text, "t", 2),
            "t",
            &[line("西湖 风景区"), line("100% 门票")],
        )
        .unwrap();
        let c = lib.conn().unwrap();
        let find = |q: &str| -> Vec<i64> {
            let f = Filter {
                q: Some(q.into()),
                ..Default::default()
            };
            let (w, args) = f.sql();
            let mut st = c.prepare(&format!("SELECT a.id FROM asset a WHERE {w}")).unwrap();
            let r = st.query_map(rusqlite::params_from_iter(args), |r| r.get(0)).unwrap();
            r.map(|x| x.unwrap()).collect()
        };
        assert_eq!(find("风景 100%"), [2]);
        assert!(find("东湖").is_empty());
        assert_eq!(Library::smart_detail(&c, 2).unwrap()["text"], "西湖 风景区\n100% 门票");
    }
}
