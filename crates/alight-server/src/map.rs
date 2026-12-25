//! Map tiles for the UI, fetched and cached by the server.
//!
//! The browser only ever talks to Alight, so a phone on the LAN needs no internet access of its
//! own and tiles seen once keep working offline. The tile source and the proxy are settings.
//! Offline packs are raster MBTiles files, opened read-only wherever the user keeps them.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use alight_core::Library;
use anyhow::{bail, Context, Result};
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::proxy::{self, Route};
use crate::{blocking, ApiResult, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/map/tiles/{z}/{x}/{y}", get(tile))
        .route("/api/map/config", get(get_config).put(put_config).post(put_config))
        .route("/api/map/test", post(test))
        .route("/api/map/cache/clear", post(clear_cache))
        .route("/api/map/offline", get(list_offline).post(add_offline))
        .route("/api/map/offline/{name}", axum::routing::delete(remove_offline))
}

struct Preset {
    id: &'static str,
    name: &'static str,
    url: &'static str,
    /// Values for `{s}` in the URL.
    subdomains: &'static [&'static str],
    attribution: &'static str,
    max_zoom: u8,
    /// Coordinate system the tiles are drawn in: wgs84, or gcj02 for maps made in mainland China.
    coord: &'static str,
    /// "map" (drawn, may be dimmed for a dark theme) or "imagery" (photos from above).
    kind: &'static str,
    /// Already dark: the UI must not dim it again.
    dark: bool,
}

const PRESETS: &[Preset] = &[
    Preset {
        id: "osm",
        name: "OpenStreetMap",
        url: "https://tile.openstreetmap.org/{z}/{x}/{y}.png",
        subdomains: &[],
        attribution: "© OpenStreetMap contributors",
        max_zoom: 19,
        coord: "wgs84",
        kind: "map",
        dark: false,
    },
    Preset {
        id: "carto-voyager",
        name: "CARTO Voyager（浅色）",
        url: "https://{s}.basemaps.cartocdn.com/rastertiles/voyager/{z}/{x}/{y}.png",
        subdomains: &["a", "b", "c", "d"],
        attribution: "© OpenStreetMap contributors © CARTO",
        max_zoom: 20,
        coord: "wgs84",
        kind: "map",
        dark: false,
    },
    Preset {
        id: "carto-dark",
        name: "CARTO Dark Matter（深色）",
        url: "https://{s}.basemaps.cartocdn.com/dark_all/{z}/{x}/{y}.png",
        subdomains: &["a", "b", "c", "d"],
        attribution: "© OpenStreetMap contributors © CARTO",
        max_zoom: 20,
        coord: "wgs84",
        kind: "map",
        dark: true,
    },
    Preset {
        id: "esri-imagery",
        name: "Esri 卫星影像",
        url: "https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}",
        subdomains: &[],
        attribution: "Esri, Maxar, Earthstar Geographics",
        max_zoom: 19,
        coord: "wgs84",
        kind: "imagery",
        dark: false,
    },
    Preset {
        id: "amap",
        name: "高德地图（国内直连，非官方接口）",
        url: "https://webrd0{s}.is.autonavi.com/appmaptile?lang=zh_cn&size=1&scale=1&style=8&x={x}&y={y}&z={z}",
        subdomains: &["1", "2", "3", "4"],
        attribution: "© 高德地图",
        max_zoom: 18,
        coord: "gcj02",
        kind: "map",
        dark: false,
    },
    Preset {
        id: "amap-satellite",
        name: "高德卫星图（国内直连，非官方接口）",
        url: "https://webst0{s}.is.autonavi.com/appmaptile?style=6&x={x}&y={y}&z={z}",
        subdomains: &["1", "2", "3", "4"],
        attribution: "© 高德地图",
        max_zoom: 18,
        coord: "gcj02",
        kind: "imagery",
        dark: false,
    },
];

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct MapSettings {
    /// A preset id, "custom", or "offline:<pack name>".
    pub source: String,
    /// For "custom": https://host/{z}/{x}/{y}.png, with optional {s} (a, b, c) and {key}.
    pub url_template: String,
    pub key: String,
    /// "" = the system proxy (or HTTPS_PROXY), "direct" = none, else http://… or socks5://…
    pub proxy: String,
    /// For "custom": wgs84 or gcj02.
    pub custom_coord: String,
    /// MBTiles files kept outside the library folder.
    pub offline: Vec<String>,
    /// Persisted across restarts, including for libraries created before tile versioning.
    cache_epoch: u64,
    custom_key_epoch: u64,
}

// Serialize read/modify/write operations so a simultaneous settings change cannot undo a clear.
static SETTINGS_WRITE: Mutex<()> = Mutex::new(());

pub fn load(lib: &Library) -> Result<MapSettings> {
    let c = lib.conn()?;
    let raw: Option<String> =
        rusqlite::OptionalExtension::optional(
            c.query_row("SELECT value FROM setting WHERE key = 'map'", [], |r| r.get(0)),
        )?;
    let mut s: MapSettings = raw.and_then(|r| serde_json::from_str(&r).ok()).unwrap_or_default();
    if s.source.is_empty() {
        s.source = "osm".into();
    }
    Ok(s)
}

fn save(lib: &Library, s: &MapSettings) -> Result<()> {
    lib.conn()?.execute(
        "INSERT INTO setting (key, value) VALUES ('map', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [serde_json::to_string(s)?],
    )?;
    reset_breaker();
    Ok(())
}

/// What a tile request needs, worked out from the settings.
struct Source {
    url: String,
    subdomains: Vec<String>,
    attribution: String,
    max_zoom: u8,
    coord: String,
    kind: &'static str,
    dark: bool,
}

