//! Alight local server: JSON API + the web UI.
//!
//! Listens on 127.0.0.1 by default. Only the /api/ops endpoints change media
//! folders, and only through planned, journaled operations: moves and quarantine can be
//! undone; emptying the quarantine (purge) deletes for good and needs an explicit confirmation.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use alight_core::Library;
use anyhow::Context;
use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use clap::Parser;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tower::ServiceExt;
use tower_http::services::{ServeDir, ServeFile};

#[derive(Parser)]
#[command(name = "alight-server", about = "Alight local media library server")]
struct Args {
    /// Library folder for the database and caches (put it on an SSD). Default: ALIGHT_LIBRARY,
    /// then alight.json next to the program, then library-data next to the program.
    #[arg(long)]
    library: Option<PathBuf>,
    /// Address to listen on. Keep 127.0.0.1 unless you want LAN access.
    #[arg(long, default_value = "127.0.0.1:7878")]
    listen: SocketAddr,
    /// Built web UI folder (web/build).
    #[arg(long)]
    web: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(clap::Subcommand)]
enum Cmd {
    /// MCP over stdio for AI clients that start a local command (e.g. Claude Desktop).
    /// Relays to the running Alight server; copy the exact command from Alight's AI settings.
    Mcp {
        #[arg(long, default_value = "http://127.0.0.1:7878")]
        url: String,
        #[arg(long, env = "ALIGHT_TOKEN", default_value = "")]
        token: String,
    },
}

mod ai;
mod duplicates;
mod map;
mod map_points;
mod mcp;
mod media;
mod models;
mod organize;
mod proxy;
mod smart;

type AppState = Arc<Library>;

struct ApiError(anyhow::Error);
impl<E: Into<anyhow::Error>> From<E> for ApiError {
    fn from(e: E) -> Self {
        ApiError(e.into())
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": format!("{:#}", self.0) })),
        )
            .into_response()
    }
}
type ApiResult<T> = Result<T, ApiError>;

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> ApiResult<T> {
    Ok(tokio::task::spawn_blocking(f).await??)
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    if let Some(Cmd::Mcp { url, token }) = &args.cmd {
        // stdout carries the protocol; logs go to stderr.
        tracing_subscriber::fmt()
            .with_writer(std::io::stderr)
            .with_env_filter("warn")
            .init();
        return mcp::stdio_bridge(url, token);
    }
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    tokio::runtime::Runtime::new()?.block_on(serve(args))
}

async fn serve(args: Args) -> anyhow::Result<()> {
    let (lib_dir, chosen_by) = alight_core::storage::resolve_library_dir(args.library.clone());
    let lib = Arc::new(Library::open(&lib_dir)?);
    tracing::info!("library: {} ({chosen_by})", lib.dir.display());
    ai::init(&lib, args.listen)?;
    match lib.recover_ops() {
        Ok(ids) if !ids.is_empty() => tracing::warn!("resumed interrupted operations: {ids:?}"),
        Ok(_) => {}
        Err(e) => tracing::error!("could not resume interrupted operations: {e:#}"),
    }
    if let Ok(s) = lib.conn().and_then(|c| alight_core::playback::MediaSettings::load(&c)) {
        s.apply_tool_paths();
    }
    tracing::info!(
        "exiftool: {:?}, ffmpeg: {:?}",
        alight_core::tools::exiftool(),
        alight_core::tools::ffmpeg_info().map(|i| format!("{} ({})", i.path, i.version))
    );
    if alight_core::tools::exiftool().is_none() {
        tracing::warn!("没有找到 ExifTool：读不到拍摄时间和地点。安装：winget install OliverBetz.ExifTool");
    }
    match alight_core::tools::ffmpeg_info() {
        None => tracing::warn!("没有找到 FFmpeg：HEIC 和视频没有缩略图。安装：winget install Gyan.FFmpeg"),
        Some(i) if !i.heif_tiles => {
            tracing::warn!(
                "FFmpeg {} 太旧，读不了 iPhone 的 HEIC。升级：winget upgrade Gyan.FFmpeg",
                i.version
            )
        }
        _ => {}
    }
    // Thumbnails that have to be made again: FFmpeg is not the one they were made with, their
    // files were deleted, the cache was cleared, or an earlier pass did not finish.
    {
        let lib = lib.clone();
        std::thread::spawn(move || {
            match lib.assign_places() {
                Ok(0) => {}
                Ok(n) => tracing::info!("place names found for {n} photos"),
                Err(e) => tracing::warn!("place names failed: {e:#}"),
            }
            match thumb_housekeeping(&lib) {
                Ok(0) => {}
                Ok(n) => tracing::info!("{n} thumbnails are waiting to be made again"),
                Err(e) => tracing::warn!("thumbnail check failed: {e:#}"),
            }
            match lib.resume_waiting_thumbs() {
                Ok(true) => tracing::info!("thumbnails are waiting from an earlier run: continuing"),
                Ok(false) => {}
                Err(e) => tracing::warn!("thumbnail check failed: {e:#}"),
            }
            if lib.thumb_retry_wanted() {
                spawn_thumbnails(lib.clone());
            }
            smart::spawn(lib);
        });
    }

    let web_dir = args.web.clone().or_else(default_web_dir);
    let api = Router::new()
        .route("/api/status", get(status))
        .route("/api/roots", get(list_roots).post(add_root))
        .route("/api/roots/{id}", axum::routing::delete(remove_root))
        .route("/api/scan", post(start_scan))
        .route("/api/scan/cancel", post(cancel_scan))
        .route("/api/timeline/months", get(months))
        .route("/api/timeline/month/{ym}", get(month_assets))
        .route("/api/assets/{id}", get(asset_detail))
        .route("/api/assets/{id}/thumb", get(asset_thumb))
        .route("/api/assets/{id}/view", get(asset_view))
        .route("/api/files/{id}/content", get(file_content))
        .route("/api/duplicates", get(duplicates))
        .route("/api/map/points", get(map_points::map_points))
        .route("/api/facets", get(facets))
        .route("/api/places", get(places))
        .route("/api/memories", get(memories))
        .route("/api/recent", get(recent))
        .route("/api/folders", get(folders))
        .route("/api/assets", get(list_assets))
        .route("/api/assets/brief", post(assets_brief))
        .merge(organize::router())
        .merge(media::router())
        .merge(map::router())
        .merge(smart::router())
        .merge(ai::router())
        .merge(mcp::router())
        .route("/api/ops", get(list_ops))
        .route("/api/ops/quarantine-duplicates", post(plan_quarantine))
        .route("/api/ops/delete", post(plan_delete))
        .route("/api/ops/move", post(plan_move))
        .route("/api/ops/purge", post(plan_purge))
        .route("/api/quarantine", get(quarantine))
        .route("/api/ops/{id}", get(op_view))
        .route("/api/ops/{id}/progress", get(op_progress))
        .route("/api/ops/{id}/execute", post(op_execute))
        .route("/api/ops/{id}/undo", post(op_undo))
        .route("/api/ops/{id}/discard", post(op_discard))
        .with_state(lib.clone());

    let app = match web_dir {
        Some(dir) => {
            tracing::info!("web ui: {}", dir.display());
            let index = dir.join("index.html");
            api.fallback_service(ServeDir::new(&dir).fallback(ServeFile::new(index)))
        }
        None => {
            tracing::warn!("web ui not found; build it with `pnpm -C web build` or pass --web");
            api
        }
    };

    let listener = tokio::net::TcpListener::bind(args.listen)
        .await
        .context("binding listen address")?;
    tracing::info!("open http://{}", args.listen);
    axum::serve(listener, app).await?;
    Ok(())
}

