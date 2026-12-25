//! Tags, albums, favourites, ratings and notes. Database only.

use alight_core::edits::{PlaceEdit, TimeEdit};
use alight_core::picture::PictureChange;
use axum::extract::{Path, Query, State};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{blocking, ApiResult, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/tags", get(list_tags).post(create_tag))
        .route("/api/tags/{id}", patch(update_tag).delete(delete_tag))
        .route("/api/assets/tags", post(tag_assets))
        .route("/api/assets/update", post(update_assets))
        .route("/api/assets/edit", post(edit_assets))
        .route("/api/assets/picture", post(edit_pictures))
        .route("/api/assets/{id}/located-around", get(located_around))
        .route("/api/places/search", get(search_places))
        .route("/api/albums", get(list_albums).post(create_album))
        .route("/api/albums/{id}", patch(rename_album).delete(delete_album))
        .route("/api/albums/{id}/assets", post(album_assets))
        .route("/api/import/eagle", post(import_eagle))
        .route("/api/storage", get(storage))
        .route("/api/storage/move", post(move_storage))
}

async fn list_tags(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(json!(blocking(move || lib.tags()).await?)))
}

#[derive(Deserialize)]
struct TagBody {
    name: Option<String>,
    color: Option<String>,
}

async fn create_tag(State(lib): State<AppState>, Json(b): Json<TagBody>) -> ApiResult<Json<Value>> {
    let id = blocking(move || lib.create_tag(b.name.as_deref().unwrap_or(""), b.color.as_deref())).await?;
    Ok(Json(json!({ "id": id })))
}

async fn update_tag(
    State(lib): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<TagBody>,
) -> ApiResult<Json<Value>> {
    let id = blocking(move || lib.update_tag(id, b.name.as_deref(), b.color.as_deref())).await?;
    Ok(Json(json!({ "id": id })))
}