/// Both clients and the on-disk cache use the same grid identity. Key changes advance a
/// counter so neither the credential nor a fingerprint of it is included in a tile URL.
fn tile_version(s: &MapSettings, pack: Option<&Pack>) -> String {
    let mut hash = blake3::Hasher::new();
    hash.update(&s.cache_epoch.to_le_bytes());
    hash.update(s.source.as_bytes());
    if let Some(p) = pack {
        hash.update(p.path.as_bytes());
        hash.update(p.coord.as_bytes());
        hash.update(p.scheme.as_bytes());
        hash.update(&p.bytes.to_le_bytes());
        hash.update(&p.modified.to_le_bytes());
        hash.update(&p.created.to_le_bytes());
    } else if s.source == "custom" {
        hash.update(&s.custom_key_epoch.to_le_bytes());
        hash.update(if s.custom_coord == "gcj02" { b"gcj02" } else { b"wgs84" });
        hash.update(s.url_template.trim().as_bytes());
    } else if let Some(preset) = PRESETS.iter().find(|p| p.id == s.source) {
        hash.update(preset.coord.as_bytes());
        hash.update(preset.url.as_bytes());
    }
    format!("t1-{}", &hash.finalize().to_hex()[..32])
}

fn resolve(s: &MapSettings) -> Result<Source> {
    if let Some(p) = PRESETS.iter().find(|p| p.id == s.source) {
        return Ok(Source {
            url: p.url.to_string(),
            subdomains: p.subdomains.iter().map(|x| x.to_string()).collect(),
            attribution: p.attribution.to_string(),
            max_zoom: p.max_zoom,
            coord: p.coord.to_string(),
            kind: p.kind,
            dark: p.dark,
        });
    }
    if s.source != "custom" {
        bail!("未知的地图源：{}", s.source);
    }
    let url = s.url_template.trim();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        bail!("自定义地图源需要以 http:// 或 https:// 开头的地址");
    }
    if !(url.contains("{z}") && url.contains("{x}") && (url.contains("{y}") || url.contains("{-y}"))) {
        bail!("自定义地图源的地址里要有 {{z}}、{{x}}、{{y}}");
    }
    Ok(Source {
        url: url.to_string(),
        subdomains: ["a", "b", "c"].iter().map(|x| x.to_string()).collect(),
        attribution: String::new(),
        max_zoom: 19,
        coord: if s.custom_coord == "gcj02" {
            "gcj02".into()
        } else {
            "wgs84".into()
        },
        kind: "map",
        dark: false,
    })
}

fn tile_url(src: &Source, key: &str, z: u8, x: u32, y: u32) -> String {
    let sub = match src.subdomains.len() {
        0 => "",
        n => &src.subdomains[((x + y) as usize) % n],
    };
    src.url
        .replace("{s}", sub)
        .replace("{z}", &z.to_string())
        .replace("{x}", &x.to_string())
        .replace("{-y}", &((1u32 << z) - 1 - y).to_string())
        .replace("{y}", &y.to_string())
        .replace("{key}", key)
        .replace("{r}", "")
}

/// One agent (connection pool) per way out; see `proxy::route` for which one a request takes.
fn agent(route: &Route) -> Result<ureq::Agent> {
    static AGENTS: Mutex<Option<HashMap<Route, ureq::Agent>>> = Mutex::new(None);
    let mut g = AGENTS.lock().unwrap_or_else(|e| e.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    if let Some(a) = map.get(route) {
        return Ok(a.clone());
    }
    let a = new_agent(route, Some(Duration::from_secs(15)))?;
    map.insert(route.clone(), a.clone());
    Ok(a)
}

/// `limit` is the time one request may take altogether, body included.
pub(crate) fn new_agent(route: &Route, limit: Option<Duration>) -> Result<ureq::Agent> {
    let mut b = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(if limit.is_some() { 6 } else { 20 })))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_global(limit)
        .http_status_as_error(false)
        .user_agent(concat!(
            "Alight/",
            env!("CARGO_PKG_VERSION"),
            " (self-hosted photo library)"
        ))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        );
    match route {
        // ureq's default: the proxy environment variables.
        Route::Env => {}
        Route::Direct => b = b.proxy(None),
        Route::Proxy(p) => b = b.proxy(Some(parse_proxy(p)?)),
    }
    Ok(b.build().into())
}

fn parse_proxy(p: &str) -> Result<ureq::Proxy> {
    ureq::Proxy::new(p).map_err(|e| anyhow::anyhow!("代理地址无效：{e}"))
}

fn image_type(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xFF, 0xD8, ..] => Some("image/jpeg"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        [b'G', b'I', b'F', ..] => Some("image/gif"),
        _ => None,
    }
}

fn download(src: &Source, s: &MapSettings, z: u8, x: u32, y: u32) -> Result<Vec<u8>> {
    let url = tile_url(src, s.key.trim(), z, x, y);
    let mut resp = agent(&proxy::route(&s.proxy, &url))?
        .get(&url)
        .call()
        .map_err(|e| anyhow::anyhow!("连接地图服务器失败：{e}"))?;
    let status = resp.status().as_u16();
    if status != 200 {
        bail!("地图服务器返回 {status}");
    }
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(8 << 20)
        .read_to_vec()
        .map_err(|e| anyhow::anyhow!("下载瓦片中断：{e}"))?;
    if image_type(&bytes).is_none() {
        bail!("地图服务器返回的不是图片");
    }
    Ok(bytes)
}

// After a few failures in a row, stop waiting on the network for a while: a map view asks for
// dozens of tiles and each would otherwise sit out the full timeout.
static BREAKER: Mutex<(u32, Option<Instant>, String)> = Mutex::new((0, None, String::new()));