fn default_web_dir() -> Option<PathBuf> {
    let mut cands = vec![PathBuf::from("web/build")];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            cands.insert(0, d.join("web"));
        }
    }
    cands.into_iter().find(|d| d.join("index.html").is_file())
}

// ---------- status, roots, scanning ----------

async fn status(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    let l = lib.clone();
    let counts = blocking(move || {
        let c = l.conn()?;
        let q = |sql: &str| -> anyhow::Result<i64> { Ok(c.query_row(sql, [], |r| r.get(0))?) };
        Ok(json!({
            "assets": q(&format!("SELECT COUNT(*) FROM asset a WHERE {VISIBLE}"))?,
            "files": q("SELECT COUNT(*) FROM file WHERE state = 'present'")?,
            "missing_files": q("SELECT COUNT(*) FROM file WHERE state = 'missing'")?,
            "duplicate_groups": q("SELECT COUNT(*) FROM dup_group")?,
            "with_gps": q("SELECT COUNT(*) FROM asset WHERE latitude IS NOT NULL")?,
            "thumbs_failed": q("SELECT COUNT(*) FROM asset WHERE thumb_status = 'failed'")?,
            "quarantined_files": q("SELECT COUNT(*) FROM file WHERE state = 'quarantined'")?,
            "quarantined_bytes": q("SELECT COALESCE(SUM(size), 0) FROM file WHERE state = 'quarantined'")?,
        }))
    })
    .await?;
    let l = lib.clone();
    let thumb_epoch = blocking(move || Ok(l.thumb_epoch())).await?;
    Ok(Json(json!({
        "progress": lib.progress.snapshot(),
        "counts": counts,
        // Changes when thumbnails or previews were thrown away in bulk: put it in image
        // addresses (any query parameter) to get past copies the browser has cached.
        "thumb_epoch": thumb_epoch,
        "tools": {
            "exiftool": alight_core::tools::exiftool().map(|p| p.display().to_string()),
            "ffmpeg": alight_core::tools::ffmpeg().map(|p| p.display().to_string()),
        }
    })))
}

async fn list_roots(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    let roots = blocking(move || lib.roots()).await?;
    Ok(Json(json!(roots)))
}

#[derive(Deserialize)]
struct AddRoot {
    path: String,
}

async fn add_root(State(lib): State<AppState>, Json(body): Json<AddRoot>) -> ApiResult<Json<Value>> {
    let l = lib.clone();
    let id = blocking(move || l.add_root(std::path::Path::new(body.path.trim()))).await?;
    // Index the new folder right away; the other folders are not walked again.
    let scanning = spawn_pipeline(lib, Some(vec![id]));
    Ok(Json(json!({ "id": id, "scanning": scanning })))
}

