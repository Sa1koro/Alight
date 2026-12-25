//! AI hand-off: "stories" (素材包) of selected assets plus the user's own words, turned into
//! privacy-filtered context (Markdown + JSON + small JPEG previews) for AI clients, and
//! AI-written outputs and memories stored back in the library.
//!
//! Read-only with respect to media volumes. Writes go to the library database, the library
//! cache, and (Obsidian export only) to a vault folder the user configured, which must not be
//! inside a media root.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::db::now;
use crate::library::{source_row, SOURCE_COLS};
use crate::media::MediaClass;
use crate::query::{Filter, VISIBLE};
use crate::{paths, thumbs, Library};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS ai_story (
    id          INTEGER PRIMARY KEY,
    title       TEXT NOT NULL,
    note        TEXT NOT NULL DEFAULT '',
    purpose     TEXT NOT NULL DEFAULT 'free',   -- social | memoir | profile | free
    platforms   TEXT NOT NULL DEFAULT '[]',     -- JSON array, for purpose = social
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    obsidian_path TEXT                          -- note file last exported to, relative to the vault
);
CREATE TABLE IF NOT EXISTS ai_story_asset (
    story_id INTEGER NOT NULL REFERENCES ai_story(id) ON DELETE CASCADE,
    asset_id INTEGER NOT NULL REFERENCES asset(id) ON DELETE CASCADE,
    seq      INTEGER NOT NULL,
    caption  TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (story_id, asset_id)
);
CREATE TABLE IF NOT EXISTS ai_output (
    id         INTEGER PRIMARY KEY,
    story_id   INTEGER REFERENCES ai_story(id) ON DELETE CASCADE,
    kind       TEXT NOT NULL,                   -- e.g. xiaohongshu | moments | weibo | instagram | memoir | profile | free
    title      TEXT NOT NULL DEFAULT '',
    content    TEXT NOT NULL,
    source     TEXT NOT NULL,                   -- builtin | mcp | api | manual
    model      TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS ai_output_story ON ai_output(story_id);
-- Things an AI learned about the user (profile), kept here so the user can see, edit and delete them.
CREATE TABLE IF NOT EXISTS ai_memory (
    id         INTEGER PRIMARY KEY,
    topic      TEXT NOT NULL DEFAULT 'general',
    content    TEXT NOT NULL,
    source     TEXT NOT NULL,
    story_id   INTEGER REFERENCES ai_story(id) ON DELETE SET NULL,
    created_at TEXT NOT NULL
);
";

/// Create the AI tables. Kept outside the numbered migrations; every statement is idempotent.
pub fn ensure_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(SCHEMA)?;
    Ok(())
}