fn reset_breaker() {
    *BREAKER.lock().unwrap_or_else(|e| e.into_inner()) = (0, None, String::new());
}

fn breaker_open() -> Option<String> {
    let g = BREAKER.lock().unwrap_or_else(|e| e.into_inner());
    match g.1 {
        Some(at) if g.0 >= 4 && at.elapsed() < Duration::from_secs(20) => Some(g.2.clone()),
        _ => None,
    }
}

fn breaker_note(err: Option<&anyhow::Error>) {
    let mut g = BREAKER.lock().unwrap_or_else(|e| e.into_inner());
    match err {
        None => *g = (0, None, String::new()),
        Some(e) => *g = (g.0 + 1, Some(Instant::now()), format!("{e:#}")),
    }
}

const FRESH: Duration = Duration::from_secs(30 * 24 * 3600);

fn tiles_dir(lib: &Library) -> PathBuf {
    lib.cache_dir.join("tiles")
}

#[derive(Deserialize, Default)]
struct TileQuery {
    s: Option<String>,
    v: Option<String>,
}

fn stale_tile() -> Response {
    (
        StatusCode::CONFLICT,
        [(header::CACHE_CONTROL, "no-store")],
        "地图源已更新，请重新加载地图",
    )
        .into_response()
}

fn image_response((bytes, mime): (Vec<u8>, &'static str), cacheable: bool) -> Response {
    let policy = if cacheable {
        "private, max-age=604800"
    } else {
        "no-store"
    };
    ([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, policy)], bytes).into_response()
}

fn get_tile(lib: &Library, query: &TileQuery, z: u8, x: u32, y: u32) -> Result<Response> {
    if z > 22 || x >= (1u32 << z) || y >= (1u32 << z) {
        bail!("瓦片坐标超出范围");
    }
    let s = load(lib)?;
    if query.s.as_ref().is_some_and(|id| id != &s.source) {
        return Ok(stale_tile());
    }
    let offline = s.source.strip_prefix("offline:");
    let pack = offline.and_then(|name| find_pack(lib, &s, name));
    let version = tile_version(&s, pack.as_ref());
    // Older clients had either no version or an in-memory retry counter. Serve them
    // without letting browsers retain the result under an ambiguous address.
    let legacy = query
        .v
        .as_ref()
        .is_none_or(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()));
    if !legacy && (query.s.is_none() || query.v.as_ref() != Some(&version)) {
        return Ok(stale_tile());
    }
    if offline.is_some() {
        let pack = pack.context("找不到这个离线地图包")?;
        let data = mbtiles_tile(&pack, z, x, y)?;
        if !pack.current() {
            return Ok(stale_tile());
        }
        return Ok(image_response(data.context("离线包里没有这一块")?, !legacy));
    }
    let src = resolve(&s)?;
    // Existing preset directories have always contained only direct downloads. Old
    // custom directories lack the coordinate system, so they cannot be safely reused.
    let folder = if s.cache_epoch == 0 && s.source != "custom" {
        &s.source
    } else {
        &version
    };
    let file = tiles_dir(lib)
        .join(folder)
        .join(z.to_string())
        .join(x.to_string())
        .join(format!("{y}.tile"));
    let cached = std::fs::metadata(&file).ok().filter(|m| m.len() > 0);
    let fresh = cached
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age < FRESH);
    let read_cache = || -> Option<(Vec<u8>, &'static str)> {
        let b = std::fs::read(&file).ok()?;
        let t = image_type(&b)?;
        Some((b, t))
    };
    if fresh {
        if let Some(hit) = read_cache() {
            return Ok(image_response(hit, !legacy));
        }
    }
    let err = match breaker_open() {
        Some(why) => anyhow::anyhow!("{why}"),
        None => match download(&src, &s, z, x, y) {
            Ok(bytes) => {
                breaker_note(None);
                if let Some(dir) = file.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let tmp = file.with_extension(format!("{}-{:?}.tmp", std::process::id(), std::thread::current().id()));
                if std::fs::write(&tmp, &bytes).is_ok() && std::fs::rename(&tmp, &file).is_err() {
                    let _ = std::fs::remove_file(&tmp);
                }
                let t = image_type(&bytes).unwrap_or("image/png");
                return Ok(image_response((bytes, t), !legacy));
            }
            Err(e) => {
                breaker_note(Some(&e));
                e
            }
        },
    };
    // A shared coordinate system alone says nothing about the style or alignment of a pack.
    if cached.is_some() {
        if let Some(hit) = read_cache() {
            return Ok(image_response(hit, false));
        }
    }
    if let Some(hit) = fallback_tile(lib, &s, &src, z, x, y) {
        return Ok(image_response(hit, false));
    }
    Err(err)
}

fn fallback_tile(
    lib: &Library,
    s: &MapSettings,
    src: &Source,
    z: u8,
    x: u32,
    y: u32,
) -> Option<(Vec<u8>, &'static str)> {
    if s.source == "custom" {
        return None;
    }
    for pack in offline_packs(lib, s) {
        if pack.usable && pack.source.as_deref() == Some(&s.source) && pack.coord == src.coord {
            if let Ok(Some(data)) = mbtiles_tile(&pack, z, x, y) {
                if pack.current() {
                    return Some(data);
                }
            }
        }
    }
    None
}