async fn remove_root(State(lib): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    blocking(move || lib.remove_root(id)).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct ScanParams {
    /// Only walk this library folder.
    root: Option<String>,
}

async fn start_scan(State(lib): State<AppState>, Query(q): Query<ScanParams>) -> ApiResult<Json<Value>> {
    let only = q.root.as_deref().and_then(|r| r.parse::<i64>().ok()).map(|r| vec![r]);
    if !spawn_pipeline(lib, only) {
        return Ok(Json(json!({ "started": false, "reason": "already running" })));
    }
    Ok(Json(json!({ "started": true })))
}

/// Start indexing in the background unless something is already running. Returns whether it started.
fn spawn_pipeline(lib: AppState, only_roots: Option<Vec<i64>>) -> bool {
    if !lib.progress.try_start() {
        return false;
    }
    std::thread::spawn(move || {
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            lib.run_pipeline_for(only_roots.as_deref())
        }));
        match run {
            Ok(Ok(())) => {}
            Ok(Err(e)) => lib.progress.error(format!("{e:#}")),
            Err(_) => lib.progress.error("索引过程中出现内部错误，请查看日志".into()),
        }
        lib.progress.finish();
        task_done(&lib);
    });
    true
}

/// Call when a background task other than a thumbnail pass has ended. A thumbnail pass that was
/// asked for while the task held the progress slot (cache cleared, rebuild) could not start
/// then: start it now. Not after the user pressed stop; then it waits for the next start.
pub(crate) fn task_done(lib: &AppState) {
    if !lib.progress.cancelled() && lib.thumb_retry_wanted() {
        spawn_thumbnails(lib.clone());
    }
    smart::kick();
}

/// Notice thumbnails that are out of date (different FFmpeg) or lost (files deleted) and mark
/// them to be made again. Returns how many were marked.
pub(crate) fn thumb_housekeeping(lib: &Library) -> anyhow::Result<usize> {
    Ok(lib.decoder_check()? + lib.mark_missing_thumbs()?)
}

/// Run only the thumbnail stage in the background. Returns whether it started.
pub(crate) fn spawn_thumbnails(lib: AppState) -> bool {
    if !lib.progress.try_start() {
        return false;
    }
    std::thread::spawn(move || {
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| lib.run_thumbnails()));
        match run {
            Ok(Ok(())) => {}
            Ok(Err(e)) => lib.progress.error(format!("{e:#}")),
            Err(_) => lib.progress.error("生成缩略图时出现内部错误，请查看日志".into()),
        }
        lib.progress.finish();
        smart::kick();
    });
    true
}

async fn cancel_scan(State(lib): State<AppState>) -> Json<Value> {
    lib.progress.request_cancel();
    Json(json!({ "ok": true }))
}

// ---------- timeline ----------

use alight_core::picture::PictureEdit;
use alight_core::query::{self, Filter, VISIBLE};

const TIMELINE_COLS: &str = "a.id, a.kind, a.taken_at_local, a.date_source, a.width, a.height, a.orientation,
    a.duration_ms, a.thumb_status, a.favorite, v.online, a.picture_edit";
const TIMELINE_FROM: &str =
    "asset a LEFT JOIN file pf ON pf.id = a.primary_file_id LEFT JOIN volume v ON v.id = pf.volume_id";

fn timeline_row(r: &rusqlite::Row) -> rusqlite::Result<TimelineAsset> {
    let (mut w, mut h): (Option<i64>, Option<i64>) = (r.get(4)?, r.get(5)?);
    let o: Option<i64> = r.get(6)?;
    if matches!(o, Some(5..=8)) {
        std::mem::swap(&mut w, &mut h);
    }
    if let (Some(e), Some(x), Some(y)) = (PictureEdit::parse(r.get::<_, Option<String>>(11)?.as_deref()), w, h) {
        let (x, y) = e.size(x, y);
        (w, h) = (Some(x), Some(y));
    }
    Ok(TimelineAsset {
        id: r.get(0)?,
        kind: r.get(1)?,
        taken: r.get(2)?,
        date_source: r.get(3)?,
        w,
        h,
        duration_ms: r.get(7)?,
        // "pending" thumbnails are rendered on request, so the UI asks for them too.
        thumb: matches!(r.get::<_, String>(8)?.as_str(), "ok" | "pending"),
        favorite: r.get::<_, i64>(9)? != 0,
        online: r.get::<_, Option<i64>>(10)?.unwrap_or(0) != 0,
    })
}