// ---------- settings ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Privacy {
    /// exact | approx (about 1 km) | off
    pub gps: String,
    /// off | folder (last two folder names + file name) | full (drive path)
    pub paths: String,
    /// Attach previews of the photos.
    pub images: bool,
    /// Long edge of attached previews.
    pub image_edge: u32,
    /// Camera, lens and exposure.
    pub camera: bool,
}
impl Default for Privacy {
    fn default() -> Self {
        Privacy {
            gps: "approx".into(),
            paths: "folder".into(),
            images: true,
            image_edge: 1024,
            camera: true,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Provider {
    /// openai (any OpenAI-compatible endpoint: Ollama, LM Studio, DeepSeek, Qwen, OpenRouter...) | anthropic
    pub kind: String,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// MCP endpoint (/mcp) answers only when enabled.
    pub mcp_enabled: bool,
    /// Bearer token MCP clients must send.
    pub token: String,
    /// Let MCP clients save outputs, memories and stories, and export to Obsidian.
    pub mcp_write: bool,
    pub privacy: Privacy,
    pub provider: Provider,
    /// Obsidian vault folder and the sub-folder Alight writes into.
    pub obsidian_vault: String,
    pub obsidian_folder: String,
    /// Base URL used in links back to Alight (in Obsidian notes); empty = this server's local address.
    pub public_url: String,
}
impl Default for Settings {
    fn default() -> Self {
        Settings {
            mcp_enabled: false,
            token: String::new(),
            mcp_write: true,
            privacy: Privacy::default(),
            provider: Provider::default(),
            obsidian_vault: String::new(),
            obsidian_folder: "栖光".into(),
            public_url: String::new(),
        }
    }
}

pub fn new_token() -> String {
    // 128 bits from the OS-seeded hasher keys plus time; good enough for a local bearer token.
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    for i in 0..4u64 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(i);
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
        );
        out.push_str(&format!("{:08x}", h.finish() as u32));
    }
    out
}

pub fn load_settings(conn: &Connection) -> Result<Settings> {
    let raw: Option<String> = conn
        .query_row("SELECT value FROM setting WHERE key = 'ai'", [], |r| r.get(0))
        .optional()?;
    let mut s: Settings = raw.and_then(|r| serde_json::from_str(&r).ok()).unwrap_or_default();
    if s.token.is_empty() {
        s.token = new_token();
        save_settings(conn, &s)?;
    }
    Ok(s)
}

pub fn save_settings(conn: &Connection, s: &Settings) -> Result<()> {
    conn.execute(
        "INSERT INTO setting (key, value) VALUES ('ai', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [serde_json::to_string(s)?],
    )?;
    Ok(())
}

// ---------- stories ----------

#[derive(Debug, Clone, Deserialize)]
pub struct NewStory {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub purpose: String,
    #[serde(default)]
    pub platforms: Vec<String>,
    pub asset_ids: Vec<i64>,
    /// Optional per-photo notes, keyed by asset id.
    #[serde(default)]
    pub captions: BTreeMap<i64, String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct StoryPatch {
    pub title: Option<String>,
    pub note: Option<String>,
    pub purpose: Option<String>,
    pub platforms: Option<Vec<String>>,
    pub captions: Option<BTreeMap<i64, String>>,
    pub add_assets: Option<Vec<i64>>,
    pub remove_assets: Option<Vec<i64>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StorySummary {
    pub id: i64,
    pub title: String,
    pub note: String,
    pub purpose: String,
    pub count: i64,
    pub outputs: i64,
    pub cover: Option<i64>,
    pub first_taken: Option<String>,
    pub last_taken: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Output {
    pub id: i64,
    pub story_id: Option<i64>,
    pub kind: String,
    pub title: String,
    pub content: String,
    pub source: String,
    pub model: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Story {
    pub id: i64,
    pub title: String,
    pub note: String,
    pub purpose: String,
    pub platforms: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
    pub obsidian_path: Option<String>,
    /// (asset id, caption) in story order.
    pub assets: Vec<StoryAsset>,
    pub outputs: Vec<Output>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StoryAsset {
    pub id: i64,
    pub caption: String,
}

pub const PURPOSES: &[&str] = &["social", "memoir", "profile", "free"];

fn norm_purpose(p: &str) -> String {
    if PURPOSES.contains(&p) {
        p.to_string()
    } else {
        "free".to_string()
    }
}

/// Visible assets among `ids`, ordered by capture time (oldest first), unknown dates last.
fn chronological(conn: &Connection, ids: &[i64]) -> Result<Vec<i64>> {
    let mut rows: Vec<(Option<String>, i64)> = Vec::new();
    for chunk in ids.chunks(900) {
        let mut st = conn.prepare(&format!(
            "SELECT a.taken_at_local, a.id FROM asset a WHERE {VISIBLE} AND a.id IN ({})",
            vec!["?"; chunk.len()].join(",")
        ))?;
        for r in st.query_map(rusqlite::params_from_iter(chunk), |r| Ok((r.get(0)?, r.get(1)?)))? {
            rows.push(r?);
        }
    }
    rows.sort_by(|a, b| match (&a.0, &b.0) {
        (Some(x), Some(y)) => x.cmp(y).then(a.1.cmp(&b.1)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.1.cmp(&b.1),
    });
    rows.dedup_by_key(|r| r.1);
    Ok(rows.into_iter().map(|r| r.1).collect())
}

pub fn create_story(conn: &Connection, s: &NewStory) -> Result<i64> {
    let ids = chronological(conn, &s.asset_ids)?;
    if ids.is_empty() {
        bail!("没有可用的照片或视频（可能已被移除）");
    }
    let title = if s.title.trim().is_empty() {
        default_title(conn, &ids)?
    } else {
        s.title.trim().to_string()
    };
    let t = now();
    conn.execute(
        "INSERT INTO ai_story (title, note, purpose, platforms, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        params![title, s.note.trim(), norm_purpose(&s.purpose), serde_json::to_string(&s.platforms)?, t],
    )?;
    let id = conn.last_insert_rowid();
    for (i, a) in ids.iter().enumerate() {
        conn.execute(
            "INSERT INTO ai_story_asset (story_id, asset_id, seq, caption) VALUES (?1, ?2, ?3, ?4)",
            params![id, a, i as i64, s.captions.get(a).map(|c| c.trim()).unwrap_or("")],
        )?;
    }
    Ok(id)
}

fn default_title(conn: &Connection, ids: &[i64]) -> Result<String> {
    let (first, last) = date_span(conn, ids)?;
    Ok(match (first, last) {
        (Some(a), Some(b)) if a[..10] == b[..10] => format!("{} 的 {} 个瞬间", &a[..10], ids.len()),
        (Some(a), Some(b)) => format!("{} 至 {}", &a[..10], &b[..10]),
        _ => format!("{} 个素材", ids.len()),
    })
}

fn date_span(conn: &Connection, ids: &[i64]) -> Result<(Option<String>, Option<String>)> {
    let mut first: Option<String> = None;
    let mut last: Option<String> = None;
    for chunk in ids.chunks(900) {
        let (a, b): (Option<String>, Option<String>) = conn.query_row(
            &format!(
                "SELECT MIN(taken_at_local), MAX(taken_at_local) FROM asset WHERE id IN ({})",
                vec!["?"; chunk.len()].join(",")
            ),
            rusqlite::params_from_iter(chunk),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        first = match (first, a) {
            (Some(x), Some(y)) => Some(x.min(y)),
            (x, y) => x.or(y),
        };
        last = match (last, b) {
            (Some(x), Some(y)) => Some(x.max(y)),
            (x, y) => x.or(y),
        };
    }
    Ok((first, last))
}

pub fn list_stories(conn: &Connection, limit: i64) -> Result<Vec<StorySummary>> {
    let mut st = conn.prepare(
        "SELECT s.id, s.title, s.note, s.purpose, s.created_at, s.updated_at,
                (SELECT COUNT(*) FROM ai_story_asset x WHERE x.story_id = s.id),
                (SELECT COUNT(*) FROM ai_output o WHERE o.story_id = s.id),
                (SELECT x.asset_id FROM ai_story_asset x WHERE x.story_id = s.id ORDER BY x.seq LIMIT 1),
                (SELECT MIN(a.taken_at_local) FROM ai_story_asset x JOIN asset a ON a.id = x.asset_id WHERE x.story_id = s.id),
                (SELECT MAX(a.taken_at_local) FROM ai_story_asset x JOIN asset a ON a.id = x.asset_id WHERE x.story_id = s.id)
         FROM ai_story s ORDER BY s.updated_at DESC, s.id DESC LIMIT ?1",
    )?;
    let rows = st.query_map([limit], |r| {
        Ok(StorySummary {
            id: r.get(0)?,
            title: r.get(1)?,
            note: r.get(2)?,
            purpose: r.get(3)?,
            created_at: r.get(4)?,
            updated_at: r.get(5)?,
            count: r.get(6)?,
            outputs: r.get(7)?,
            cover: r.get(8)?,
            first_taken: r.get(9)?,
            last_taken: r.get(10)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn output_row(r: &rusqlite::Row) -> rusqlite::Result<Output> {
    Ok(Output {
        id: r.get(0)?,
        story_id: r.get(1)?,
        kind: r.get(2)?,
        title: r.get(3)?,
        content: r.get(4)?,
        source: r.get(5)?,
        model: r.get(6)?,
        created_at: r.get(7)?,
    })
}
const OUTPUT_COLS: &str = "id, story_id, kind, title, content, source, model, created_at";

pub fn story(conn: &Connection, id: i64) -> Result<Story> {
    let mut s = conn
        .query_row(
            "SELECT id, title, note, purpose, platforms, created_at, updated_at, obsidian_path FROM ai_story WHERE id = ?1",
            [id],
            |r| {
                Ok(Story {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    note: r.get(2)?,
                    purpose: r.get(3)?,
                    platforms: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(),
                    created_at: r.get(5)?,
                    updated_at: r.get(6)?,
                    obsidian_path: r.get(7)?,
                    assets: Vec::new(),
                    outputs: Vec::new(),
                })
            },
        )
        .optional()?
        .with_context(|| format!("素材包 {id} 不存在"))?;
    let mut st = conn.prepare(
        "SELECT x.asset_id, x.caption FROM ai_story_asset x JOIN asset a ON a.id = x.asset_id
         WHERE x.story_id = ?1 AND a.hidden = 0 ORDER BY x.seq",
    )?;
    s.assets = st
        .query_map([id], |r| {
            Ok(StoryAsset {
                id: r.get(0)?,
                caption: r.get(1)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    let mut st = conn.prepare(&format!(
        "SELECT {OUTPUT_COLS} FROM ai_output WHERE story_id = ?1 ORDER BY id DESC"
    ))?;
    s.outputs = st.query_map([id], output_row)?.collect::<Result<_, _>>()?;
    Ok(s)
}

pub fn update_story(conn: &Connection, id: i64, p: &StoryPatch) -> Result<()> {
    story(conn, id)?;
    if let Some(t) = &p.title {
        conn.execute("UPDATE ai_story SET title = ?2 WHERE id = ?1", params![id, t.trim()])?;
    }
    if let Some(n) = &p.note {
        conn.execute("UPDATE ai_story SET note = ?2 WHERE id = ?1", params![id, n.trim()])?;
    }
    if let Some(pp) = &p.purpose {
        conn.execute(
            "UPDATE ai_story SET purpose = ?2 WHERE id = ?1",
            params![id, norm_purpose(pp)],
        )?;
    }
    if let Some(pl) = &p.platforms {
        conn.execute(
            "UPDATE ai_story SET platforms = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(pl)?],
        )?;
    }
    if let Some(rm) = &p.remove_assets {
        for a in rm {
            conn.execute(
                "DELETE FROM ai_story_asset WHERE story_id = ?1 AND asset_id = ?2",
                params![id, a],
            )?;
        }
    }
    if let Some(add) = &p.add_assets {
        let mut all: Vec<i64> = story(conn, id)?.assets.iter().map(|a| a.id).collect();
        all.extend(add);
        let ordered = chronological(conn, &all)?;
        for (i, a) in ordered.iter().enumerate() {
            conn.execute(
                "INSERT INTO ai_story_asset (story_id, asset_id, seq) VALUES (?1, ?2, ?3)
                 ON CONFLICT(story_id, asset_id) DO UPDATE SET seq = excluded.seq",
                params![id, a, i as i64],
            )?;
        }
    }
    if let Some(c) = &p.captions {
        for (a, text) in c {
            conn.execute(
                "UPDATE ai_story_asset SET caption = ?3 WHERE story_id = ?1 AND asset_id = ?2",
                params![id, a, text.trim()],
            )?;
        }
    }
    conn.execute("UPDATE ai_story SET updated_at = ?2 WHERE id = ?1", params![id, now()])?;
    Ok(())
}

pub fn delete_story(conn: &Connection, id: i64) -> Result<()> {
    conn.execute("DELETE FROM ai_story WHERE id = ?1", [id])?;
    Ok(())
}

pub fn add_output(
    conn: &Connection,
    story_id: Option<i64>,
    kind: &str,
    title: &str,
    content: &str,
    source: &str,
    model: Option<&str>,
) -> Result<i64> {
    if content.trim().is_empty() {
        bail!("内容为空");
    }
    if let Some(s) = story_id {
        story(conn, s)?;
        conn.execute("UPDATE ai_story SET updated_at = ?2 WHERE id = ?1", params![s, now()])?;
    }
    conn.execute(
        "INSERT INTO ai_output (story_id, kind, title, content, source, model, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![story_id, kind.trim(), title.trim(), content.trim(), source, model, now()],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn update_output(conn: &Connection, id: i64, title: Option<&str>, content: Option<&str>) -> Result<()> {
    if let Some(t) = title {
        conn.execute("UPDATE ai_output SET title = ?2 WHERE id = ?1", params![id, t.trim()])?;
    }
    if let Some(c) = content {
        conn.execute("UPDATE ai_output SET content = ?2 WHERE id = ?1", params![id, c.trim()])?;
    }
    Ok(())
}

pub fn delete_output(conn: &Connection, id: i64) -> Result<()> {
    conn.execute("DELETE FROM ai_output WHERE id = ?1", [id])?;
    Ok(())
}

// ---------- memories (user profile) ----------

#[derive(Debug, Clone, Serialize)]
pub struct Memory {
    pub id: i64,
    pub topic: String,
    pub content: String,
    pub source: String,
    pub story_id: Option<i64>,
    pub created_at: String,
}

pub fn memories(conn: &Connection) -> Result<Vec<Memory>> {
    let mut st =
        conn.prepare("SELECT id, topic, content, source, story_id, created_at FROM ai_memory ORDER BY topic, id")?;
    let rows = st.query_map([], |r| {
        Ok(Memory {
            id: r.get(0)?,
            topic: r.get(1)?,
            content: r.get(2)?,
            source: r.get(3)?,
            story_id: r.get(4)?,
            created_at: r.get(5)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn add_memory(conn: &Connection, topic: &str, content: &str, source: &str, story_id: Option<i64>) -> Result<i64> {
    if content.trim().is_empty() {
        bail!("内容为空");
    }
    let topic = if topic.trim().is_empty() {
        "general"
    } else {
        topic.trim()
    };
    conn.execute(
        "INSERT INTO ai_memory (topic, content, source, story_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![topic, content.trim(), source, story_id, now()],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn update_memory(conn: &Connection, id: i64, topic: Option<&str>, content: Option<&str>) -> Result<()> {
    if let Some(t) = topic {
        conn.execute("UPDATE ai_memory SET topic = ?2 WHERE id = ?1", params![id, t.trim()])?;
    }
    if let Some(c) = content {
        conn.execute("UPDATE ai_memory SET content = ?2 WHERE id = ?1", params![id, c.trim()])?;
    }
    Ok(())
}

pub fn delete_memory(conn: &Connection, id: i64) -> Result<()> {
    conn.execute("DELETE FROM ai_memory WHERE id = ?1", [id])?;
    Ok(())
}

// ---------- asset facts (privacy-filtered) ----------

#[derive(Debug, Clone, Serialize, Default)]
pub struct Facts {
    pub id: i64,
    pub kind: String,
    /// Wall-clock capture time, "YYYY-MM-DD HH:MM".
    pub taken: Option<String>,
    /// True when the date comes from the file name or modification time.
    pub date_guessed: bool,
    pub utc_offset: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub duration_s: Option<f64>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// "中国 浙江省 杭州市 西湖区", under the same setting as the coordinates.
    pub place: Option<String>,
    pub altitude_m: Option<i64>,
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub exposure: Option<String>,
    pub file: Option<String>,
    pub folder: Option<String>,
    pub favorite: bool,
    pub rating: i64,
    pub tags: Vec<String>,
    pub albums: Vec<String>,
    /// The asset's own notes (edited in the viewer).
    pub notes: Option<String>,
    pub caption: String,
}

fn round_to(v: f64, step: f64) -> f64 {
    (v / step).round() * step
}

fn fmt_exposure(f: Option<f64>, s: Option<f64>, iso: Option<i64>, focal: Option<f64>) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(f) = focal.filter(|v| *v > 0.0) {
        parts.push(format!("{f:.0}mm"));
    }
    if let Some(f) = f.filter(|v| *v > 0.0) {
        parts.push(format!("f/{f:.1}"));
    }
    if let Some(s) = s.filter(|v| *v > 0.0) {
        parts.push(if s < 1.0 {
            format!("1/{:.0}s", 1.0 / s)
        } else {
            format!("{s:.1}s")
        });
    }
    if let Some(i) = iso {
        parts.push(format!("ISO{i}"));
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// Metadata for `ids` in the same order, filtered by `p`. Unknown ids are skipped.
pub fn facts(conn: &Connection, ids: &[i64], p: &Privacy) -> Result<Vec<Facts>> {
    let mut st = conn.prepare(
        "SELECT a.id, a.kind, a.taken_at_local, a.date_source, a.tz_offset_min, a.width, a.height, a.orientation,
                a.duration_ms, a.latitude, a.longitude, a.altitude, a.make, a.model, a.lens, a.f_number,
                a.exposure_s, a.iso, a.focal_mm, a.favorite, a.rating, f.name, f.rel_path, v.last_mount, a.notes
         FROM asset a LEFT JOIN file f ON f.id = a.primary_file_id LEFT JOIN volume v ON v.id = f.volume_id
         WHERE a.id = ?1",
    )?;
    let mut tag_st = conn.prepare(
        "SELECT t.name FROM asset_tag x JOIN tag t ON t.id = x.tag_id WHERE x.asset_id = ?1 ORDER BY t.name",
    )?;
    let mut album_st = conn.prepare(
        "SELECT c.name FROM collection_asset x JOIN collection c ON c.id = x.collection_id WHERE x.asset_id = ?1 ORDER BY c.name",
    )?;
    let mut out = Vec::new();
    for &id in ids {
        let row = st
            .query_row([id], |r| {
                let (mut w, mut h): (Option<i64>, Option<i64>) = (r.get(5)?, r.get(6)?);
                if matches!(r.get::<_, Option<i64>>(7)?, Some(5..=8)) {
                    std::mem::swap(&mut w, &mut h);
                }
                let taken: Option<String> = r.get(2)?;
                let src: Option<String> = r.get(3)?;
                let tz: Option<i64> = r.get(4)?;
                let (lat, lon): (Option<f64>, Option<f64>) = (r.get(9)?, r.get(10)?);
                let (lat, lon) = match p.gps.as_str() {
                    "exact" => (lat.map(|v| round_to(v, 1e-5)), lon.map(|v| round_to(v, 1e-5))),
                    "off" => (None, None),
                    _ => (lat.map(|v| round_to(v, 0.01)), lon.map(|v| round_to(v, 0.01))),
                };
                let make: Option<String> = r.get(12)?;
                let model: Option<String> = r.get(13)?;
                let camera = match (make, model) {
                    (Some(a), Some(b)) => Some(crate::query::camera_label(&a, &b)),
                    (None, Some(b)) => Some(b),
                    (Some(a), None) => Some(a),
                    _ => None,
                };
                let name: Option<String> = r.get(21)?;
                let rel: Option<String> = r.get(22)?;
                let mount: Option<String> = r.get(23)?;
                let (file, folder) = match p.paths.as_str() {
                    "off" => (None, None),
                    "full" => (
                        name.clone(),
                        rel.as_deref().map(|rel| {
                            let parent = paths::parent_rel(rel);
                            match &mount {
                                Some(m) => paths::join(Path::new(m), parent).to_string_lossy().into_owned(),
                                None => parent.to_string(),
                            }
                        }),
                    ),
                    _ => (
                        name.clone(),
                        rel.as_deref().map(|rel| {
                            let parts: Vec<&str> =
                                paths::parent_rel(rel).split('/').filter(|s| !s.is_empty()).collect();
                            parts[parts.len().saturating_sub(2)..].join("/")
                        }),
                    ),
                };
                Ok(Facts {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    taken: taken.map(|t| t.replace('T', " ").chars().take(16).collect()),
                    date_guessed: matches!(src.as_deref(), None | Some("filename") | Some("mtime")),
                    utc_offset: tz.map(|m| {
                        format!(
                            "UTC{}{:02}:{:02}",
                            if m < 0 { '-' } else { '+' },
                            m.abs() / 60,
                            m.abs() % 60
                        )
                    }),
                    width: w,
                    height: h,
                    duration_s: r.get::<_, Option<i64>>(8)?.map(|ms| (ms as f64 / 100.0).round() / 10.0),
                    lat,
                    lon,
                    place: None,
                    altitude_m: if p.gps == "off" {
                        None
                    } else {
                        r.get::<_, Option<f64>>(11)?.map(|v| v.round() as i64)
                    },
                    camera: camera.filter(|_| p.camera),
                    lens: r.get::<_, Option<String>>(14)?.filter(|_| p.camera),
                    exposure: if p.camera {
                        fmt_exposure(r.get(15)?, r.get(16)?, r.get(17)?, r.get(18)?)
                    } else {
                        None
                    },
                    file: file.filter(|s| !s.is_empty()),
                    folder: folder.filter(|s| !s.is_empty()),
                    favorite: r.get::<_, i64>(19)? != 0,
                    rating: r.get(20)?,
                    tags: Vec::new(),
                    albums: Vec::new(),
                    notes: r.get::<_, Option<String>>(24)?.filter(|s| !s.trim().is_empty()),
                    caption: String::new(),
                })
            })
            .optional()?;
        if let Some(mut f) = row {
            if p.gps != "off" {
                f.place = crate::places::of_asset(conn, id)?.map(|x| x.path().replace('/', " "));
            }
            f.tags = tag_st.query_map([id], |r| r.get(0))?.collect::<Result<_, _>>()?;
            f.albums = album_st.query_map([id], |r| r.get(0))?.collect::<Result<_, _>>()?;
            out.push(f);
        }
    }
    Ok(out)
}

fn kind_label(k: &str) -> &'static str {
    match k {
        "photo" => "照片",
        "video" => "视频",
        "live" => "实况照片",
        "pano360" => "360° 全景",
        "audio" => "音频",
        _ => "其他",
    }
}

/// Shortest decimal form (approximate positions are already rounded to 0.01°).
fn coord(v: f64) -> String {
    let s = format!("{v:.5}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// One Markdown block per asset; shared by story context, search results and Obsidian notes.
pub fn facts_markdown(f: &Facts, n: usize) -> String {
    let mut s = format!("### {n}. {}", kind_label(&f.kind));
    if let Some(t) = &f.taken {
        s.push_str(&format!(" · {t}{}", if f.date_guessed { "（日期为推测）" } else { "" }));
    }
    s.push_str(&format!("\n- 素材 ID：{}\n", f.id));
    if !f.caption.is_empty() {
        s.push_str(&format!("- 用户说明：{}\n", f.caption));
    }
    if let Some(p) = &f.place {
        s.push_str(&format!("- 地点：{p}\n"));
    }
    if let (Some(lat), Some(lon)) = (f.lat, f.lon) {
        s.push_str(&format!("- 位置：{}, {}", coord(lat), coord(lon)));
        if let Some(a) = f.altitude_m {
            s.push_str(&format!("（海拔 {a} m）"));
        }
        s.push('\n');
    }
    if let Some(o) = &f.utc_offset {
        s.push_str(&format!("- 时区：{o}\n"));
    }
    let mut dev = Vec::new();
    if let Some(c) = &f.camera {
        dev.push(c.clone());
    }
    if let Some(l) = &f.lens {
        dev.push(l.clone());
    }
    if let Some(e) = &f.exposure {
        dev.push(e.clone());
    }
    if !dev.is_empty() {
        s.push_str(&format!("- 设备：{}\n", dev.join(" · ")));
    }
    if let (Some(w), Some(h)) = (f.width, f.height) {
        s.push_str(&format!("- 尺寸：{w}×{h}"));
        if let Some(d) = f.duration_s {
            s.push_str(&format!("，时长 {d} 秒"));
        }
        s.push('\n');
    }
    if let Some(folder) = &f.folder {
        s.push_str(&format!("- 文件夹：{folder}\n"));
    }
    if let Some(file) = &f.file {
        s.push_str(&format!("- 文件名：{file}\n"));
    }
    if f.favorite || f.rating > 0 {
        s.push_str(&format!(
            "- 收藏/评分：{}{}\n",
            if f.favorite { "♥ " } else { "" },
            "★".repeat(f.rating.clamp(0, 5) as usize)
        ));
    }
    if !f.tags.is_empty() {
        s.push_str(&format!("- 标签：{}\n", f.tags.join("、")));
    }
    if !f.albums.is_empty() {
        s.push_str(&format!("- 相册：{}\n", f.albums.join("、")));
    }
    if let Some(n) = &f.notes {
        s.push_str(&format!("- 备注：{}\n", n.replace('\n', " ")));
    }
    s
}

/// Facts for a story, with the per-photo captions filled in.
pub fn story_facts(conn: &Connection, s: &Story, p: &Privacy) -> Result<Vec<Facts>> {
    let ids: Vec<i64> = s.assets.iter().map(|a| a.id).collect();
    let mut f = facts(conn, &ids, p)?;
    for x in &mut f {
        if let Some(a) = s.assets.iter().find(|a| a.id == x.id) {
            x.caption = a.caption.clone();
        }
    }
    Ok(f)
}

pub fn story_markdown(s: &Story, facts: &[Facts]) -> String {
    let mut out = format!("# 素材包：{}\n\n", s.title);
    if !s.note.is_empty() {
        out.push_str(&format!("## 用户的说明\n\n{}\n\n", s.note));
    }
    let dates: Vec<&String> = facts.iter().filter_map(|f| f.taken.as_ref()).collect();
    if let (Some(a), Some(b)) = (dates.iter().min(), dates.iter().max()) {
        out.push_str(&format!("时间范围：{a} 至 {b}；共 {} 个素材。\n\n", facts.len()));
    }
    out.push_str("## 素材（按拍摄时间排序）\n\n");
    for (i, f) in facts.iter().enumerate() {
        out.push_str(&facts_markdown(f, i + 1));
        out.push('\n');
    }
    out
}

// ---------- prompt presets ----------

pub struct Preset {
    pub key: &'static str,
    pub label: &'static str,
    pub instructions: &'static str,
}

pub const PLATFORMS: &[(&str, &str)] = &[
    (
        "xiaohongshu",
        "小红书：标题 ≤20 字 + 正文 300 字内，分段、适量 emoji，结尾 5–8 个话题标签",
    ),
    ("moments", "朋友圈：1–3 句，口语、克制，不用话题标签"),
    ("weibo", "微博：140 字内，可带 1–2 个 #话题#"),
    (
        "douyin",
        "抖音/视频号：15–30 秒口播脚本，按镜头列出画面（用素材编号）+ 旁白 + 字幕 + 推荐配乐风格",
    ),
    ("instagram", "Instagram：英文 caption，2–4 句 + 10 个以内英文 hashtags"),
    ("x", "X/Twitter：英文，≤280 字符"),
    ("blog", "博客/公众号：800–1500 字图文，给出小标题与每段配图的素材编号"),
];

pub const PRESETS: &[Preset] = &[
    Preset {
        key: "social",
        label: "多平台分发文案",
        instructions: "根据下面的素材和用户的说明，为每个目标平台分别写一版发布文案。\
            要求：以用户说明里的事实和情绪为准，不要编造没有依据的人物、地点名或事件；地点只能根据坐标做有把握的推断，没把握时用模糊说法。\
            每个平台先给出建议使用的素材编号和顺序（封面放第一），再给文案。",
    },
    Preset {
        key: "memoir",
        label: "回忆录片段",
        instructions: "把这些素材写成个人回忆录里的一个章节：先用一行写出时间、地点和事件的脉络，\
            再按时间顺序写 600–1200 字第一人称叙述，在合适位置用（素材 N）标出配图。\
            尽量使用用户说明里的细节；推断的内容用“也许”“大概”等措辞，不要编造人物关系。\
            最后列出 3–5 个值得用户补充的问题，帮助把这段回忆写得更完整。",
    },
    Preset {
        key: "profile",
        label: "用户画像",
        instructions: "根据这些素材（时间、地点、设备、题材）和用户的说明，总结你对用户的了解：兴趣爱好、常去的地方、\
            拍摄习惯与器材偏好、生活节奏、重要的人和事件线索。每条单独一行，以“- ”开头，写成可以长期记住的事实，\
            标明把握程度（确定/可能）。不要猜测敏感信息（健康、宗教、政治、性取向、财务）。",
    },
    Preset {
        key: "free",
        label: "自由提问",
        instructions: "根据下面的素材和用户的说明完成用户的要求。",
    },
];

pub fn preset(key: &str) -> &'static Preset {
    PRESETS.iter().find(|p| p.key == key).unwrap_or(&PRESETS[3])
}

/// The full instruction text for a story: preset, platforms, then the context.
pub fn story_prompt(s: &Story, facts: &[Facts], extra: Option<&str>) -> String {
    let p = preset(&s.purpose);
    let mut out = format!(
        "你是用户的私人影像整理助手（来自本地媒体库“栖光 Alight”）。任务：{}。\n{}\n",
        p.label, p.instructions
    );
    if s.purpose == "social" {
        let chosen: Vec<&(&str, &str)> = if s.platforms.is_empty() {
            PLATFORMS.iter().take(3).collect()
        } else {
            PLATFORMS
                .iter()
                .filter(|(k, _)| s.platforms.iter().any(|x| x == k))
                .collect()
        };
        out.push_str("\n目标平台：\n");
        for (_, d) in chosen {
            out.push_str(&format!("- {d}\n"));
        }
    }
    if let Some(e) = extra.filter(|e| !e.trim().is_empty()) {
        out.push_str(&format!("\n补充要求：{}\n", e.trim()));
    }
    out.push_str("\n输出使用中文（平台要求英文的除外），使用 Markdown。\n\n");
    out.push_str(&story_markdown(s, facts));
    out
}

// ---------- AI-sized previews ----------

/// Fingerprint of a local file for the AI preview cache. Size, modification time and the
/// sampled quick hash (first and last 64 KiB) change with any real edit, and reading them stays
/// cheap: a full hash read every RAW of a story pack from the disk again on each request.
/// None for files that are not here (cloud-only placeholders are never opened).
fn image_version(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || crate::volume::is_cloud_placeholder(&meta) {
        return None;
    }
    let quick = crate::hashing::quick_hash(path, meta.len()).ok()?;
    Some(format!("{quick}:{}:{:?}", meta.len(), meta.modified().ok()?))
}

/// Remove the other renders of this asset at this size (older versions and the legacy
/// `<id>.jpg`). They live in the library's cache folder only. A caller still sending an old
/// one keeps its open handle; where the system refuses, the file stays for the next time.
fn prune_other_versions(out: &Path, asset_id: i64) {
    let (Some(dir), Some(keep)) = (out.parent(), out.file_name()) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let prefix = format!("{asset_id}.");
    for entry in entries.flatten() {
        let name = entry.file_name();
        let text = name.to_string_lossy();
        if name != keep && text.starts_with(&prefix) && text.ends_with(".jpg") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

impl Library {
    /// JPEG preview with long edge `edge` (clamped 256..=2048), cached under cache/ai<edge>/.
    /// Returns None for assets without a picture (audio, offline drive, cloud-only placeholder).
    pub fn ai_image(&self, asset_id: i64, edge: u32) -> Result<Option<PathBuf>> {
        let edge = edge.clamp(256, 2048);
        let conn = self.conn()?;
        let row = conn
            .query_row(
                &format!(
                    "SELECT {SOURCE_COLS} FROM asset a JOIN file f ON f.id = a.primary_file_id
                     WHERE a.id = ?1 AND a.hidden = 0 AND f.asset_id = a.id AND f.state = 'present' AND f.cloud = 0"
                ),
                [asset_id],
                source_row,
            )
            .optional()?;
        let Some(row) = row else { return Ok(None) };
        let Some(media) = row.locate(|vid| self.locate_volume(&conn, vid)) else {
            return Ok(None);
        };
        if matches!(media.class, MediaClass::Audio | MediaClass::Other) {
            return Ok(None);
        }
        let mut src = media.as_source();
        let Some(primary) = image_version(src.path) else {
            return Ok(None);
        };
        // The path is immutable per version so a previous render cannot replace a newer
        // attachment while its caller is reading it. Legacy ID-only cache files are ignored.
        let mut version = blake3::Hasher::new();
        version.update(row.thumb_key.as_deref().unwrap_or_default().as_bytes());
        version.update(primary.as_bytes());
        for companion in [&mut src.proxy, &mut src.live_video] {
            if let Some(key) = companion.and_then(image_version) {
                version.update(key.as_bytes());
            } else {
                *companion = None;
            }
        }
        let out = thumbs::cache_path(&self.cache_dir, &format!("ai{edge}"), asset_id)
            .with_extension(format!("{}.jpg", version.finalize().to_hex()));
        if out.is_file() {
            return Ok(Some(out));
        }
        match thumbs::render(&src, edge, &out) {
            Ok(_) => {
                prune_other_versions(&out, asset_id);
                Ok(Some(out))
            }
            Err(e) => {
                tracing::debug!("ai preview failed for asset {asset_id}: {e}");
                Ok(None)
            }
        }
    }
}

// ---------- library overview (timeline "脉络", places, devices) ----------

#[derive(Debug, Clone, Serialize)]
pub struct Event {
    pub start: String,
    pub end: String,
    pub count: i64,
    pub days: i64,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub folders: Vec<String>,
    pub sample_ids: Vec<i64>,
}

/// Summary of the library (or a filtered part of it) for memoir outlines and user profiles:
/// counts per year, devices per year, frequent places, and "events" (runs of busy days).
pub fn overview(conn: &Connection, f: &Filter, p: &Privacy, max_events: usize) -> Result<Value> {
    let (w, params) = f.sql();
    let pv = || rusqlite::params_from_iter(params.clone());
    let total: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM asset a WHERE {w}"), pv(), |r| r.get(0))?;

    let mut st = conn.prepare(&format!(
        "SELECT substr(a.taken_at_local, 1, 4) y, a.kind, COUNT(*) FROM asset a WHERE {w} GROUP BY y, a.kind"
    ))?;
    let mut years: BTreeMap<String, BTreeMap<String, i64>> = BTreeMap::new();
    for r in st.query_map(pv(), |r| {
        Ok((
            r.get::<_, Option<String>>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })? {
        let (y, k, n) = r?;
        *years
            .entry(y.unwrap_or_else(|| "未知".into()))
            .or_default()
            .entry(k)
            .or_default() += n;
    }

    let mut devices: Vec<Value> = Vec::new();
    if p.camera {
        let mut st = conn.prepare(&format!(
            "SELECT substr(a.taken_at_local, 1, 4) y, a.make, a.model, COUNT(*) n FROM asset a
             WHERE {w} AND a.model IS NOT NULL GROUP BY y, a.make, a.model ORDER BY y, n DESC"
        ))?;
        let mut per_year: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for r in st.query_map(pv(), |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })? {
            let (y, make, model, n) = r?;
            let v = per_year.entry(y.unwrap_or_else(|| "未知".into())).or_default();
            if v.len() < 4 {
                v.push(
                    json!({ "camera": crate::query::camera_label(make.as_deref().unwrap_or(""), &model), "count": n }),
                );
            }
        }
        devices = per_year
            .into_iter()
            .map(|(y, v)| json!({ "year": y, "top": v }))
            .collect();
    }

    let mut places: Vec<Value> = Vec::new();
    if p.gps != "off" {
        // ~11 km cells.
        let mut st = conn.prepare(&format!(
            "SELECT ROUND(a.latitude, 1) la, ROUND(a.longitude, 1) lo, COUNT(*) n,
                    MIN(a.taken_at_local), MAX(a.taken_at_local),
                    COUNT(DISTINCT substr(a.taken_at_local, 1, 10))
             FROM asset a WHERE {w} AND a.latitude IS NOT NULL
             GROUP BY la, lo ORDER BY n DESC LIMIT 30"
        ))?;
        for r in st.query_map(pv(), |r| {
            Ok(json!({
                "lat": r.get::<_, f64>(0)?, "lon": r.get::<_, f64>(1)?, "count": r.get::<_, i64>(2)?,
                "first": r.get::<_, Option<String>>(3)?.map(|s| s.chars().take(10).collect::<String>()),
                "last": r.get::<_, Option<String>>(4)?.map(|s| s.chars().take(10).collect::<String>()),
                "days": r.get::<_, i64>(5)?,
            }))
        })? {
            places.push(r?);
        }
    }

    // Events: consecutive days with photos (gaps of at most one empty day), ranked by size.
    let mut st = conn.prepare(&format!(
        "SELECT substr(a.taken_at_local, 1, 10) d, COUNT(*), AVG(a.latitude), AVG(a.longitude), MIN(a.id)
         FROM asset a WHERE {w} AND a.taken_at_local IS NOT NULL AND a.date_source NOT IN ('mtime')
         GROUP BY d ORDER BY d"
    ))?;
    type Day = (String, i64, Option<f64>, Option<f64>, i64);
    let days: Vec<Day> = st
        .query_map(pv(), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
        .collect::<Result<_, _>>()?;
    let parse = |d: &str| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok();
    let mut runs: Vec<Vec<&Day>> = Vec::new();
    for d in &days {
        let join = runs
            .last()
            .and_then(|r| r.last())
            .and_then(|prev| Some((parse(&d.0)? - parse(&prev.0)?).num_days() <= 2))
            .unwrap_or(false);
        if join {
            runs.last_mut().unwrap().push(d);
        } else {
            runs.push(vec![d]);
        }
    }
    runs.sort_by_key(|r| -r.iter().map(|d| d.1).sum::<i64>());
    runs.truncate(max_events);
    let mut events = Vec::new();
    let mut folder_st = conn.prepare(&format!(
        "SELECT a.dir_rel, COUNT(*) n FROM asset a WHERE {w} AND a.date_source NOT IN ('mtime') AND a.taken_at_local >= ? AND a.taken_at_local < ?
         GROUP BY a.dir_rel ORDER BY n DESC LIMIT 3"
    ))?;
    let mut sample_st = conn.prepare(&format!(
        "SELECT a.id FROM asset a WHERE {w} AND a.date_source NOT IN ('mtime') AND a.taken_at_local >= ? AND a.taken_at_local < ?
         ORDER BY a.favorite DESC, a.rating DESC, random() LIMIT 4"
    ))?;
    for r in runs {
        let start = r.first().unwrap().0.clone();
        let end = r.last().unwrap().0.clone();
        let count: i64 = r.iter().map(|d| d.1).sum();
        let geo: Vec<(f64, f64, i64)> = r.iter().filter_map(|d| Some((d.2?, d.3?, d.1))).collect();
        let (lat, lon) = if p.gps == "off" || geo.is_empty() {
            (None, None)
        } else {
            let n: i64 = geo.iter().map(|g| g.2).sum();
            let la = geo.iter().map(|g| g.0 * g.2 as f64).sum::<f64>() / n as f64;
            let lo = geo.iter().map(|g| g.1 * g.2 as f64).sum::<f64>() / n as f64;
            (Some(round_to(la, 0.01)), Some(round_to(lo, 0.01)))
        };
        let mut bounds = params.clone();
        bounds.push(rusqlite::types::Value::Text(start.clone()));
        bounds.push(rusqlite::types::Value::Text(format!("{end}\u{ffff}")));
        let folders: Vec<String> = if p.paths == "off" {
            Vec::new()
        } else {
            folder_st
                .query_map(rusqlite::params_from_iter(bounds.clone()), |r| {
                    r.get::<_, Option<String>>(0)
                })?
                .filter_map(|x| x.ok().flatten())
                .map(|d| {
                    if p.paths == "full" {
                        d
                    } else {
                        d.rsplit('/').next().unwrap_or("").to_string()
                    }
                })
                .filter(|d| !d.is_empty())
                .collect()
        };
        let sample_ids: Vec<i64> = sample_st
            .query_map(rusqlite::params_from_iter(bounds), |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        events.push(Event {
            days: r.len() as i64,
            start,
            end,
            count,
            lat,
            lon,
            folders,
            sample_ids,
        });
    }
    events.sort_by(|a, b| a.start.cmp(&b.start));

    Ok(json!({
        "total": total,
        "years": years,
        "devices_by_year": devices,
        "frequent_places": places,
        "events": events,
        "notes": "places are ~11 km grid cells (lat/lon rounded to 0.1°); events are runs of days with photos, largest first then sorted by date.",
    }))
}

pub fn overview_markdown(v: &Value) -> String {
    let mut s = format!("# 影像库概览\n\n共 {} 个素材。\n\n## 每年数量\n\n", v["total"]);
    if let Some(y) = v["years"].as_object() {
        for (year, kinds) in y {
            let parts: Vec<String> = kinds
                .as_object()
                .map(|k| k.iter().map(|(k, n)| format!("{}{}", kind_label(k), n)).collect())
                .unwrap_or_default();
            s.push_str(&format!("- {year}：{}\n", parts.join("，")));
        }
    }
    if let Some(d) = v["devices_by_year"].as_array().filter(|d| !d.is_empty()) {
        s.push_str("\n## 每年主要设备\n\n");
        for y in d {
            let tops: Vec<String> = y["top"]
                .as_array()
                .map(|t| {
                    t.iter()
                        .map(|c| format!("{}（{}）", c["camera"].as_str().unwrap_or(""), c["count"]))
                        .collect()
                })
                .unwrap_or_default();
            s.push_str(&format!(
                "- {}：{}\n",
                y["year"].as_str().unwrap_or(""),
                tops.join("、")
            ));
        }
    }
    if let Some(pl) = v["frequent_places"].as_array().filter(|d| !d.is_empty()) {
        s.push_str("\n## 常拍地点（约 11 km 网格）\n\n");
        for p in pl {
            s.push_str(&format!(
                "- {:.1}, {:.1}：{} 个，{} 天，{} 至 {}\n",
                p["lat"].as_f64().unwrap_or_default(),
                p["lon"].as_f64().unwrap_or_default(),
                p["count"],
                p["days"],
                p["first"].as_str().unwrap_or("?"),
                p["last"].as_str().unwrap_or("?")
            ));
        }
    }
    if let Some(ev) = v["events"].as_array().filter(|d| !d.is_empty()) {
        s.push_str("\n## 主要事件（连续拍摄的日子）\n\n");
        for e in ev {
            s.push_str(&format!("- {}", e["start"].as_str().unwrap_or("")));
            if e["end"] != e["start"] {
                s.push_str(&format!(" 至 {}", e["end"].as_str().unwrap_or("")));
            }
            s.push_str(&format!("：{} 个素材", e["count"]));
            if let (Some(la), Some(lo)) = (e["lat"].as_f64(), e["lon"].as_f64()) {
                s.push_str(&format!("，约在 {la:.2}, {lo:.2}"));
            }
            if let Some(f) = e["folders"].as_array().filter(|f| !f.is_empty()) {
                let names: Vec<&str> = f.iter().filter_map(|x| x.as_str()).collect();
                s.push_str(&format!("，文件夹：{}", names.join("、")));
            }
            if let Some(ids) = e["sample_ids"].as_array() {
                let ids: Vec<String> = ids.iter().map(|x| x.to_string()).collect();
                s.push_str(&format!("，示例素材 ID：{}", ids.join(", ")));
            }
            s.push('\n');
        }
    }
    s
}

// ---------- Obsidian export ----------

const BEGIN: &str = "<!-- alight:begin 以下内容由栖光生成，重新导出时会被替换；在这对标记之外写的内容会保留 -->";
const END: &str = "<!-- alight:end -->";

fn safe_file_name(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| {
            if matches!(
                c,
                '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '#' | '^' | '[' | ']'
            ) || c.is_control()
            {
                ' '
            } else {
                c
            }
        })
        .collect();
    let t = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    t.chars().take(80).collect::<String>().trim_end_matches('.').to_string()
}

fn yaml_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// Refuse vaults inside a media root: Alight never writes into the media library itself.
fn check_vault(lib: &Library, vault: &Path) -> Result<PathBuf> {
    if vault.as_os_str().is_empty() {
        bail!("还没有设置 Obsidian 库文件夹");
    }
    if !vault.is_dir() {
        bail!("Obsidian 库文件夹不存在：{}", vault.display());
    }
    let v = std::fs::canonicalize(vault)?;
    for r in lib.roots()? {
        if let Ok(root) = std::fs::canonicalize(&r.path) {
            if v.starts_with(&root) {
                bail!(
                    "Obsidian 库位于素材文件夹 {} 里面；栖光不会往素材文件夹写文件，请换一个位置",
                    r.path
                );
            }
        }
    }
    Ok(crate::library::strip_verbatim(&v))
}

/// Replace the generated block of an existing note, keeping what the user wrote around it.
fn merge_generated(existing: Option<String>, generated: &str) -> String {
    let block = format!("{BEGIN}\n{generated}\n{END}");
    match existing {
        Some(old) => match (old.find("<!-- alight:begin"), old.find(END)) {
            (Some(a), Some(b)) if b > a => format!("{}{}{}", &old[..a], block, &old[b + END.len()..]),
            _ => format!("{old}\n\n{block}\n"),
        },
        None => block + "\n",
    }
}

/// Front matter is regenerated each time (Obsidian properties), the body block is merged.
fn write_note(path: &Path, front: &str, generated: &str) -> Result<()> {
    let existing = std::fs::read_to_string(path).ok().map(|s| {
        // Drop the old front matter; it is rewritten.
        if let Some(rest) = s.strip_prefix("---\n") {
            rest.find("\n---\n")
                .map(|i| rest[i + 5..].to_string())
                .unwrap_or(s.clone())
        } else {
            s
        }
    });
    let body = merge_generated(existing, generated);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("md.alight-tmp");
    std::fs::write(&tmp, format!("---\n{front}---\n{}", body.trim_start_matches('\n')))?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub struct ExportResult {
    pub note: PathBuf,
    pub images: usize,
}

/// Write (or update) the story's note, its preview images and the timeline index in the vault.
pub fn export_obsidian(lib: &Library, conn: &Connection, story_id: i64, s_: &Settings) -> Result<ExportResult> {
    let vault = check_vault(lib, Path::new(s_.obsidian_vault.trim()))?;
    let folder = if s_.obsidian_folder.trim().is_empty() {
        "栖光"
    } else {
        s_.obsidian_folder.trim()
    };
    let base = vault.join(folder);
    let att = base.join("attachments");
    std::fs::create_dir_all(&att)?;
    let s = story(conn, story_id)?;
    let facts = story_facts(conn, &s, &s_.privacy)?;
    let day = facts
        .iter()
        .find_map(|f| f.taken.as_ref())
        .map(|t| t[..10].to_string())
        .unwrap_or_else(|| s.created_at[..10].to_string());

    let mut images = 0;
    let mut body = String::new();
    if !s.note.is_empty() {
        body.push_str(&format!("> {}\n\n", s.note.replace('\n', "\n> ")));
    }
    let url = if s_.public_url.is_empty() {
        "http://127.0.0.1:7878"
    } else {
        s_.public_url.trim_end_matches('/')
    };
    body.push_str(&format!("[在栖光中打开]({url}/ai/{})\n\n", s.id));
    let outputs: Vec<&Output> = s.outputs.iter().rev().collect();
    if !outputs.is_empty() {
        body.push_str("## AI 生成\n\n");
        for o in outputs {
            let title = if o.title.is_empty() {
                o.kind.clone()
            } else {
                o.title.clone()
            };
            body.push_str(&format!("### {title}\n\n{}\n\n", o.content));
        }
    }
    body.push_str("## 素材\n\n");
    for (i, f) in facts.iter().enumerate() {
        let name = format!("alight-{}.jpg", f.id);
        let dst = att.join(&name);
        if !dst.is_file() {
            if let Some(src) = lib.ai_image(f.id, s_.privacy.image_edge.max(1024))? {
                std::fs::copy(&src, &dst)?;
            }
        }
        body.push_str(&facts_markdown(f, i + 1));
        if dst.is_file() {
            images += 1;
            body.push_str(&format!("\n![[{name}|480]]\n"));
        }
        body.push('\n');
    }

    let mut front = format!("alight_story: {}\ntitle: {}\ndate: {day}\n", s.id, yaml_str(&s.title));
    let dates: Vec<&String> = facts.iter().filter_map(|f| f.taken.as_ref()).collect();
    if let Some(end) = dates.iter().max() {
        front.push_str(&format!("date_end: {}\n", &end[..10]));
    }
    front.push_str(&format!("count: {}\npurpose: {}\n", facts.len(), s.purpose));
    let geo: Vec<(f64, f64)> = facts.iter().filter_map(|f| Some((f.lat?, f.lon?))).collect();
    if !geo.is_empty() {
        let la = geo.iter().map(|g| g.0).sum::<f64>() / geo.len() as f64;
        let lo = geo.iter().map(|g| g.1).sum::<f64>() / geo.len() as f64;
        // "location" is what the Obsidian Map View plugin reads.
        front.push_str(&format!("location: [{:.4}, {:.4}]\n", la, lo));
    }
    let mut cams: Vec<&String> = facts.iter().filter_map(|f| f.camera.as_ref()).collect();
    cams.sort();
    cams.dedup();
    if !cams.is_empty() {
        front.push_str("cameras:\n");
        for c in cams {
            front.push_str(&format!("  - {}\n", yaml_str(c)));
        }
    }
    front.push_str(&format!("tags:\n  - 栖光\n  - 栖光/{}\n", s.purpose));

    // Keep the note where it was last written, even if the title changed since.
    let rel = s
        .obsidian_path
        .clone()
        .filter(|p| vault.join(p).is_file())
        .unwrap_or_else(|| {
            let t = safe_file_name(&s.title);
            if t.starts_with(&day) {
                format!("{folder}/{t}.md")
            } else {
                format!("{folder}/{day} {t}.md")
            }
        });
    let note = vault.join(&rel);
    write_note(&note, &front, &body)?;
    conn.execute(
        "UPDATE ai_story SET obsidian_path = ?2 WHERE id = ?1",
        params![s.id, rel],
    )?;
    write_index(conn, &vault, folder)?;
    Ok(ExportResult { note, images })
}

/// "栖光 时间线.md": every exported story by year, plus the profile memories.
fn write_index(conn: &Connection, vault: &Path, folder: &str) -> Result<()> {
    let mut st = conn.prepare(
        "SELECT s.obsidian_path, s.title,
                (SELECT MIN(a.taken_at_local) FROM ai_story_asset x JOIN asset a ON a.id = x.asset_id WHERE x.story_id = s.id)
         FROM ai_story s WHERE s.obsidian_path IS NOT NULL",
    )?;
    let mut rows: Vec<(String, String, String)> = st
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            ))
        })?
        .collect::<Result<_, _>>()?;
    rows.sort_by(|a, b| a.2.cmp(&b.2));
    let mut body = String::from("# 栖光时间线\n\n按拍摄时间排列的素材包。\n");
    let mut year = String::new();
    for (path, title, taken) in rows {
        let y = taken.get(..4).unwrap_or("未知").to_string();
        if y != year {
            body.push_str(&format!("\n## {y}\n\n"));
            year = y;
        }
        let link = path.trim_end_matches(".md");
        body.push_str(&format!("- {} [[{link}|{title}]]\n", taken.get(..10).unwrap_or("")));
    }
    let mem = memories(conn)?;
    if !mem.is_empty() {
        body.push_str("\n## 关于我（AI 记住的画像）\n\n");
        let mut topic = String::new();
        for m in mem {
            if m.topic != topic {
                body.push_str(&format!("\n### {}\n\n", m.topic));
                topic = m.topic.clone();
            }
            body.push_str(&format!("- {}\n", m.content.replace('\n', " ")));
        }
    }
    write_note(&vault.join(folder).join("栖光 时间线.md"), "tags:\n  - 栖光\n", &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_keeps_user_text() {
        let first = merge_generated(None, "A");
        let edited = format!("my intro\n\n{first}\nmy outro\n");
        let again = merge_generated(Some(edited), "B");
        assert!(again.starts_with("my intro"));
        assert!(again.contains("\nB\n"));
        assert!(!again.contains("\nA\n"));
        assert!(again.trim_end().ends_with("my outro"));
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(safe_file_name("a/b:c?  d"), "a b c d");
    }
}