async fn delete_tag(State(lib): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    blocking(move || lib.delete_tag(id)).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct TagAssets {
    asset_ids: Vec<i64>,
    #[serde(default)]
    add: Vec<String>,
    #[serde(default)]
    remove: Vec<i64>,
}

async fn tag_assets(State(lib): State<AppState>, Json(b): Json<TagAssets>) -> ApiResult<Json<Value>> {
    blocking(move || lib.tag_assets(&b.asset_ids, &b.add, &b.remove, "manual")).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct UpdateAssets {
    asset_ids: Vec<i64>,
    favorite: Option<bool>,
    /// 0..5
    rating: Option<i64>,
    notes: Option<String>,
    hidden: Option<bool>,
}

async fn update_assets(State(lib): State<AppState>, Json(b): Json<UpdateAssets>) -> ApiResult<Json<Value>> {
    blocking(move || {
        let mut c = lib.conn()?;
        let tx = c.transaction()?;
        let now = alight_core::db::now();
        for id in &b.asset_ids {
            if let Some(f) = b.favorite {
                tx.execute(
                    "UPDATE asset SET favorite = ?2, updated_at = ?3 WHERE id = ?1",
                    params![id, f as i64, now],
                )?;
            }
            if let Some(r) = b.rating {
                tx.execute(
                    "UPDATE asset SET rating = ?2, updated_at = ?3 WHERE id = ?1",
                    params![id, r.clamp(0, 5), now],
                )?;
            }
            if let Some(n) = &b.notes {
                let n = (!n.trim().is_empty()).then_some(n.as_str());
                tx.execute(
                    "UPDATE asset SET notes = ?2, updated_at = ?3 WHERE id = ?1",
                    params![id, n, now],
                )?;
            }
            if let Some(h) = b.hidden {
                tx.execute(
                    "UPDATE asset SET hidden = ?2, updated_at = ?3 WHERE id = ?1",
                    params![id, h as i64, now],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    })
    .await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct EditAssets {
    asset_ids: Vec<i64>,
    time: Option<TimeEdit>,
    place: Option<PlaceEdit>,
}

/// Correct capture time and position, in the library only.
async fn edit_assets(State(lib): State<AppState>, Json(b): Json<EditAssets>) -> ApiResult<Json<Value>> {
    let n = blocking(move || lib.edit_assets(&b.asset_ids, b.time.as_ref(), b.place.as_ref())).await?;
    Ok(Json(json!({ "changed": n })))
}

#[derive(Deserialize)]
struct EditPictures {
    asset_ids: Vec<i64>,
    change: PictureChange,
}

/// Turn, straighten, mirror and crop: how photos are shown, never what is in the files.
async fn edit_pictures(State(lib): State<AppState>, Json(b): Json<EditPictures>) -> ApiResult<Json<Value>> {
    let l = lib.clone();
    let n = blocking(move || l.edit_pictures(&b.asset_ids, &b.change)).await?;
    crate::smart::kick();
    Ok(Json(json!({ "changed": n, "thumb_epoch": lib.thumb_epoch() })))
}

async fn located_around(State(lib): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    Ok(Json(json!(blocking(move || lib.located_around(id)).await?)))
}

#[derive(Deserialize)]
struct PlaceQuery {
    q: String,
}

async fn search_places(Query(p): Query<PlaceQuery>) -> ApiResult<Json<Value>> {
    let hits = blocking(move || alight_core::places::with_places(|all| Ok(all.search(&p.q, 8)))).await?;
    Ok(Json(json!(hits)))
}

async fn list_albums(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(json!(blocking(move || lib.albums()).await?)))
}

#[derive(Deserialize)]
struct AlbumBody {
    name: String,
}

async fn create_album(State(lib): State<AppState>, Json(b): Json<AlbumBody>) -> ApiResult<Json<Value>> {
    let id = blocking(move || lib.create_album(&b.name)).await?;
    Ok(Json(json!({ "id": id })))
}

async fn rename_album(
    State(lib): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<AlbumBody>,
) -> ApiResult<Json<Value>> {
    blocking(move || lib.rename_album(id, &b.name)).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn delete_album(State(lib): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    blocking(move || lib.delete_album(id)).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct AlbumAssets {
    #[serde(default)]
    add: Vec<i64>,
    #[serde(default)]
    remove: Vec<i64>,
}

async fn album_assets(
    State(lib): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<AlbumAssets>,
) -> ApiResult<Json<Value>> {
    blocking(move || lib.album_assets(id, &b.add, &b.remove)).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct EagleBody {
    /// The `.library` folder, or a folder containing one.
    path: String,
    /// Default true: report what would be imported without writing anything.
    #[serde(default = "yes")]
    dry_run: bool,
}

fn yes() -> bool {
    true
}

/// Copy tags, folders (as albums), notes and ratings from an Eagle library onto matching files.
async fn import_eagle(State(lib): State<AppState>, Json(b): Json<EagleBody>) -> ApiResult<Json<Value>> {
    let report = blocking(move || lib.import_eagle(std::path::Path::new(&b.path), b.dry_run)).await?;
    Ok(Json(json!(report)))
}

/// Where the database and thumbnails live and how much space they use.
async fn storage(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(json!(blocking(move || lib.storage_info()).await?)))
}

#[derive(Deserialize)]
struct MoveStorage {
    path: String,
}

/// Copy the library folder to a new place (e.g. off the C: drive); used after a restart.
async fn move_storage(State(lib): State<AppState>, Json(b): Json<MoveStorage>) -> ApiResult<Json<Value>> {
    let dest = std::path::PathBuf::from(b.path.trim());
    if !dest.is_absolute() {
        return Err(anyhow::anyhow!("请填写完整路径，例如 D:\\Alight").into());
    }
    if !lib.progress.try_start() {
        return Err(anyhow::anyhow!("正在扫描或执行其他任务，请等它结束后再迁移").into());
    }
    std::thread::spawn(move || {
        if let Err(e) = lib.copy_library_to(&dest) {
            lib.progress.error(format!("迁移库目录失败：{e:#}"));
        }
        lib.progress.finish();
        crate::task_done(&lib);
    });
    Ok(Json(json!({ "started": true })))
}