async fn tile(
    State(lib): State<AppState>,
    UrlPath((z, x, y)): UrlPath<(u8, u32, String)>,
    Query(query): Query<TileQuery>,
) -> Response {
    // Accept "123" and "123.png".
    let Some(y) = y.split('.').next().and_then(|v| v.parse::<u32>().ok()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match tokio::task::spawn_blocking(move || get_tile(&lib, &query, z, x, y)).await {
        Ok(Ok(response)) => response,
        Ok(Err(e)) => (
            StatusCode::BAD_GATEWAY,
            [(header::CACHE_CONTROL, "no-store")],
            format!("{e:#}"),
        )
            .into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

// ---------- offline packs (raster MBTiles) ----------

#[derive(Serialize, Clone, Debug)]
struct Pack {
    name: String,
    path: String,
    coord: &'static str,
    scheme: &'static str,
    /// An explicit preset ID is required for this pack to stand in for an online source.
    source: Option<String>,
    #[serde(skip)]
    modified: u128,
    #[serde(skip)]
    created: u128,
    /// png | jpg | webp | pbf …
    format: String,
    min_zoom: Option<i64>,
    max_zoom: Option<i64>,
    bounds: Option<String>,
    bytes: u64,
    /// False for vector packs and unreadable files.
    usable: bool,
    problem: Option<String>,
    /// Registered by path (as opposed to sitting in the library's maps folder).
    external: bool,
}

fn pack_stamp(path: &Path) -> Option<(u64, u128, u128)> {
    let meta = std::fs::metadata(path).ok()?;
    let nanos = |t: SystemTime| t.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_nanos();
    Some((
        meta.len(),
        nanos(meta.modified().ok()?),
        meta.created().map(nanos).unwrap_or(0),
    ))
}

impl Pack {
    fn current(&self) -> bool {
        pack_stamp(Path::new(&self.path)) == Some((self.bytes, self.modified, self.created))
    }
}

fn open_mbtiles(path: &Path) -> Result<rusqlite::Connection> {
    // immutable: no locks and no journal files next to the user's file.
    let escaped = path
        .to_string_lossy()
        .replace('%', "%25")
        .replace('\\', "/")
        .replace('?', "%3f")
        .replace('#', "%23");
    let uri = format!("file:{escaped}?immutable=1");
    Ok(rusqlite::Connection::open_with_flags(
        uri,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )?)
}

fn mbtiles_tile(pack: &Pack, z: u8, x: u32, y: u32) -> Result<Option<(Vec<u8>, &'static str)>> {
    if !pack.usable {
        bail!("{}", pack.problem.as_deref().unwrap_or("无法使用这个离线包"));
    }
    let c = open_mbtiles(Path::new(&pack.path))?;
    let row = if pack.scheme == "xyz" { y } else { (1u32 << z) - 1 - y };
    let data: Option<Vec<u8>> = rusqlite::OptionalExtension::optional(c.query_row(
        "SELECT tile_data FROM tiles WHERE zoom_level = ?1 AND tile_column = ?2 AND tile_row = ?3",
        rusqlite::params![z, x, row],
        |r| r.get(0),
    ))?;
    Ok(data.and_then(|b| image_type(&b).map(|t| (b, t))))
}

fn describe_pack(path: &Path, external: bool) -> Pack {
    static PACKS: LazyLock<Mutex<HashMap<PathBuf, Pack>>> = LazyLock::new(Default::default);
    let stamp = pack_stamp(path);
    if let Some(p) = PACKS.lock().unwrap_or_else(|e| e.into_inner()).get(path) {
        if stamp == Some((p.bytes, p.modified, p.created)) && p.external == external {
            return p.clone();
        }
    }
    let (bytes, modified, created) = stamp.unwrap_or_default();
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut p = Pack {
        name,
        path: path.display().to_string(),
        coord: "wgs84",
        scheme: "tms",
        source: None,
        modified,
        created,
        format: String::new(),
        min_zoom: None,
        max_zoom: None,
        bounds: None,
        bytes,
        usable: false,
        problem: None,
        external,
    };
    let read = || -> Result<HashMap<String, String>> {
        let c = open_mbtiles(path)?;
        let mut st = c.prepare("SELECT name, value FROM metadata")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let meta = rows
            .flatten()
            .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
            .collect();
        c.query_row("SELECT 1 FROM tiles LIMIT 1", [], |_| Ok(()))?;
        Ok(meta)
    };
    match read() {
        Ok(meta) => {
            let coord = ["coord", "coordinate_system", "coord_sys", "crs"]
                .iter()
                .find_map(|key| meta.get(*key));
            if coord.is_some_and(|v| v.replace(['-', '_'], "").eq_ignore_ascii_case("gcj02")) {
                p.coord = "gcj02";
            }
            if meta.get("scheme").is_some_and(|v| v.eq_ignore_ascii_case("xyz")) {
                p.scheme = "xyz";
            }
            p.source = meta
                .get("alight_source")
                .or_else(|| meta.get("source"))
                .and_then(|id| PRESETS.iter().find(|s| s.id.eq_ignore_ascii_case(id)))
                .map(|s| s.id.to_owned());
            p.format = meta.get("format").cloned().unwrap_or_default().to_lowercase();
            p.min_zoom = meta.get("minzoom").and_then(|v| v.parse().ok());
            p.max_zoom = meta.get("maxzoom").and_then(|v| v.parse().ok());
            p.bounds = meta.get("bounds").cloned();
            if matches!(p.format.as_str(), "pbf" | "mvt") {
                p.problem = Some("这是矢量地图包，目前只支持栅格（png / jpg / webp）".into());
            } else {
                p.usable = true;
            }
            if stamp.is_some() {
                PACKS
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(path.to_owned(), p.clone());
            }
        }
        Err(e) => p.problem = Some(format!("无法读取：{e}")),
    }
    p
}

fn offline_dir(lib: &Library) -> PathBuf {
    lib.dir.join("maps")
}

struct LocalPacks {
    modified: Option<SystemTime>,
    scanned: Instant,
    files: Vec<PathBuf>,
    by_name: HashMap<OsString, usize>,
}

/// Cache names only. A pack may be overwritten without changing its parent directory's mtime,
/// so describe_pack still checks the selected file on every request.
fn local_packs(lib: &Library) -> Option<Arc<LocalPacks>> {
    static DIRECTORIES: LazyLock<Mutex<HashMap<PathBuf, Arc<LocalPacks>>>> = LazyLock::new(Default::default);
    let dir = offline_dir(lib);
    let modified = std::fs::metadata(&dir).ok()?.modified().ok();
    let mut cache = DIRECTORIES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(index) = cache.get(&dir) {
        // Bound staleness on filesystems with coarse or unavailable directory timestamps.
        if index.modified == modified && index.scanned.elapsed() < Duration::from_secs(5) {
            return Some(index.clone());
        }
    }
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("mbtiles")))
        .collect();
    files.sort();
    let mut by_name = HashMap::new();
    for (i, path) in files.iter().enumerate() {
        by_name
            .entry(path.file_stem().unwrap_or_default().to_owned())
            .or_insert(i);
    }
    let index = Arc::new(LocalPacks {
        modified,
        scanned: Instant::now(),
        files,
        by_name,
    });
    cache.insert(dir, index.clone());
    Some(index)
}

fn find_pack(lib: &Library, s: &MapSettings, name: &str) -> Option<Pack> {
    if let Some(index) = local_packs(lib) {
        if let Some(&i) = index.by_name.get(OsStr::new(name)) {
            return Some(describe_pack(&index.files[i], false));
        }
    }
    s.offline
        .iter()
        .map(Path::new)
        .find(|path| path.file_stem().is_some_and(|stem| stem == name))
        .map(|path| describe_pack(path, true))
}

fn offline_packs(lib: &Library, s: &MapSettings) -> Vec<Pack> {
    let local = local_packs(lib);
    let mut names = std::collections::HashSet::new();
    local
        .iter()
        .flat_map(|index| &index.files)
        .map(|path| (path.as_path(), false))
        .chain(s.offline.iter().map(|path| (Path::new(path), true)))
        .filter(|(path, _)| names.insert(path.file_stem().unwrap_or_default()))
        .map(|(path, external)| describe_pack(path, external))
        .collect()
}

// ---------- settings API ----------

fn dir_usage(dir: &Path) -> (u64, u64) {
    let mut files = 0;
    let mut bytes = 0;
    for size in file_sizes(dir) {
        files += 1;
        bytes += size;
    }
    (files, bytes)
}

/// Sizes of all files under `dir`.
pub(crate) fn file_sizes(dir: &Path) -> Vec<u64> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(e.path()),
                Ok(t) if t.is_file() => out.push(e.metadata().map(|m| m.len()).unwrap_or(0)),
                _ => {}
            }
        }
    }
    out
}

