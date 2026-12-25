//! Video playback for formats the browser cannot decode, plus the settings and diagnostics
//! around decoding (FFmpeg / ExifTool, hardware encoders, caches).
//!
//! A transcode is written into the library cache while it is being sent, so the first viewer
//! can start watching right away and every later play is an ordinary, seekable file.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use alight_core::playback::{self, Lenses, MediaSettings, Mode, Probe};
use alight_core::tools::{self, FfmpegInfo};
use alight_core::Library;
use anyhow::{bail, Context, Result};
use axum::body::{Body, Bytes};
use axum::extract::{Path as UrlPath, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::OptionalExtension;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::AsyncReadExt;
use tokio::sync::watch;
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::{blocking, ApiResult, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/files/{id}/stream", get(stream))
        .route("/api/files/{id}/stream/status", get(stream_status))
        .route(
            "/api/settings/media",
            get(get_settings).put(put_settings).post(put_settings),
        )
        .route("/api/tools", get(tools_info))
        .route("/api/thumbs/retry", post(retry_thumbs))
        .route("/api/thumbs/rebuild", post(rebuild_thumbs))
        .route("/api/assets/{id}/thumb/retry", post(retry_one_thumb))
        .route("/api/cache", get(cache_info))
        .route("/api/cache/clear", post(cache_clear))
}

// ---------- transcode jobs ----------

#[derive(Clone, Default)]
struct JobState {
    /// Bytes of the growing file that are safe to send.
    written: u64,
    finished: bool,
    error: Option<String>,
    /// Position FFmpeg has reached in the source, in microseconds.
    out_us: u64,
    encoder: String,
}

struct Job {
    /// The fragmented MP4 being written.
    part: PathBuf,
    duration_s: Option<f64>,
    state: watch::Sender<JobState>,
}

static JOBS: LazyLock<Mutex<HashMap<String, Arc<Job>>>> = LazyLock::new(Default::default);
/// Recent failures, so a player that retries in a loop does not start FFmpeg again and again.
static FAILED: LazyLock<Mutex<HashMap<String, (Instant, String)>>> = LazyLock::new(Default::default);
/// Transcodes running at once; further ones wait.
static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where the finished files of one source file live: (remuxed copy, re-encoded).
struct Targets {
    input: PathBuf,
    ext: String,
    copy: PathBuf,
    h264: PathBuf,
    /// Both lenses of a 360° video side by side.
    lenses: PathBuf,
    settings: MediaSettings,
}

fn targets(lib: &Library, file_id: i64) -> Result<Targets> {
    let c = lib.conn()?;
    let (size, mtime, ext, cloud): (i64, String, String, i64) = c
        .query_row(
            "SELECT size, mtime, ext, cloud FROM file WHERE id = ?1",
            [file_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .context("没有这个文件")?;
    if cloud != 0 {
        bail!("文件只在云端，没有下载到本机");
    }
    let input = lib.file_path(&c, file_id)?.context("硬盘未连接")?;
    let settings = MediaSettings::load(&c)?;
    // Size and time are part of the name, so a changed source gets a new transcode.
    let stamp: String = mtime.chars().filter(char::is_ascii_digit).collect();
    let dir = lib
        .cache_dir
        .join("video")
        .join(format!("{:02x}", file_id.rem_euclid(256)));
    let stem = format!("{file_id}-{size}-{stamp}");
    Ok(Targets {
        input,
        ext: ext.to_lowercase(),
        copy: dir.join(format!("{stem}-copy.mp4")),
        h264: dir.join(format!("{stem}-h264-{}.mp4", settings.max_height)),
        lenses: dir.join(format!("{stem}-lenses.mp4")),
        settings,
    })
}

/// The file with the other lens: VID_..._00_001.insv and VID_..._10_001.insv of the same shot.
fn other_lens(lib: &Library, file_id: i64) -> Result<Option<PathBuf>> {
    let c = lib.conn()?;
    let id: Option<i64> = c
        .query_row(
            "SELECT o.id FROM file f JOIN file o ON o.asset_id = f.asset_id AND o.id != f.id AND o.dir_rel = f.dir_rel
             WHERE f.id = ?1 AND o.state = 'present' AND o.cloud = 0 AND o.media_class = f.media_class
             ORDER BY o.name LIMIT 1",
            [file_id],
            |r| r.get(0),
        )
        .optional()?;
    match id {
        Some(id) => lib.file_path(&c, id),
        None => Ok(None),
    }
}

/// Where the lenses of this video are, or None when one picture already holds everything.
fn lenses_of(lib: &Library, file_id: i64, probe: &Probe) -> Result<Option<Lenses>> {
    let Some(v) = &probe.video else { return Ok(None) };
    if v.width > v.height * 3 / 2 {
        return Ok(None);
    }
    if probe
        .video2
        .as_ref()
        .is_some_and(|b| (b.width, b.height) == (v.width, v.height))
    {
        return Ok(Some(Lenses::Tracks));
    }
    Ok(other_lens(lib, file_id)?.map(Lenses::File))
}

fn key_of(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

enum Plan {
    /// A finished file in the cache.
    Serve(PathBuf),
    /// The browser can play the original.
    Direct,
    /// A transcode that is (now) running.
    Tail(Arc<Job>),
}

/// `pano`: a 360° video, whose two lenses are wanted in one picture.
fn plan(lib: &Library, file_id: i64, force: bool, pano: bool) -> Result<Plan> {
    let t = targets(lib, file_id)?;
    if pano {
        if t.lenses.is_file() {
            return Ok(Plan::Serve(t.lenses));
        }
        if let Some(j) = lock(&JOBS).get(&key_of(&t.lenses)) {
            return Ok(Plan::Tail(j.clone()));
        }
        let probe = playback::probe(&t.input)?;
        if let Some(l) = lenses_of(lib, file_id, &probe)? {
            let out = t.lenses.clone();
            return start(t, probe, Mode::Transcode, out, Some(l));
        }
    }
    if !force && t.copy.is_file() {
        return Ok(Plan::Serve(t.copy));
    }
    if t.h264.is_file() {
        return Ok(Plan::Serve(t.h264));
    }
    {
        let jobs = lock(&JOBS);
        let running = jobs
            .get(&key_of(&t.h264))
            .or_else(|| if force { None } else { jobs.get(&key_of(&t.copy)) });
        if let Some(j) = running {
            return Ok(Plan::Tail(j.clone()));
        }
    }
    let probe = playback::probe(&t.input)?;
    let mode = playback::choose_mode(&t.ext, &probe, force);
    let final_path = match mode {
        Mode::Direct => return Ok(Plan::Direct),
        Mode::Remux => t.copy.clone(),
        Mode::Transcode => t.h264.clone(),
    };
    start(t, probe, mode, final_path, None)
}

fn start(t: Targets, probe: Probe, mode: Mode, final_path: PathBuf, lenses: Option<Lenses>) -> Result<Plan> {
    let key = key_of(&final_path);
    if let Some((at, why)) = lock(&FAILED).get(&key) {
        if at.elapsed() < Duration::from_secs(30) {
            bail!("{why}");
        }
    }
    let info = tools::ffmpeg_info().context("没有找到 FFmpeg，无法转码视频")?;
    let encoders = playback::encoder_candidates(&t.settings.video_encoder, &info, &tools::encoder_works);
    let mut attempts: Vec<(Mode, String)> = Vec::new();
    if mode == Mode::Remux {
        attempts.push((Mode::Remux, String::new()));
    }
    attempts.extend(encoders.into_iter().map(|e| (Mode::Transcode, e)));
    if attempts.is_empty() {
        bail!("这个 FFmpeg 里没有可用的 H.264 编码器");
    }

    let mut jobs = lock(&JOBS);
    if let Some(j) = jobs.get(&key) {
        return Ok(Plan::Tail(j.clone()));
    }
    let dir = final_path.parent().context("bad cache path")?;
    std::fs::create_dir_all(dir)?;
    let part = dir.join(format!("{key}.part"));
    std::fs::File::create(&part)?;
    let job = Arc::new(Job {
        part,
        duration_s: probe.duration_s,
        state: watch::Sender::new(JobState::default()),
    });
    jobs.insert(key.clone(), job.clone());
    drop(jobs);

    let run = Run {
        job: job.clone(),
        key,
        input: t.input,
        lenses,
        probe,
        attempts,
        settings: t.settings,
        info,
        final_path,
    };
    tokio::spawn(async move {
        let _slot = SLOTS.acquire().await;
        let _ = tokio::task::spawn_blocking(move || run.go()).await;
    });
    Ok(Plan::Tail(job))
}

struct Run {
    job: Arc<Job>,
    key: String,
    input: PathBuf,
    lenses: Option<Lenses>,
    probe: Probe,
    attempts: Vec<(Mode, String)>,
    settings: MediaSettings,
    info: FfmpegInfo,
    final_path: PathBuf,
}

impl Run {
    fn go(self) {
        let result = self.transcode().and_then(|()| self.finish());
        let part = self.job.part.clone();
        match result {
            Ok(()) => self.job.state.send_modify(|s| s.finished = true),
            Err(e) => {
                let why = format!("{e:#}");
                tracing::warn!("transcode of {} failed: {why}", self.input.display());
                lock(&FAILED).insert(self.key.clone(), (Instant::now(), why.clone()));
                self.job.state.send_modify(|s| {
                    s.error = Some(why);
                    s.finished = true;
                });
            }
        }
        lock(&JOBS).remove(&self.key);
        // Viewers that are still reading keep their open handle.
        let _ = std::fs::remove_file(part);
    }

    fn transcode(&self) -> Result<()> {
        let exe = tools::ffmpeg().context("没有找到 FFmpeg")?;
        let mut last = String::from("FFmpeg 没有输出");
        for (mode, encoder) in &self.attempts {
            let mut out = std::fs::File::create(&self.job.part)?;
            self.job.state.send_modify(|s| {
                s.encoder = if *mode == Mode::Remux {
                    "copy".into()
                } else {
                    encoder.clone()
                };
                s.out_us = 0;
            });
            let (hw, size) = (self.settings.hw_decode, self.settings.max_height);
            let args = match &self.lenses {
                Some(l) => playback::lenses_args(&self.input, l, &self.probe, encoder, hw, &self.info),
                None => playback::stream_args(&self.input, &self.probe, *mode, encoder, hw, size, &self.info),
            };
            let mut child = tools::quiet_command(&exe)
                .args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .with_context(|| format!("无法启动 {}", exe.display()))?;
            let stderr = child.stderr.take().context("no stderr")?;
            let job = self.job.clone();
            let errors = std::thread::spawn(move || {
                let mut tail: Vec<String> = Vec::new();
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    if let Some(v) = line.strip_prefix("out_time_us=") {
                        if let Ok(us) = v.trim().parse::<u64>() {
                            job.state.send_modify(|s| s.out_us = us);
                        }
                    } else if !is_progress_line(&line) && !line.trim().is_empty() {
                        tail.push(line.trim().chars().take(200).collect());
                        if tail.len() > 4 {
                            tail.remove(0);
                        }
                    }
                }
                tail
            });
            let mut stdout = child.stdout.take().context("no stdout")?;
            let mut buf = vec![0u8; 256 * 1024];
            let mut written = 0u64;
            let copied: std::io::Result<()> = (|| loop {
                let n = stdout.read(&mut buf)?;
                if n == 0 {
                    return Ok(());
                }
                out.write_all(&buf[..n])?;
                written += n as u64;
                self.job.state.send_modify(|s| s.written = written);
            })();
            if copied.is_err() {
                let _ = child.kill();
            }
            let status = child.wait()?;
            let tail = errors.join().unwrap_or_default();
            copied.context("写入缓存失败（磁盘满了？）")?;
            if status.success() && written > 0 {
                return Ok(());
            }
            last = tail.last().cloned().unwrap_or_else(|| "FFmpeg 没有输出".into());
            tracing::info!(
                "ffmpeg ({}) failed for {}: {last}",
                self.job.state.borrow().encoder,
                self.input.display()
            );
            if written > 0 {
                // Viewers already received part of this attempt; another encoder cannot continue it.
                break;
            }
        }
        bail!("转码失败：{last}")
    }

    /// Repack the finished fragments into an ordinary MP4 that players can seek in.
    fn finish(&self) -> Result<()> {
        let exe = tools::ffmpeg().context("没有找到 FFmpeg")?;
        let tmp = self.final_path.with_extension("tmp.mp4");
        let ok = tools::quiet_command(&exe)
            .args(playback::faststart_args(&self.job.part, &tmp))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
            && std::fs::metadata(&tmp).map(|m| m.len() > 0).unwrap_or(false);
        if ok {
            std::fs::rename(&tmp, &self.final_path)?;
        } else {
            // Still a complete, playable file; only seeking is clumsy.
            let _ = std::fs::remove_file(&tmp);
            std::fs::copy(&self.job.part, &self.final_path)?;
        }
        Ok(())
    }
}

fn is_progress_line(line: &str) -> bool {
    const KEYS: &[&str] = &[
        "frame=",
        "fps=",
        "stream_",
        "bitrate=",
        "total_size=",
        "out_time_ms=",
        "out_time=",
        "dup_frames=",
        "drop_frames=",
        "speed=",
        "progress=",
    ];
    KEYS.iter().any(|k| line.starts_with(k))
}

/// Send the growing file: everything written so far, then more as it arrives.
fn tail_body(job: Arc<Job>, file: tokio::fs::File) -> Body {
    let rx = job.state.subscribe();
    let stream = futures_util::stream::unfold(
        (file, 0u64, rx, false),
        |(mut file, mut pos, mut rx, done)| async move {
            if done {
                return None;
            }
            loop {
                let st = rx.borrow_and_update().clone();
                if pos < st.written {
                    let want = ((st.written - pos) as usize).min(256 * 1024);
                    let mut buf = vec![0u8; want];
                    return match file.read(&mut buf).await {
                        Ok(0) => {
                            tokio::time::sleep(Duration::from_millis(20)).await;
                            continue;
                        }
                        Ok(n) => {
                            buf.truncate(n);
                            pos += n as u64;
                            Some((Ok(Bytes::from(buf)), (file, pos, rx, false)))
                        }
                        Err(e) => Some((Err(e), (file, pos, rx, true))),
                    };
                }
                if let Some(e) = st.error {
                    return Some((Err(std::io::Error::other(e)), (file, pos, rx, true)));
                }
                if st.finished || rx.changed().await.is_err() {
                    return None;
                }
            }
        },
    );
    Body::from_stream(stream)
}

#[derive(Deserialize)]
struct StreamParams {
    force: Option<String>,
    start: Option<String>,
    pano: Option<String>,
}

fn flag(v: &Option<String>) -> bool {
    matches!(v.as_deref(), Some("1" | "true"))
}

async fn stream(
    State(lib): State<AppState>,
    UrlPath(id): UrlPath<i64>,
    Query(q): Query<StreamParams>,
    req: Request,
) -> ApiResult<Response> {
    let (force, pano) = (flag(&q.force), flag(&q.pano));
    // The job may finish between looking it up and opening its file: look again.
    for _ in 0..3 {
        let l = lib.clone();
        match blocking(move || plan(&l, id, force, pano)).await? {
            Plan::Direct => {
                return Ok((
                    StatusCode::TEMPORARY_REDIRECT,
                    [(header::LOCATION, format!("/api/files/{id}/content"))],
                )
                    .into_response())
            }
            Plan::Serve(path) => {
                let mut resp = ServeFile::new(path).oneshot(req).await?.map(Body::new);
                resp.headers_mut()
                    .insert(header::CACHE_CONTROL, "private, max-age=3600".parse().unwrap());
                return Ok(resp);
            }
            Plan::Tail(job) => {
                if let Ok(file) = tokio::fs::File::open(&job.part).await {
                    return Ok((
                        [
                            (header::CONTENT_TYPE, "video/mp4"),
                            (header::CACHE_CONTROL, "no-store"),
                            (header::ACCEPT_RANGES, "none"),
                        ],
                        tail_body(job, file),
                    )
                        .into_response());
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
    Ok((StatusCode::SERVICE_UNAVAILABLE, "转码文件暂时打不开，请重试").into_response())
}

/// `?start=1` begins the transcode without a player attached (for browsers that need the
/// finished file, such as Safari).
async fn stream_status(
    State(lib): State<AppState>,
    UrlPath(id): UrlPath<i64>,
    Query(q): Query<StreamParams>,
) -> ApiResult<Json<Value>> {
    let (force, start, pano) = (flag(&q.force), flag(&q.start), flag(&q.pano));
    let v = blocking(move || {
        let job_json = |j: &Job| {
            let st = j.state.borrow().clone();
            let progress = j
                .duration_s
                .filter(|d| *d > 0.0)
                .map(|d| (st.out_us as f64 / 1e6 / d).clamp(0.0, 1.0));
            json!({ "state": "running", "progress": progress, "encoder": st.encoder, "error": Value::Null })
        };
        if start {
            return Ok(match plan(&lib, id, force, pano) {
                Ok(Plan::Serve(_)) => json!({ "state": "ready", "progress": 1.0, "error": Value::Null }),
                Ok(Plan::Direct) => json!({ "state": "direct", "progress": 1.0, "error": Value::Null }),
                Ok(Plan::Tail(j)) => job_json(&j),
                Err(e) => json!({ "state": "failed", "progress": Value::Null, "error": format!("{e:#}") }),
            });
        }
        let t = targets(&lib, id)?;
        if pano {
            if t.lenses.is_file() {
                return Ok(json!({ "state": "ready", "progress": 1.0, "error": Value::Null }));
            }
            let key = key_of(&t.lenses);
            if let Some(j) = lock(&JOBS).get(&key).cloned() {
                return Ok(job_json(&j));
            }
            if let Some(why) = lock(&FAILED).get(&key).map(|f| f.1.clone()) {
                return Ok(json!({ "state": "failed", "progress": Value::Null, "error": why }));
            }
        }
        if (!force && t.copy.is_file()) || t.h264.is_file() {
            return Ok(json!({ "state": "ready", "progress": 1.0, "error": Value::Null }));
        }
        let keys = [key_of(&t.h264), key_of(&t.copy)];
        if let Some(j) = keys.iter().find_map(|k| lock(&JOBS).get(k).cloned()) {
            return Ok(job_json(&j));
        }
        if let Some(why) = keys.iter().find_map(|k| lock(&FAILED).get(k).map(|f| f.1.clone())) {
            return Ok(json!({ "state": "failed", "progress": Value::Null, "error": why }));
        }
        Ok(json!({ "state": "none", "progress": Value::Null, "error": Value::Null }))
    })
    .await?;
    Ok(Json(v))
}

// ---------- settings and diagnostics ----------

fn settings_json(lib: &Library) -> Result<Value> {
    let s = MediaSettings::load(&lib.conn()?)?;
    Ok(serde_json::to_value(s)?)
}

async fn get_settings(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(blocking(move || settings_json(&lib)).await?))
}

async fn put_settings(State(lib): State<AppState>, Json(patch): Json<Value>) -> ApiResult<Json<Value>> {
    let l = lib.clone();
    let v = blocking(move || {
        let lib = l;
        let c = lib.conn()?;
        // Merge, so a client can send only what it changed.
        let mut cur = serde_json::to_value(MediaSettings::load(&c)?)?;
        if let (Some(cur), Some(patch)) = (cur.as_object_mut(), patch.as_object()) {
            for (k, v) in patch {
                if cur.contains_key(k) {
                    cur.insert(k.clone(), v.clone());
                }
            }
        }
        let s: MediaSettings = serde_json::from_value(cur).context("设置格式不对")?;
        for (name, p) in [("FFmpeg", &s.ffmpeg_path), ("ExifTool", &s.exiftool_path)] {
            let p = p.trim().trim_matches('"');
            if !p.is_empty() && !Path::new(p).exists() {
                bail!("{name} 路径不存在：{p}");
            }
        }
        s.save(&c)?;
        settings_json(&lib)
    })
    .await?;
    // Another FFmpeg may have been chosen.
    after_decoder_change(lib).await?;
    Ok(Json(v))
}

/// Call after FFmpeg may have changed (another path, "detect again"): pictures whose result
/// depends on the FFmpeg version, and earlier failures, are made again in the background.
async fn after_decoder_change(lib: AppState) -> ApiResult<()> {
    let l = lib.clone();
    let marked = blocking(move || l.decoder_check()).await?;
    if marked > 0 {
        crate::spawn_thumbnails(lib);
    }
    Ok(())
}

#[derive(Deserialize)]
struct ToolsParams {
    refresh: Option<String>,
}

/// What decoding tools were found, what they can do, and what is wrong in plain words.
pub(crate) fn tools_json(lib: &Library, refresh: bool) -> Result<Value> {
    if refresh {
        tools::refresh();
    }
    let settings = MediaSettings::load(&lib.conn()?)?;
    let mut problems: Vec<String> = Vec::new();
    let exiftool = tools::exiftool();
    if exiftool.is_none() {
        problems.push(
            "没有找到 ExifTool：读不到拍摄时间、地点和相机信息。安装命令：winget install OliverBetz.ExifTool，装好后点“重新检测”。"
                .into(),
        );
    }
    let info = tools::ffmpeg_info();
    let mut ffmpeg = Value::Null;
    match &info {
        None => problems.push(
            "没有找到 FFmpeg：HEIC、AVIF、JXL 和所有视频都没有缩略图，也不能转码。安装命令：winget install Gyan.FFmpeg，装好后点“重新检测”。"
                .into(),
        ),
        Some(i) => {
            if !i.heif_tiles {
                problems.push(format!(
                    "FFmpeg 版本（{}）太旧，读不了 iPhone 的 HEIC 照片，请升级到 7.1 或更新：winget upgrade Gyan.FFmpeg",
                    i.version
                ));
            }
            let candidates = playback::encoder_candidates(&settings.video_encoder, i, &tools::encoder_works);
            let hardware: Vec<Value> = ["h264_nvenc", "h264_qsv", "h264_amf"]
                .iter()
                .filter(|e| i.encoders.iter().any(|x| x == *e))
                .map(|e| json!({ "name": e, "works": tools::encoder_works(e) }))
                .collect();
            if candidates.is_empty() {
                problems.push("这个 FFmpeg 里没有 H.264 编码器，浏览器播不了的视频无法转码。".into());
            }
            if let Some(want) = match settings.video_encoder.as_str() {
                "nvenc" => Some("h264_nvenc"),
                "qsv" => Some("h264_qsv"),
                "amf" => Some("h264_amf"),
                _ => None,
            } {
                if candidates.first().map(String::as_str) != Some(want) {
                    problems.push(format!("设置里选的硬件编码（{want}）在这台机器上用不了，转码会改用软件编码。"));
                }
            }
            ffmpeg = json!({
                "path": i.path, "version": i.version, "heif_tiles": i.heif_tiles,
                "hwaccels": i.hwaccels, "encoders": i.encoders, "filters": i.filters,
                "hardware_encoders": hardware,
                "encoder_in_use": candidates.first(),
                "hdr_tonemap": i.filters.iter().any(|f| f == "zscale") && i.filters.iter().any(|f| f == "tonemap"),
            });
        }
    }
    let failures: Vec<Value> = lib
        .thumb_failures()?
        .into_iter()
        .map(|(reason, count, example)| json!({ "reason": reason, "count": count, "example_asset": example }))
        .collect();
    Ok(json!({
        "exiftool": exiftool.map(|p| json!({ "path": p.display().to_string(), "version": tools::exiftool_version() })),
        "ffmpeg": ffmpeg,
        "problems": problems,
        "thumb_failures": failures,
    }))
}

async fn tools_info(State(lib): State<AppState>, Query(q): Query<ToolsParams>) -> ApiResult<Json<Value>> {
    let refresh = flag(&q.refresh);
    let l = lib.clone();
    let v = blocking(move || tools_json(&l, refresh)).await?;
    if refresh {
        // "Detect again" after installing or upgrading FFmpeg.
        after_decoder_change(lib).await?;
    }
    Ok(Json(v))
}

/// Give failed thumbnails another try in the background.
async fn retry_thumbs(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    let l = lib.clone();
    let reset = blocking(move || {
        tools::refresh();
        // Recorded first, so the retry below is not counted a second time.
        let changed = l.decoder_check()?;
        Ok(l.retry_failed_thumbs()? + changed)
    })
    .await?;
    let started = crate::spawn_thumbnails(lib);
    Ok(Json(json!({ "reset": reset, "started": started })))
}

/// Make every thumbnail again in the background (the old ones stay visible until replaced) and
/// drop the large previews, which are remade when a picture is next opened.
async fn rebuild_thumbs(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    let l = lib.clone();
    let reset = blocking(move || {
        tools::refresh();
        l.decoder_check()?;
        l.rebuild_thumbs()
    })
    .await?;
    let started = crate::spawn_thumbnails(lib);
    Ok(Json(json!({ "reset": reset, "started": started })))
}

async fn retry_one_thumb(State(lib): State<AppState>, UrlPath(id): UrlPath<i64>) -> ApiResult<Json<Value>> {
    let r = blocking(move || lib.thumb_retry(id)).await?;
    Ok(Json(match r {
        Ok(_) => json!({ "ok": true, "error": Value::Null }),
        Err(why) => json!({ "ok": false, "error": why }),
    }))
}

// ---------- caches ----------

const CACHE_KINDS: &[(&str, &str)] = &[
    ("thumbs", "缩略图"),
    ("previews", "大图预览"),
    ("full", "原始分辨率预览"),
    ("unedited", "裁剪前的原图"),
    ("video", "视频转码"),
    ("tiles", "地图瓦片"),
];

async fn cache_info(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let mut kinds = Vec::new();
        let mut total = 0u64;
        for (id, name) in CACHE_KINDS {
            let sizes = crate::map::file_sizes(&lib.cache_dir.join(id));
            let bytes: u64 = sizes.iter().sum();
            total += bytes;
            kinds.push(json!({ "kind": id, "name": name, "files": sizes.len(), "bytes": bytes }));
        }
        Ok(json!({ "dir": lib.cache_dir.display().to_string(), "bytes": total, "kinds": kinds }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct ClearReq {
    kinds: Vec<String>,
}

/// Delete regenerable files from the library cache. After clearing the thumbnails they are made
/// again in the background straight away (and on demand for whatever is looked at meanwhile);
/// the other kinds come back when they are next needed.
async fn cache_clear(State(lib): State<AppState>, Json(b): Json<ClearReq>) -> ApiResult<Json<Value>> {
    let l = lib.clone();
    let thumbs = b.kinds.iter().any(|k| k == "thumbs");
    let mut v = blocking(move || {
        let lib = l;
        let mut freed = 0u64;
        for kind in &b.kinds {
            if !CACHE_KINDS.iter().any(|(id, _)| id == kind) {
                bail!("未知的缓存类型：{kind}");
            }
            if kind == "video" && !lock(&JOBS).is_empty() {
                bail!("有视频正在转码，请稍后再清理");
            }
            if kind == "tiles" {
                freed += crate::map::clear_tile_cache(&lib)?.1;
                continue;
            }
            let dir = lib.cache_dir.join(kind);
            freed += crate::map::file_sizes(&dir).iter().sum::<u64>();
            if dir.is_dir() {
                std::fs::remove_dir_all(&dir)?;
            }
            match kind.as_str() {
                "thumbs" => {
                    lib.thumbs_cleared()?;
                }
                "previews" | "full" | "unedited" => lib.previews_changed()?,
                _ => {}
            }
        }
        Ok(json!({ "freed_bytes": freed }))
    })
    .await?;
    v["regenerating"] = json!(thumbs && crate::spawn_thumbnails(lib));
    Ok(Json(v))
}