async fn months(State(lib): State<AppState>, Query(f): Query<Filter>) -> ApiResult<Json<Value>> {
    let rows = blocking(move || {
        let c = lib.conn()?;
        let (w, p) = f.sql();
        let mut st = c.prepare(&format!(
            "SELECT substr(a.taken_at_local, 1, 7) AS m, COUNT(*) FROM asset a WHERE {w}
             GROUP BY m ORDER BY m DESC"
        ))?;
        let rows = st.query_map(rusqlite::params_from_iter(p), |r| {
            Ok(json!({ "month": r.get::<_, Option<String>>(0)?.unwrap_or_else(|| "unknown".into()), "count": r.get::<_, i64>(1)? }))
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    })
    .await?;
    Ok(Json(json!(rows)))
}

#[derive(Serialize)]
struct TimelineAsset {
    id: i64,
    kind: String,
    taken: Option<String>,
    date_source: Option<String>,
    w: Option<i64>,
    h: Option<i64>,
    duration_ms: Option<i64>,
    thumb: bool,
    favorite: bool,
    online: bool,
}

async fn month_assets(
    State(lib): State<AppState>,
    Path(ym): Path<String>,
    Query(f): Query<Filter>,
) -> ApiResult<Json<Value>> {
    let rows = blocking(move || {
        let c = lib.conn()?;
        let (w, mut p) = f.sql();
        let month_cond = if ym == "unknown" {
            "a.taken_at_local IS NULL"
        } else {
            p.push(rusqlite::types::Value::Text(ym));
            "substr(a.taken_at_local, 1, 7) = ?"
        };
        let mut st = c.prepare(&format!(
            "SELECT {TIMELINE_COLS} FROM {TIMELINE_FROM}
             WHERE {w} AND {month_cond}
             ORDER BY a.taken_at_local DESC, a.id DESC"
        ))?;
        let rows = st.query_map(rusqlite::params_from_iter(p), timeline_row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    })
    .await?;
    Ok(Json(json!(rows)))
}

#[derive(Deserialize)]
struct ListParams {
    #[serde(flatten)]
    filter: Filter,
    order: Option<String>,
    offset: Option<String>,
    limit: Option<String>,
}

fn num(s: &Option<String>) -> Option<i64> {
    s.as_deref().and_then(|v| v.parse().ok())
}

/// Flat, paged list of assets (folder view): `order` = name | added | random | taken (newest first).
async fn list_assets(State(lib): State<AppState>, Query(q): Query<ListParams>) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let c = lib.conn()?;
        let (w, p) = q.filter.sql();
        let total: i64 = c.query_row(
            &format!("SELECT COUNT(*) FROM asset a WHERE {w}"),
            rusqlite::params_from_iter(p.clone()),
            |r| r.get(0),
        )?;
        let order = match q.order.as_deref() {
            Some("name") => "a.dir_rel, pf.name COLLATE NOCASE, a.id",
            Some("added") => "a.created_at DESC, a.id DESC",
            Some("random") => "random()",
            _ => "a.taken_at_local DESC, a.id DESC",
        };
        let mut st = c.prepare(&format!(
            "SELECT {TIMELINE_COLS}, pf.name FROM {TIMELINE_FROM} WHERE {w} ORDER BY {order} LIMIT {} OFFSET {}",
            num(&q.limit).unwrap_or(500).clamp(1, 5000),
            num(&q.offset).unwrap_or(0).max(0)
        ))?;
        let rows = st
            .query_map(rusqlite::params_from_iter(p), |r| {
                let mut v = serde_json::to_value(timeline_row(r)?).unwrap_or_default();
                v["name"] = json!(r.get::<_, Option<String>>(12)?);
                Ok(v)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(json!({ "total": total, "items": rows }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct Ids {
    ids: Vec<i64>,
}

/// Timeline rows for a set of assets (map side panel), newest first.
async fn assets_brief(
    State(lib): State<AppState>,
    Query(filter): Query<Filter>,
    Json(body): Json<Ids>,
) -> ApiResult<Json<Value>> {
    let rows = blocking(move || {
        let c = lib.conn()?;
        let (conditions, params) = filter.sql();
        let mut out = Vec::new();
        for chunk in body.ids.chunks(900) {
            let mut st = c.prepare(&format!(
                "SELECT {TIMELINE_COLS} FROM {TIMELINE_FROM} WHERE {conditions} AND a.id IN ({})",
                vec!["?"; chunk.len()].join(",")
            ))?;
            let ids = chunk.iter().copied().map(rusqlite::types::Value::Integer);
            let rows = st.query_map(
                rusqlite::params_from_iter(params.iter().cloned().chain(ids)),
                timeline_row,
            )?;
            for r in rows {
                out.push(r?);
            }
        }
        out.sort_by(|a, b| b.taken.cmp(&a.taken).then(b.id.cmp(&a.id)));
        Ok(out)
    })
    .await?;
    Ok(Json(json!(rows)))
}

/// Every city with photos: how many, the newest one as cover, and when it was last visited.
async fn places(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let c = lib.conn()?;
        // SQLite fills the bare a.id from the row that has the MAX().
        let mut st = c.prepare(&format!(
            "SELECT p.city_path, p.country, p.state, p.city, COUNT(*), MAX(a.taken_at_local), a.id
             FROM asset a JOIN place p ON p.id = a.place_id
             WHERE p.path != '' AND {} GROUP BY p.city_path ORDER BY COUNT(*) DESC",
            query::VISIBLE
        ))?;
        let rows = st.query_map([], |r| {
            Ok(json!({
                "path": r.get::<_, String>(0)?, "country": r.get::<_, String>(1)?, "state": r.get::<_, String>(2)?,
                "city": r.get::<_, String>(3)?, "count": r.get::<_, i64>(4)?, "last": r.get::<_, Option<String>>(5)?,
                "cover": r.get::<_, i64>(6)?
            }))
        })?;
        Ok(json!(rows.collect::<Result<Vec<_>, _>>()?))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct Today {
    /// The date where the user is, `YYYY-MM-DD`.
    date: chrono::NaiveDate,
}

async fn memories(State(lib): State<AppState>, Query(q): Query<Today>) -> ApiResult<Json<Value>> {
    Ok(Json(json!(blocking(move || lib.memories(q.date)).await?)))
}

/// The days on which something was added, newest first.
async fn recent(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let c = lib.conn()?;
        let mut st = c.prepare(&format!(
            "SELECT date(a.created_at, 'localtime'), COUNT(*) FROM asset a WHERE {VISIBLE} GROUP BY 1 ORDER BY 1 DESC LIMIT 400"
        ))?;
        let rows = st.query_map([], |r| {
            Ok(json!({ "day": r.get::<_, String>(0)?, "count": r.get::<_, i64>(1)? }))
        })?;
        Ok(json!(rows.collect::<Result<Vec<_>, _>>()?))
    })
    .await?;
    Ok(Json(v))
}

async fn facets(State(lib): State<AppState>, Query(f): Query<Filter>) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let c = lib.conn()?;
        Ok(json!(query::facets(&c, &f)?))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct FolderParams {
    #[serde(flatten)]
    filter: Filter,
    vol: Option<String>,
    dir: Option<String>,
}

/// Immediate subfolders of a folder with recursive asset counts and a cover asset.
/// Without `vol`, lists the library roots.
async fn folders(State(lib): State<AppState>, Query(q): Query<FolderParams>) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let c = lib.conn()?;
        let Some(vol) = num(&q.vol) else {
            let mut out = Vec::new();
            for r in lib.roots()? {
                let (vid, rel): (i64, String) =
                    c.query_row("SELECT volume_id, rel_path FROM library_root WHERE id = ?1", [r.id], |x| {
                        Ok((x.get(0)?, x.get(1)?))
                    })?;
                let mut f = q.filter.clone();
                f.dir = Some(format!("{vid}:{rel}"));
                let (w, p) = f.sql();
                let (count, cover): (i64, Option<i64>) = c.query_row(
                    &format!("SELECT COUNT(*), MAX(a.id) FROM asset a WHERE {w}"),
                    rusqlite::params_from_iter(p),
                    |x| Ok((x.get(0)?, x.get(1)?)),
                )?;
                out.push(json!({ "vol": vid, "dir": rel, "name": r.path, "count": count, "cover": cover, "online": r.online }));
            }
            return Ok(json!({ "children": out, "here": 0 }));
        };
        let dir = q.dir.unwrap_or_default().trim_matches('/').to_string();
        let mut f = q.filter.clone();
        f.dir = Some(format!("{vol}:{dir}"));
        f.sub = None;
        let (w, p) = f.sql();
        let mut st = c.prepare(&format!(
            "SELECT a.dir_rel, COUNT(*), MAX(a.id) FROM asset a WHERE {w} GROUP BY a.dir_rel"
        ))?;
        let rows = st.query_map(rusqlite::params_from_iter(p), |r| {
            Ok((r.get::<_, Option<String>>(0)?.unwrap_or_default(), r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
        })?;
        let mut here = 0;
        let mut kids: std::collections::BTreeMap<String, (i64, i64)> = Default::default();
        for row in rows {
            let (d, n, cover) = row?;
            let rest = if dir.is_empty() { d.as_str() } else { d.strip_prefix(&dir).unwrap_or("").trim_start_matches('/') };
            if rest.is_empty() {
                here += n;
                continue;
            }
            let child = rest.split('/').next().unwrap_or(rest).to_string();
            let e = kids.entry(child).or_insert((0, cover));
            e.0 += n;
            e.1 = e.1.max(cover);
        }
        let children: Vec<Value> = kids
            .into_iter()
            .map(|(name, (count, cover))| {
                let d = if dir.is_empty() { name.clone() } else { format!("{dir}/{name}") };
                json!({ "vol": vol, "dir": d, "name": name, "count": count, "cover": cover })
            })
            .collect();
        Ok(json!({ "children": children, "here": here }))
    })
    .await?;
    Ok(Json(v))
}

// ---------- assets and files ----------

async fn asset_detail(State(lib): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let c = lib.conn()?;
        let asset: Value = c.query_row(
            "SELECT id, kind, taken_at_utc, taken_at_local, tz_offset_min, date_source, date_confidence, width, height,
                    orientation, duration_ms, latitude, longitude, altitude, make, model, lens, rating, favorite,
                    primary_file_id, thumb_status, iso, f_number, exposure_s, focal_mm, focal_35mm, thumb_error
             FROM asset WHERE id = ?1",
            [id],
            |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?, "kind": r.get::<_, String>(1)?,
                    "taken_at_utc": r.get::<_, Option<String>>(2)?, "taken_at_local": r.get::<_, Option<String>>(3)?,
                    "tz_offset_min": r.get::<_, Option<i64>>(4)?, "date_source": r.get::<_, Option<String>>(5)?,
                    "date_confidence": r.get::<_, i64>(6)?, "width": r.get::<_, Option<i64>>(7)?,
                    "height": r.get::<_, Option<i64>>(8)?, "orientation": r.get::<_, Option<i64>>(9)?,
                    "duration_ms": r.get::<_, Option<i64>>(10)?, "latitude": r.get::<_, Option<f64>>(11)?,
                    "longitude": r.get::<_, Option<f64>>(12)?, "altitude": r.get::<_, Option<f64>>(13)?,
                    "make": r.get::<_, Option<String>>(14)?, "model": r.get::<_, Option<String>>(15)?,
                    "lens": r.get::<_, Option<String>>(16)?, "rating": r.get::<_, i64>(17)?,
                    "favorite": r.get::<_, i64>(18)? != 0, "primary_file_id": r.get::<_, Option<i64>>(19)?,
                    "thumb_status": r.get::<_, String>(20)?,
                    "iso": r.get::<_, Option<i64>>(21)?, "f_number": r.get::<_, Option<f64>>(22)?,
                    "exposure_s": r.get::<_, Option<f64>>(23)?, "focal_mm": r.get::<_, Option<f64>>(24)?,
                    "focal_35mm": r.get::<_, Option<f64>>(25)?,
                    "thumb_error": r.get::<_, Option<String>>(26)?,
                }))
            },
        )?;
        let mut st = c.prepare(
            "SELECT f.id, f.rel_path, f.name, f.ext, f.media_class, f.role, f.size, f.mtime, f.state, v.last_mount,
                    v.label, v.online, f.cloud, f.volume_id
             FROM file f JOIN volume v ON v.id = f.volume_id
             WHERE f.asset_id = ?1 ORDER BY f.role = 'primary' DESC, f.name",
        )?;
        let files = st
            .query_map([id], |r| {
                let mount: Option<String> = r.get(9)?;
                let rel: String = r.get(1)?;
                let full = mount
                    .map(|m| {
                        alight_core::paths::join(std::path::Path::new(&m), &rel)
                            .to_string_lossy()
                            .into_owned()
                    })
                    .unwrap_or(rel.clone());
                let file_id: i64 = r.get(0)?;
                Ok(json!({
                    "id": r.get::<_, i64>(0)?, "path": full, "name": r.get::<_, String>(2)?,
                    "ext": r.get::<_, String>(3)?, "media_class": r.get::<_, String>(4)?,
                    "role": r.get::<_, Option<String>>(5)?, "size": r.get::<_, i64>(6)?,
                    "mtime": r.get::<_, String>(7)?, "state": r.get::<_, String>(8)?,
                    "volume_label": r.get::<_, Option<String>>(10)?, "online": r.get::<_, i64>(11)? != 0,
                    "cloud": r.get::<_, i64>(12)? != 0,
                    "volume_id": r.get::<_, i64>(13)?, "rel_path": rel,
                    "metadata": Value::Null,
                    "_id": file_id,
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        // Full metadata is read on demand (and cached) only for the files of the asset being viewed.
        let files = files
            .into_iter()
            .map(|mut f| {
                let fid = f["_id"].as_i64().unwrap_or_default();
                if f["online"].as_bool() == Some(true) && f["state"] == "present" {
                    f["metadata"] = lib.full_metadata(&c, fid).ok().flatten().unwrap_or(Value::Null);
                }
                // Videos: whether the browser can probably play the file itself, and where to get
                // a version it can (transcoded on first use).
                let class = f["media_class"].as_str().unwrap_or("");
                if matches!(class, "video" | "insta_video" | "insta_proxy") {
                    let ext = f["ext"].as_str().unwrap_or("").to_lowercase();
                    let guess = alight_core::playback::guess_playable(&ext, &f["metadata"]);
                    f["playable"] = json!(guess.unwrap_or(true));
                    f["stream_url"] = json!(format!("/api/files/{fid}/stream"));
                }
                f.as_object_mut().map(|o| o.remove("_id"));
                f
            })
            .collect::<Vec<_>>();
        let mut asset = asset;
        asset["hidden"] = json!(c.query_row("SELECT hidden FROM asset WHERE id = ?1", [id], |r| r
            .get::<_, i64>(0))? != 0);
        let picture: Option<String> =
            c.query_row("SELECT picture_edit FROM asset WHERE id = ?1", [id], |r| r.get(0))?;
        asset["picture_edit"] = json!(PictureEdit::parse(picture.as_deref()));
        asset["edited"] = json!(alight_core::edits::of_asset(&c, id)?);
        asset["place"] = json!(alight_core::places::of_asset(&c, id)?);
        asset["tags"] = json!(lib.asset_tags(&c, id)?);
        asset["smart"] = Library::smart_detail(&c, id)?;
        asset["notes"] = json!(c.query_row("SELECT notes FROM asset WHERE id = ?1", [id], |r| r
            .get::<_, Option<String>>(0))?);
        let mut st = c.prepare(
            "SELECT c.id, c.name FROM collection_asset x JOIN collection c ON c.id = x.collection_id
             WHERE x.asset_id = ?1 ORDER BY c.name",
        )?;
        let albums = st
            .query_map([id], |r| {
                Ok(json!({ "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)? }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        asset["albums"] = json!(albums);
        Ok(json!({ "asset": asset, "files": files }))
    })
    .await?;
    Ok(Json(v))
}

/// A generated JPEG (thumbnail or preview). The browser may show its copy at once, but once the
/// copy is a few minutes old it checks back (cheaply, by ETag), so a picture that was made again
/// replaces the old one without anybody clearing the browser cache.
fn jpeg_file(path: PathBuf, request: &HeaderMap) -> Response {
    const CACHE: &str = "private, max-age=600, stale-while-revalidate=604800";
    let Ok(md) = std::fs::metadata(&path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let modified = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let etag = format!("\"{modified:x}-{:x}\"", md.len());
    let known = request
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim().trim_start_matches("W/") == etag));
    let headers = [
        (header::CONTENT_TYPE, "image/jpeg".to_string()),
        (header::CACHE_CONTROL, CACHE.to_string()),
        (header::ETAG, etag),
    ];
    if known {
        return (StatusCode::NOT_MODIFIED, headers).into_response();
    }
    match std::fs::read(&path) {
        Ok(bytes) => (headers, bytes).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Limits on-demand thumbnail rendering so a fast scroll cannot start hundreds of decodes at once.
static THUMB_SLOTS: std::sync::LazyLock<tokio::sync::Semaphore> = std::sync::LazyLock::new(|| {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    tokio::sync::Semaphore::new((cores * 3 / 4).clamp(4, 16))
});

async fn asset_thumb(State(lib): State<AppState>, Path(id): Path<i64>, headers: HeaderMap) -> ApiResult<Response> {
    let _slot = THUMB_SLOTS.acquire().await?;
    let path = blocking(move || lib.thumb_now(id)).await?;
    Ok(match path {
        Some(p) => jpeg_file(p, &headers),
        None => StatusCode::NOT_FOUND.into_response(),
    })
}

const BROWSER_IMAGES: &[&str] = &["jpg", "jpeg", "jpe", "jfif", "png", "gif", "webp", "bmp", "avif"];

#[derive(Deserialize)]
struct ViewParams {
    /// "full" = original resolution (for 1:1 viewing) instead of a 2048 px preview.
    size: Option<String>,
    /// "1" = without the user's turning and cropping.
    unedited: Option<String>,
}

async fn asset_view(
    State(lib): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<ViewParams>,
    req: Request,
) -> ApiResult<Response> {
    let full = q.size.as_deref() == Some("full");
    let unedited = q.unedited.is_some();
    let l = lib.clone();
    let direct = blocking(move || {
        let c = l.conn()?;
        let row: Option<(i64, String, bool)> = c
            .query_row(
                "SELECT f.id, f.ext, a.picture_edit IS NOT NULL FROM asset a JOIN file f ON f.id = a.primary_file_id WHERE a.id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        // Browsers honour EXIF orientation for JPEG themselves, so originals are fine to send.
        Ok(match row {
            Some((fid, ext, edited)) if BROWSER_IMAGES.contains(&ext.as_str()) && (unedited || !edited) => l.file_path(&c, fid)?,
            _ => None,
        })
    })
    .await?;
    if let Some(p) = direct {
        return Ok(ServeFile::new(p).oneshot(req).await?.into_response());
    }
    let preview = blocking(move || lib.preview_sized(id, full, unedited)).await?;
    Ok(jpeg_file(preview, req.headers()))
}

async fn file_content(State(lib): State<AppState>, Path(id): Path<i64>, req: Request) -> ApiResult<Response> {
    let path = blocking(move || {
        let c = lib.conn()?;
        lib.file_path(&c, id)
    })
    .await?;
    let Some(path) = path else {
        return Ok((StatusCode::NOT_FOUND, "硬盘未连接").into_response());
    };
    let mut resp = ServeFile::new(path).oneshot(req).await?.map(Body::new);
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, "private, max-age=3600".parse().unwrap());
    Ok(resp)
}

// ---------- duplicates and map ----------

#[derive(Deserialize)]
struct Paging {
    #[serde(default)]
    offset: i64,
    #[serde(default = "default_limit")]
    limit: i64,
    #[serde(default)]
    stacked: bool,
    /// Compute the duplicate families again instead of paging through the last computation.
    #[serde(default)]
    fresh: bool,
}
fn default_limit() -> i64 {
    100
}

async fn duplicates(State(lib): State<AppState>, Query(pg): Query<Paging>) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let c = lib.conn()?;
        if pg.stacked {
            let mounts = lib.refresh_volumes(&c)?;
            return duplicates::page(&c, &lib.db_path, &mounts, pg.offset, pg.limit, pg.fresh);
        }
        let total: i64 = c.query_row("SELECT COUNT(*) FROM dup_group", [], |r| r.get(0))?;
        let wasted: i64 = c.query_row(
            "SELECT COALESCE(SUM(g.size * (SELECT COUNT(*) - 1 FROM dup_member m WHERE m.group_id = g.id)), 0) FROM dup_group g",
            [],
            |r| r.get(0),
        )?;
        let mut gs = c.prepare("SELECT id, kind, size FROM dup_group ORDER BY size DESC LIMIT ?1 OFFSET ?2")?;
        let groups: Vec<(i64, String, i64)> = gs
            .query_map(params![pg.limit, pg.offset], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        let mut ms = c.prepare(
            "SELECT f.id, f.asset_id, f.rel_path, f.mtime, v.last_mount, v.label, v.online, m.suggested_keep, m.reason
             FROM dup_member m JOIN file f ON f.id = m.file_id JOIN volume v ON v.id = f.volume_id
             WHERE m.group_id = ?1 ORDER BY m.suggested_keep DESC, f.rel_path",
        )?;
        let mut out = Vec::new();
        for (gid, kind, size) in groups {
            let members = ms
                .query_map([gid], |r| {
                    let mount: Option<String> = r.get(4)?;
                    let rel: String = r.get(2)?;
                    Ok(json!({
                        "file_id": r.get::<_, i64>(0)?, "asset_id": r.get::<_, Option<i64>>(1)?,
                        "path": mount.map(|m| alight_core::paths::join(std::path::Path::new(&m), &rel).to_string_lossy().into_owned()).unwrap_or(rel),
                        "mtime": r.get::<_, String>(3)?, "volume_label": r.get::<_, Option<String>>(5)?,
                        "online": r.get::<_, i64>(6)? != 0, "suggested_keep": r.get::<_, i64>(7)? != 0,
                        "reason": r.get::<_, Option<String>>(8)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            out.push(json!({ "id": gid, "kind": kind, "size": size, "members": members }));
        }
        Ok(json!({ "total": total, "wasted_bytes": wasted, "groups": out }))
    })
    .await?;
    Ok(Json(v))
}

// ---------- disk-changing operations (plan -> execute -> undo) ----------

#[derive(Deserialize)]
struct QuarantineReq {
    file_ids: Vec<i64>,
    note: Option<String>,
}

async fn plan_quarantine(State(lib): State<AppState>, Json(b): Json<QuarantineReq>) -> ApiResult<Json<Value>> {
    let v = blocking(move || lib.plan_quarantine(&b.file_ids, true, b.note.as_deref())).await?;
    Ok(Json(json!(v)))
}

#[derive(Deserialize)]
struct DeleteReq {
    asset_ids: Vec<i64>,
}

/// "Delete" in the UI: plan setting the assets aside in the quarantine.
async fn plan_delete(State(lib): State<AppState>, Json(b): Json<DeleteReq>) -> ApiResult<Json<Value>> {
    let v = blocking(move || lib.plan_delete(&b.asset_ids, Some("手动删除"))).await?;
    Ok(Json(json!(v)))
}

#[derive(Deserialize)]
struct MoveReq {
    asset_ids: Vec<i64>,
    dest: String,
    note: Option<String>,
}

async fn plan_move(State(lib): State<AppState>, Json(b): Json<MoveReq>) -> ApiResult<Json<Value>> {
    let v =
        blocking(move || lib.plan_move(&b.asset_ids, std::path::Path::new(b.dest.trim()), b.note.as_deref())).await?;
    Ok(Json(json!(v)))
}

async fn list_ops(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    let v = blocking(move || lib.list_ops(200)).await?;
    Ok(Json(json!(v)))
}

async fn op_view(State(lib): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let v = blocking(move || lib.op_view(id)).await?;
    Ok(Json(json!(v)))
}

/// Counts only, for polling while an operation runs.
async fn op_progress(State(lib): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let v = blocking(move || lib.op_progress(id)).await?;
    Ok(Json(json!(v)))
}

#[derive(Deserialize, Default)]
struct ExecuteReq {
    /// Required (true) to run a purge, which deletes quarantined files for good.
    #[serde(default)]
    confirm_permanent_delete: bool,
}

async fn op_execute(
    State(lib): State<AppState>,
    Path(id): Path<i64>,
    body: axum::body::Bytes,
) -> ApiResult<Json<Value>> {
    let req: ExecuteReq = if body.iter().all(u8::is_ascii_whitespace) {
        ExecuteReq::default()
    } else {
        serde_json::from_slice(&body)?
    };
    let v = blocking(move || {
        let r = lib.execute_op_confirmed(id, req.confirm_permanent_delete);
        duplicates::invalidate();
        r
    })
    .await?;
    Ok(Json(json!(v)))
}

async fn quarantine(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    let v = blocking(move || lib.quarantine()).await?;
    Ok(Json(json!(v)))
}

#[derive(Deserialize)]
struct PurgeReq {
    #[serde(default)]
    op_ids: Vec<i64>,
    stack_keys: Option<Vec<String>>,
    #[serde(default)]
    all: bool,
    /// Also delete files for which no other copy could be confirmed.
    #[serde(default)]
    include_unverified: bool,
    note: Option<String>,
}

/// Plan emptying the quarantine. Nothing is deleted until the plan is executed with
/// `confirm_permanent_delete`.
async fn plan_purge(State(lib): State<AppState>, Json(b): Json<PurgeReq>) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let request = alight_core::purge::PurgeRequest {
            op_ids: b.op_ids,
            all: b.all,
            include_unverified: b.include_unverified,
            note: b.note,
        };
        match b.stack_keys {
            Some(keys) => lib.plan_purge_stacks(&request, &keys),
            None => lib.plan_purge(&request),
        }
    })
    .await?;
    Ok(Json(json!(v)))
}

async fn op_undo(State(lib): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let r = lib.undo_op(id);
        duplicates::invalidate();
        r
    })
    .await?;
    Ok(Json(json!(v)))
}

async fn op_discard(State(lib): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    blocking(move || lib.discard_op(id)).await?;
    Ok(Json(json!({ "ok": true })))
}