fn config_json(lib: &Library, lite: bool) -> Result<Value> {
    let s = load(lib)?;
    let packs = offline_packs(lib, &s);
    let (mut attribution, mut max_zoom, mut coord) = (String::new(), 18u8, "wgs84".to_string());
    let (mut kind, mut dark, mut problem) = ("map", false, None);
    let active_pack = s
        .source
        .strip_prefix("offline:")
        .and_then(|name| packs.iter().find(|p| p.name == name));
    if s.source.starts_with("offline:") {
        match active_pack {
            Some(p) => {
                max_zoom = p.max_zoom.unwrap_or(18).clamp(0, 22) as u8;
                coord = p.coord.to_owned();
                if let Some(preset) = PRESETS.iter().find(|preset| Some(preset.id) == p.source.as_deref()) {
                    kind = preset.kind;
                    dark = preset.dark;
                    attribution = preset.attribution.to_owned();
                }
                problem = p.problem.clone();
            }
            None => problem = Some("找不到这个离线地图包".to_string()),
        }
    } else {
        match resolve(&s) {
            Ok(src) => {
                (attribution, max_zoom, coord) = (src.attribution, src.max_zoom, src.coord);
                (kind, dark) = (src.kind, src.dark);
            }
            Err(e) => problem = Some(format!("{e:#}")),
        }
    }
    let (tiles, bytes) = if lite { (0, 0) } else { dir_usage(&tiles_dir(lib)) };
    // Shown so the user can see what "follow the system" means right now (without any password).
    let (system_proxy, system_proxy_note) = proxy::system_info();
    Ok(json!({
        "source": s.source,
        "url_template": s.url_template,
        "key": s.key,
        "proxy": s.proxy,
        "custom_coord": s.custom_coord,
        "attribution": attribution,
        "max_zoom": max_zoom,
        "coord": coord,
        "kind": kind,
        "dark": dark,
        "problem": problem,
        "tile_url": "/api/map/tiles/{z}/{x}/{y}",
        "tile_version": tile_version(&s, active_pack),
        "system_proxy": system_proxy,
        "system_proxy_note": system_proxy_note,
        "presets": PRESETS.iter().map(|p| json!({
            "id": p.id, "name": p.name, "attribution": p.attribution, "max_zoom": p.max_zoom,
            "coord": p.coord, "kind": p.kind, "dark": p.dark, "needs_key": false,
        })).collect::<Vec<_>>(),
        "offline": packs,
        "offline_dir": offline_dir(lib).display().to_string(),
        "cache": { "tiles": tiles, "bytes": bytes },
    }))
}

#[derive(Deserialize)]
struct ConfigQuery {
    lite: Option<String>,
}

async fn get_config(State(lib): State<AppState>, Query(q): Query<ConfigQuery>) -> ApiResult<Json<Value>> {
    let lite = matches!(q.lite.as_deref(), Some("1" | "true"));
    Ok(Json(blocking(move || config_json(&lib, lite)).await?))
}

#[derive(Deserialize, Default)]
struct ConfigPatch {
    source: Option<String>,
    url_template: Option<String>,
    key: Option<String>,
    proxy: Option<String>,
    custom_coord: Option<String>,
}

fn apply(mut s: MapSettings, p: &ConfigPatch) -> MapSettings {
    if let Some(v) = &p.source {
        s.source = v.trim().to_string();
    }
    if let Some(v) = &p.url_template {
        s.url_template = v.trim().to_string();
    }
    if let Some(v) = &p.key {
        if s.key != v.trim() {
            s.custom_key_epoch = s.custom_key_epoch.wrapping_add(1);
        }
        s.key = v.trim().to_string();
    }
    if let Some(v) = &p.proxy {
        s.proxy = v.trim().to_string();
    }
    if let Some(v) = &p.custom_coord {
        s.custom_coord = v.trim().to_string();
    }
    s
}

fn validate(lib: &Library, s: &MapSettings) -> Result<()> {
    match s.source.strip_prefix("offline:") {
        Some(name) => {
            let p = find_pack(lib, s, name).context("找不到这个离线地图包")?;
            if !p.usable {
                bail!("{}", p.problem.clone().unwrap_or_else(|| "这个离线包不能用".into()));
            }
        }
        None => {
            resolve(s)?;
        }
    }
    let p = s.proxy.trim();
    if !p.is_empty() && p != "direct" {
        parse_proxy(&proxy::normalize(p))?;
    }
    Ok(())
}

async fn put_config(State(lib): State<AppState>, Json(p): Json<ConfigPatch>) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let guard = SETTINGS_WRITE.lock().unwrap_or_else(|e| e.into_inner());
        let s = apply(load(&lib)?, &p);
        validate(&lib, &s)?;
        save(&lib, &s)?;
        drop(guard);
        config_json(&lib, false)
    })
    .await?;
    Ok(Json(v))
}

/// Fetch one tile with the saved (or the given, unsaved) settings, bypassing cache and breaker.
async fn test(State(lib): State<AppState>, body: axum::body::Bytes) -> ApiResult<Json<Value>> {
    let patch: ConfigPatch = if body.iter().all(u8::is_ascii_whitespace) {
        ConfigPatch::default()
    } else {
        serde_json::from_slice(&body)?
    };
    let v = blocking(move || {
        let s = apply(load(&lib)?, &patch);
        let t = Instant::now();
        // A tile every source has: zoom 4 over East Asia.
        let r = (|| -> Result<usize> {
            if let Some(name) = s.source.strip_prefix("offline:") {
                let p = find_pack(&lib, &s, name).context("找不到这个离线地图包")?;
                if !p.usable {
                    bail!("{}", p.problem.clone().unwrap_or_default());
                }
                return Ok(0);
            }
            let src = resolve(&s)?;
            Ok(download(&src, &s, 4, 13, 6)?.len())
        })();
        let ms = t.elapsed().as_millis() as u64;
        Ok(match r {
            Ok(bytes) => {
                reset_breaker();
                json!({ "ok": true, "ms": ms, "bytes": bytes, "error": Value::Null })
            }
            Err(e) => json!({ "ok": false, "ms": ms, "bytes": 0, "error": format!("{e:#}") }),
        })
    })
    .await?;
    Ok(Json(v))
}

pub(crate) fn clear_tile_cache(lib: &Library) -> Result<(u64, u64)> {
    let _guard = SETTINGS_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tiles_dir(lib);
    let usage = dir_usage(&dir);
    let mut s = load(lib)?;
    s.cache_epoch = s.cache_epoch.wrapping_add(1);
    save(lib, &s)?;
    if dir.is_dir() {
        std::fs::remove_dir_all(dir)?;
    }
    Ok(usage)
}

async fn clear_cache(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    let (tiles, bytes) = blocking(move || clear_tile_cache(&lib)).await?;
    Ok(Json(json!({ "removed_tiles": tiles, "removed_bytes": bytes })))
}

async fn list_offline(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let s = load(&lib)?;
        Ok(json!({ "packs": offline_packs(&lib, &s), "dir": offline_dir(&lib).display().to_string() }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct AddOffline {
    path: String,
}

/// Register an MBTiles file where it is (it is only ever read).
async fn add_offline(State(lib): State<AppState>, Json(b): Json<AddOffline>) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let path = PathBuf::from(b.path.trim().trim_matches('"'));
        if !path.is_file() {
            bail!("找不到这个文件：{}", path.display());
        }
        let pack = describe_pack(&path, true);
        if !pack.usable {
            bail!("{}", pack.problem.unwrap_or_else(|| "这个文件不能用作离线地图".into()));
        }
        let _guard = SETTINGS_WRITE.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = load(&lib)?;
        let p = path.display().to_string();
        if !s.offline.contains(&p) {
            s.offline.push(p);
        }
        save(&lib, &s)?;
        Ok(json!({ "pack": pack }))
    })
    .await?;
    Ok(Json(v))
}

async fn remove_offline(State(lib): State<AppState>, UrlPath(name): UrlPath<String>) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let _guard = SETTINGS_WRITE.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = load(&lib)?;
        let before = s.offline.len();
        s.offline.retain(|p| {
            Path::new(p)
                .file_stem()
                .map(|n| n.to_string_lossy() != name.as_str())
                .unwrap_or(true)
        });
        if s.source == format!("offline:{name}") {
            s.source = "osm".into();
        }
        save(&lib, &s)?;
        // Files are never deleted here; a pack in the maps folder stays listed until it is moved away.
        Ok(json!({ "removed": before - s.offline.len() }))
    })
    .await?;
    Ok(Json(v))
}

// ---------- WGS-84 -> GCJ-02 (maps made in mainland China are shifted) ----------

fn out_of_china(lat: f64, lon: f64) -> bool {
    !(72.004..=137.8347).contains(&lon) || !(0.8293..=55.8271).contains(&lat)
}

pub fn wgs_to_gcj(lat: f64, lon: f64) -> (f64, f64) {
    if out_of_china(lat, lon) {
        return (lat, lon);
    }
    use std::f64::consts::PI;
    const A: f64 = 6378245.0;
    const EE: f64 = 0.006_693_421_622_965_943;
    let (x, y) = (lon - 105.0, lat - 35.0);
    let mut d_lat = -100.0 + 2.0 * x + 3.0 * y + 0.2 * y * y + 0.1 * x * y + 0.2 * x.abs().sqrt();
    d_lat += (20.0 * (6.0 * x * PI).sin() + 20.0 * (2.0 * x * PI).sin()) * 2.0 / 3.0;
    d_lat += (20.0 * (y * PI).sin() + 40.0 * (y / 3.0 * PI).sin()) * 2.0 / 3.0;
    d_lat += (160.0 * (y / 12.0 * PI).sin() + 320.0 * (y * PI / 30.0).sin()) * 2.0 / 3.0;
    let mut d_lon = 300.0 + x + 2.0 * y + 0.1 * x * x + 0.1 * x * y + 0.1 * x.abs().sqrt();
    d_lon += (20.0 * (6.0 * x * PI).sin() + 20.0 * (2.0 * x * PI).sin()) * 2.0 / 3.0;
    d_lon += (20.0 * (x * PI).sin() + 40.0 * (x / 3.0 * PI).sin()) * 2.0 / 3.0;
    d_lon += (150.0 * (x / 12.0 * PI).sin() + 300.0 * (x / 30.0 * PI).sin()) * 2.0 / 3.0;
    let rad_lat = lat / 180.0 * PI;
    let magic = 1.0 - EE * rad_lat.sin().powi(2);
    let sqrt_magic = magic.sqrt();
    let d_lat = (d_lat * 180.0) / ((A * (1.0 - EE)) / (magic * sqrt_magic) * PI);
    let d_lon = (d_lon * 180.0) / (A / sqrt_magic * rad_lat.cos() * PI);
    (lat + d_lat, lon + d_lon)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use tower::ServiceExt;

    fn sample_pack(lib: &Library, name: &str, metadata: &[(&str, &str)]) -> PathBuf {
        let dir = offline_dir(lib);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{name}.mbtiles"));
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(
            "CREATE TABLE metadata (name TEXT, value TEXT);
             CREATE TABLE tiles (zoom_level INTEGER, tile_column INTEGER, tile_row INTEGER, tile_data BLOB);
             INSERT INTO tiles VALUES (2, 1, 0, X'89504E4700'), (2, 1, 3, X'89504E4703');",
        )
        .unwrap();
        for &(k, v) in metadata {
            c.execute("INSERT INTO metadata VALUES (?1, ?2)", [k, v]).unwrap();
        }
        path
    }

    #[test]
    fn local_pack_index_reuses_names_and_refreshes_on_add_and_remove() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(dir.path()).unwrap();
        let external = dir.path().join("shared.mbtiles");
        std::fs::rename(sample_pack(&lib, "shared", &[]), &external).unwrap();
        let s = MapSettings {
            source: "offline:shared".into(),
            offline: vec![external.display().to_string()],
            ..Default::default()
        };
        let selected = || find_pack(&lib, &s, "shared").unwrap();
        assert!(selected().external);
        let empty = local_packs(&lib).unwrap();
        let local = offline_dir(&lib).join("shared.MbTiLeS");
        std::thread::sleep(Duration::from_millis(20));
        std::fs::copy(&external, &local).unwrap();
        let pack = selected();
        assert!(pack.usable && !pack.external);
        let index = local_packs(&lib).unwrap();
        assert!(!Arc::ptr_eq(&empty, &index));
        let listed = offline_packs(&lib, &s);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].path, pack.path);
        assert!(Arc::ptr_eq(&index, &local_packs(&lib).unwrap()));

        std::thread::sleep(Duration::from_millis(20));
        std::fs::remove_file(&local).unwrap();
        assert!(selected().external);
        assert!(offline_packs(&lib, &s)[0].external);
    }

    #[tokio::test]
    async fn pack_grid_and_version_are_checked_by_the_tile_route() {
        let dir = tempfile::tempdir().unwrap();
        let lib = std::sync::Arc::new(Library::open(dir.path()).unwrap());
        let file = sample_pack(&lib, "local", &[("scheme", "XYZ"), ("coord", "GCJ-02")]);
        let s = MapSettings {
            source: "offline:local".into(),
            ..Default::default()
        };
        save(&lib, &s).unwrap();
        let app = router().with_state(lib.clone());
        let get = |uri: String| app.clone().oneshot(Request::get(uri).body(Body::empty()).unwrap());
        let cfg = config_json(&lib, true).unwrap();
        assert_eq!(cfg["coord"], "gcj02");
        assert_eq!(cfg["offline"][0]["scheme"], "xyz");
        let version = cfg["tile_version"].as_str().unwrap();
        let url = format!("/api/map/tiles/2/1/0.png?s=offline%3Alocal&v={version}");
        let resp = get(url.clone()).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(to_bytes(resp.into_body(), 16).await.unwrap()[4], 0);
        for suffix in ["", "?s=offline%3Alocal&v=0"] {
            let resp = get(format!("/api/map/tiles/2/1/0{suffix}")).await.unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
        }
        let c = rusqlite::Connection::open(&file).unwrap();
        c.execute("DELETE FROM metadata", []).unwrap();
        drop(c);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_500_000_000))
            .unwrap();
        let current = config_json(&lib, true).unwrap();
        assert_ne!(cfg["tile_version"], current["tile_version"]);
        assert_eq!(current["coord"], "wgs84");
        assert_eq!(current["offline"][0]["scheme"], "tms");
        for stale in [url, "/api/map/tiles/2/1/0?s=osm&v=0".into()] {
            let resp = get(stale).await.unwrap();
            assert_eq!(resp.status(), StatusCode::CONFLICT);
            assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
        }
        let resp = get("/api/map/tiles/2/1/0".into()).await.unwrap();
        assert_eq!(to_bytes(resp.into_body(), 16).await.unwrap()[4], 3);
    }

    #[test]
    fn fallback_requires_matching_style_and_coordinates() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(dir.path()).unwrap();
        let s = load(&lib).unwrap();
        let src = resolve(&s).unwrap();
        sample_pack(&lib, "unknown", &[]);
        sample_pack(&lib, "other", &[("source", "esri-imagery")]);
        sample_pack(&lib, "offset", &[("alight_source", "osm"), ("coord", "gcj02")]);
        assert!(fallback_tile(&lib, &s, &src, 2, 1, 0).is_none());
        sample_pack(&lib, "matching", &[("source", "osm")]);
        let tile = fallback_tile(&lib, &s, &src, 2, 1, 0).unwrap();
        assert_eq!(image_response(tile, false).headers()[header::CACHE_CONTROL], "no-store");
    }

    #[tokio::test]
    async fn versions_survive_restarts_and_change_on_each_cache_clear() {
        let dir = tempfile::tempdir().unwrap();
        let lib = std::sync::Arc::new(Library::open(dir.path()).unwrap());
        let mut s = MapSettings {
            source: "custom".into(),
            url_template: "https://a.example/{z}/{x}/{y}?key={key}".into(),
            key: "sensitive-value".into(),
            ..Default::default()
        };
        let original = tile_version(&s, None);
        assert!(!original.contains(&s.key));
        s.custom_coord = "gcj02".into();
        let shifted = tile_version(&s, None);
        assert_ne!(original, shifted);
        s.url_template = "https://b.example/{z}/{x}/{y}".into();
        assert_ne!(shifted, tile_version(&s, None));
        save(&lib, &s).unwrap();
        let app = router().merge(crate::media::router()).with_state(lib.clone());
        for url in ["/api/map/cache/clear", "/api/cache/clear"] {
            std::fs::create_dir_all(tiles_dir(&lib)).unwrap();
            std::fs::write(tiles_dir(&lib).join("1.tile"), b"png").unwrap();
            let before = config_json(&lib, false).unwrap();
            assert_eq!(before["cache"]["tiles"], 1);
            let request = Request::get("/api/map/config?lite=1").body(Body::empty()).unwrap();
            let r = app.clone().oneshot(request).await.unwrap();
            let lite: Value = serde_json::from_slice(&to_bytes(r.into_body(), 65536).await.unwrap()).unwrap();
            assert_eq!(lite["cache"], json!({"tiles": 0, "bytes": 0}));
            assert_eq!(lite["tile_version"], before["tile_version"]);
            let req = Request::post(url)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"kinds":["tiles"]}"#))
                .unwrap();
            assert_eq!(app.clone().oneshot(req).await.unwrap().status(), StatusCode::OK);
            let after = config_json(&lib, false).unwrap();
            assert_ne!(after["tile_version"], before["tile_version"]);
            assert_eq!(after["cache"]["tiles"], 0);
            let reopened = Library::open(dir.path()).unwrap();
            assert_eq!(
                config_json(&reopened, true).unwrap()["tile_version"],
                after["tile_version"]
            );
        }
    }

    #[test]
    fn urls_and_presets() {
        let s = MapSettings {
            source: "amap".into(),
            ..Default::default()
        };
        let src = resolve(&s).unwrap();
        assert_eq!(src.coord, "gcj02");
        let u = tile_url(&src, "", 4, 13, 6);
        assert!(u.contains("x=13&y=6&z=4") && u.contains("webrd0"), "{u}");
        assert!(!u.contains('{'), "{u}");

        let custom = MapSettings {
            source: "custom".into(),
            url_template: "https://{s}.example.com/{z}/{x}/{-y}.png?k={key}".into(),
            ..Default::default()
        };
        let src = resolve(&custom).unwrap();
        assert_eq!(tile_url(&src, "K", 2, 1, 0), "https://b.example.com/2/1/3.png?k=K");
        assert!(resolve(&MapSettings {
            source: "custom".into(),
            url_template: "ftp://x/{z}/{x}/{y}".into(),
            ..Default::default()
        })
        .is_err());
        assert!(resolve(&MapSettings {
            source: "nope".into(),
            ..Default::default()
        })
        .is_err());
    }

    #[test]
    fn gcj_offset() {
        // Tiananmen: the published GCJ-02 position is about 39.9087, 116.3975 for WGS 39.9073, 116.3912.
        let (lat, lon) = wgs_to_gcj(39.9073, 116.3912);
        assert!(
            (lat - 39.9087).abs() < 3e-4 && (lon - 116.3975).abs() < 3e-4,
            "{lat} {lon}"
        );
        // Outside China nothing moves.
        assert_eq!(wgs_to_gcj(48.8584, 2.2945), (48.8584, 2.2945));
    }

    #[test]
    fn sniffs_images() {
        assert_eq!(image_type(&[0x89, b'P', b'N', b'G', 0, 0]), Some("image/png"));
        assert_eq!(image_type(&[0xFF, 0xD8, 0xFF]), Some("image/jpeg"));
        assert_eq!(image_type(b"<html>blocked</html>"), None);
    }
}
