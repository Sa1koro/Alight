//! Local AI in the background: search by description, people, text in pictures.
//!
//! One worker thread does everything in turn: download what is missing, look at pictures, group
//! faces. It waits while the library is being indexed. Pictures are only read; results go to the
//! database.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use alight_core::query::Filter;
use alight_core::smart::{FoundFace, FoundLine, Job, Task};
use alight_core::vector::quantize;
use alight_core::Library;
use alight_ml::clip::{Textual, Visual};
use alight_ml::face::Faces;
use alight_ml::ocr::Ocr;
use alight_ml::Runtime;
use anyhow::{bail, Context, Result};
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::models::{self, Component, Stopped, Watch, CLIP_MODELS, HUGGING_FACE};
use crate::{blocking, jpeg_file, timeline_row, ApiResult, AppState, TIMELINE_COLS, TIMELINE_FROM};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/smart", get(status).put(configure))
        .route("/api/smart/retry", post(retry))
        .route("/api/smart/clear", post(clear))
        .route("/api/smart/failures", get(failures))
        .route("/api/smart/cleanup", post(cleanup))
        .route("/api/search/smart", get(search))
        .route("/api/search/similar/{id}", get(similar))
        .route("/api/people", get(people))
        .route("/api/people/merge", post(merge))
        .route("/api/people/assign", post(assign))
        .route("/api/people/{id}", patch(update_person))
        .route("/api/people/{id}/remove", post(remove_from_person))
        .route("/api/faces/{id}/thumb", get(face_thumb))
}

/// Size of the pictures the models look at: enough for small faces and text.
const EDGE: u32 = 2048;
/// How many of the closest pictures a search returns.
const HITS: usize = 500;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub clip: bool,
    pub faces: bool,
    pub text: bool,
    pub clip_model: String,
    /// Hugging Face or a mirror.
    pub hub: String,
    pub gpu: bool,
    pub paused: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            clip: false,
            faces: false,
            text: false,
            clip_model: CLIP_MODELS[0].id.into(),
            hub: HUGGING_FACE.into(),
            gpu: true,
            paused: false,
        }
    }
}

impl Settings {
    fn load(lib: &Library) -> Result<Settings> {
        let raw: Option<String> = lib
            .conn()?
            .query_row("SELECT value FROM setting WHERE key = 'smart'", [], |r| r.get(0))
            .optional()?;
        Ok(raw.and_then(|r| serde_json::from_str(&r).ok()).unwrap_or_default())
    }
    fn save(&self, lib: &Library) -> Result<()> {
        lib.conn()?.execute(
            "INSERT INTO setting (key, value) VALUES ('smart', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [serde_json::to_string(self)?],
        )?;
        Ok(())
    }
    /// What is switched on, with the name of the model whose results count.
    fn tasks(&self) -> Vec<(Task, String)> {
        Task::ALL
            .into_iter()
            .filter(|t| self.on(*t))
            .map(|t| (t, self.model(t)))
            .collect()
    }
    fn on(&self, t: Task) -> bool {
        match t {
            Task::Clip => self.clip,
            Task::Faces => self.faces,
            Task::Text => self.text,
        }
    }
    fn model(&self, t: Task) -> String {
        match t {
            Task::Clip => self.clip_model.clone(),
            Task::Faces => "buffalo_l".into(),
            Task::Text => "ppocrv6-small".into(),
        }
    }
    fn component(&self, t: Task) -> Component {
        match t {
            Task::Clip => Component::Clip(self.clip_model.clone()),
            Task::Faces => Component::Faces,
            Task::Text => Component::Text,
        }
    }
    fn needs(&self) -> Vec<Component> {
        let mut v: Vec<Component> = self.tasks().iter().map(|(t, _)| self.component(*t)).collect();
        if !v.is_empty() {
            v.insert(0, Component::Runtime);
        }
        v
    }
}

#[derive(Debug, Clone, Default, Serialize)]
struct Phase {
    /// off | paused | download | waiting | work | group | done | error
    name: &'static str,
    detail: String,
}

/// The worker, shared with the API. There is one library per process.
struct Engine {
    phase: Mutex<Phase>,
    /// Bytes while downloading.
    done: AtomicU64,
    total: AtomicU64,
    /// Goes up with every change of settings; work started before stops.
    generation: AtomicU64,
    woken: Mutex<bool>,
    wake: Condvar,
    gpu: AtomicBool,
    /// Pictures per minute, while working.
    speed: AtomicU64,
    /// The text side of the search model, kept for a while after a search.
    text: Mutex<Option<(String, Textual, Instant)>>,
}

static ENGINE: Engine = Engine {
    phase: Mutex::new(Phase {
        name: "off",
        detail: String::new(),
    }),
    done: AtomicU64::new(0),
    total: AtomicU64::new(0),
    generation: AtomicU64::new(0),
    woken: Mutex::new(false),
    wake: Condvar::new(),
    gpu: AtomicBool::new(false),
    speed: AtomicU64::new(0),
    text: Mutex::new(None),
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Engine {
    fn set(&self, name: &'static str, detail: impl Into<String>) {
        *lock(&self.phase) = Phase {
            name,
            detail: detail.into(),
        };
    }
    /// Wait until something changes, at most this long.
    fn sleep(&self, time: Duration) {
        let mut g = lock(&self.woken);
        if !*g {
            g = self.wake.wait_timeout(g, time).unwrap_or_else(|e| e.into_inner()).0;
        }
        *g = false;
    }
}

/// There may be new work: pictures were indexed or changed.
pub fn kick() {
    *lock(&ENGINE.woken) = true;
    ENGINE.wake.notify_all();
}

/// Settings changed: stop what is going on and look at them again.
fn restart() {
    ENGINE.generation.fetch_add(1, Ordering::SeqCst);
    kick();
}

struct Run(u64);
impl Watch for Run {
    fn progress(&self, done: u64, total: u64) {
        ENGINE.done.store(done, Ordering::Relaxed);
        ENGINE.total.store(total, Ordering::Relaxed);
    }
    fn stop(&self) -> bool {
        ENGINE.generation.load(Ordering::SeqCst) != self.0
    }
}

pub fn spawn(lib: AppState) {
    std::thread::Builder::new()
        .name("smart".into())
        .spawn(move || loop {
            let run = Run(ENGINE.generation.load(Ordering::SeqCst));
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| round(&lib, &run)))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("识别过程中出现内部错误，请查看日志")));
            if let Err(e) = result {
                if !e.is::<Stopped>() {
                    tracing::warn!("smart: {e:#}");
                    ENGINE.set("error", format!("{e:#}"));
                }
            }
            if run.stop() {
                continue;
            }
            // Drives that come back do not announce themselves, so look again now and then.
            ENGINE.sleep(Duration::from_secs(600));
            let mut text = lock(&ENGINE.text);
            if text.as_ref().is_some_and(|t| t.2.elapsed() > Duration::from_secs(600)) {
                *text = None;
            }
        })
        .expect("cannot start a thread");
}

fn round(lib: &Arc<Library>, run: &Run) -> Result<()> {
    let s = Settings::load(lib)?;
    let tasks = s.tasks();
    if tasks.is_empty() {
        ENGINE.set("off", "");
        return Ok(());
    }
    if s.paused {
        ENGINE.set("paused", "");
        return Ok(());
    }
    for c in s.needs() {
        if !c.installed(lib) {
            run.progress(0, 0);
            ENGINE.set("download", c.title());
            models::install(lib, &c, &s.hub, run).with_context(|| format!("{}没有下载好", c.title()))?;
        }
    }
    if s.clip {
        lib.keep_clip_of(&s.model(Task::Clip))?;
    }
    if s.faces {
        // Left over from a run that was stopped before grouping.
        ENGINE.set("group", "");
        lib.group_faces(|| run.stop())?;
    }
    look(lib, &s, &tasks, run)?;
    if !run.stop() {
        ENGINE.set("done", "");
    }
    Ok(())
}

struct Models {
    clip: Option<Visual>,
    faces: Option<Faces>,
    text: Option<Ocr>,
}

impl Models {
    fn open(lib: &Library, s: &Settings) -> Result<Models> {
        let rt = Runtime::load(&Component::Runtime.dir(lib))?;
        let dir = |t| s.component(t).dir(lib);
        let m = Models {
            clip: s.clip.then(|| Visual::open(rt, &dir(Task::Clip), s.gpu)).transpose()?,
            faces: s.faces.then(|| Faces::open(rt, &dir(Task::Faces), s.gpu)).transpose()?,
            text: s.text.then(|| Ocr::open(rt, &dir(Task::Text), s.gpu)).transpose()?,
        };
        let gpu = m.clip.as_ref().is_none_or(|m| m.gpu)
            && m.faces.as_ref().is_none_or(|m| m.gpu)
            && m.text.as_ref().is_none_or(|m| m.gpu);
        ENGINE.gpu.store(gpu, Ordering::Relaxed);
        Ok(m)
    }

    fn work(&mut self, lib: &Library, job: &Job, task: Task, model: &str, img: &image::RgbImage) -> Result<()> {
        let (w, h) = (img.width() as f32, img.height() as f32);
        match task {
            Task::Clip => {
                let v = self.clip.as_mut().context("no model")?.embed(img)?;
                lib.save_clip(job, model, &v)
            }
            Task::Faces => {
                let found = self.faces.as_mut().context("no model")?.find(img)?;
                let faces: Vec<FoundFace> = found
                    .into_iter()
                    .map(|f| FoundFace {
                        rect: [f.rect[0] / w, f.rect[1] / h, f.rect[2] / w, f.rect[3] / h],
                        score: f.score,
                        vector: f.vector,
                    })
                    .collect();
                lib.save_faces(job, model, &faces)
            }
            Task::Text => {
                let found = self.text.as_mut().context("no model")?.read(img)?;
                let lines: Vec<FoundLine> = found
                    .into_iter()
                    .map(|l| FoundLine {
                        text: l.text,
                        corners: l.corners.map(|[x, y]| [x / w, y / h]),
                    })
                    .collect();
                lib.save_text(job, model, &lines)
            }
        }
    }
}

fn wait_for_indexing(lib: &Library, run: &Run) -> Result<()> {
    if lib.progress.snapshot().running {
        ENGINE.set("waiting", "");
    }
    while lib.progress.snapshot().running {
        if run.stop() {
            return Err(Stopped.into());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Ok(())
}

/// Look at every picture that has something to do.
fn look(lib: &Arc<Library>, s: &Settings, tasks: &[(Task, String)], run: &Run) -> Result<()> {
    wait_for_indexing(lib, run)?;
    let mut jobs = lib.smart_jobs(tasks, i64::MAX, 200)?;
    if jobs.is_empty() {
        return Ok(());
    }
    ENGINE.set("work", "");
    let mut models = Models::open(lib, s)?;
    let names: HashMap<Task, &str> = tasks.iter().map(|(t, m)| (*t, m.as_str())).collect();
    let readers = std::thread::available_parallelism()
        .map_or(2, |n| n.get() / 4)
        .clamp(1, 6);
    let started = Instant::now();
    let mut seen = 0u64;
    let (mut grouped, mut group_time) = (Instant::now(), Duration::ZERO);
    let mut new_faces = false;
    while !jobs.is_empty() {
        wait_for_indexing(lib, run)?;
        ENGINE.set("work", "");
        let before = jobs.last().map_or(0, |j| j.asset_id);
        let queue = Mutex::new(jobs.into_iter());
        std::thread::scope(|scope| -> Result<()> {
            let (tx, rx) = sync_channel(readers * 2);
            for _ in 0..readers {
                let (tx, queue) = (tx.clone(), &queue);
                scope.spawn(move || {
                    while !run.stop() {
                        let Some(job) = lock(queue).next() else { break };
                        let picture =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| lib.smart_picture(&job, EDGE)))
                                .unwrap_or_else(|_| Err(anyhow::anyhow!("图片无法解码")));
                        if tx.send((job, picture)).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(tx);
            loop {
                let (job, picture) = match rx.recv_timeout(Duration::from_millis(500)) {
                    Ok(x) => x,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                if run.stop() {
                    return Err(Stopped.into());
                }
                match picture {
                    Ok(None) => continue,
                    Ok(Some(img)) => {
                        for &t in &job.tasks {
                            if let Err(e) = models.work(lib, &job, t, names[&t], &img) {
                                // The database being unusable is not the picture's fault.
                                lib.save_smart_error(&job, t, names[&t], &e)?;
                            }
                            new_faces |= t == Task::Faces;
                        }
                    }
                    Err(e) => {
                        for &t in &job.tasks {
                            lib.save_smart_error(&job, t, names[&t], &e)?;
                        }
                    }
                }
                seen += 1;
                let minutes = started.elapsed().as_secs_f64() / 60.0;
                ENGINE
                    .speed
                    .store((seen as f64 / minutes.max(0.05)) as u64, Ordering::Relaxed);
            }
            Ok(())
        })?;
        if run.stop() {
            return Err(Stopped.into());
        }
        // People show up while the work goes on, but grouping must not take over.
        if new_faces && grouped.elapsed() > Duration::from_secs(60).max(group_time * 20) {
            let t = Instant::now();
            lib.group_faces(|| run.stop())?;
            (grouped, group_time, new_faces) = (Instant::now(), t.elapsed(), false);
        }
        jobs = lib.smart_jobs(tasks, before, 200)?;
    }
    drop(models);
    if new_faces {
        ENGINE.set("group", "");
        lib.group_faces(|| run.stop())?;
    }
    Ok(())
}

// ---------- API ----------

async fn status(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(blocking(move || status_json(&lib)).await?))
}

fn status_json(lib: &Library) -> Result<Value> {
    let s = Settings::load(lib)?;
    let mut tasks = serde_json::Map::new();
    for t in Task::ALL {
        let counts = s.on(t).then(|| lib.smart_counts(t, &s.model(t))).transpose()?;
        tasks.insert(
            t.key().into(),
            json!({ "on": s.on(t), "installed": s.component(t).installed(lib), "counts": counts }),
        );
    }
    let phase = lock(&ENGINE.phase).clone();
    let mut all: Vec<Component> = CLIP_MODELS.iter().map(|m| Component::Clip(m.id.into())).collect();
    all.extend([Component::Runtime, Component::Faces, Component::Text]);
    let needs = s.needs();
    let size = |keep: bool| -> u64 {
        let parts: Vec<Component> = all.iter().filter(|c| needs.contains(c) == keep).cloned().collect();
        models::sizes(lib, &parts).values().sum()
    };
    Ok(json!({
        "settings": s,
        "models": CLIP_MODELS,
        "tasks": tasks,
        "phase": phase,
        "download": { "done": ENGINE.done.load(Ordering::Relaxed), "total": ENGINE.total.load(Ordering::Relaxed) },
        "gpu": ENGINE.gpu.load(Ordering::Relaxed),
        "speed": ENGINE.speed.load(Ordering::Relaxed),
        "bytes": size(true),
        "unused_bytes": size(false),
    }))
}

#[derive(Deserialize)]
struct Patch {
    clip: Option<bool>,
    faces: Option<bool>,
    text: Option<bool>,
    clip_model: Option<String>,
    hub: Option<String>,
    gpu: Option<bool>,
    paused: Option<bool>,
}

async fn configure(State(lib): State<AppState>, Json(p): Json<Patch>) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        static WRITE: Mutex<()> = Mutex::new(());
        let _g = lock(&WRITE);
        let old = Settings::load(&lib)?;
        let mut s = old.clone();
        s.clip = p.clip.unwrap_or(s.clip);
        s.faces = p.faces.unwrap_or(s.faces);
        s.text = p.text.unwrap_or(s.text);
        s.gpu = p.gpu.unwrap_or(s.gpu);
        s.paused = p.paused.unwrap_or(s.paused);
        if let Some(m) = p.clip_model {
            if !CLIP_MODELS.iter().any(|x| x.id == m) {
                bail!("没有这个模型");
            }
            s.clip_model = m;
        }
        if let Some(h) = p.hub {
            let h = h.trim().trim_end_matches('/').to_string();
            if h.is_empty() {
                s.hub = HUGGING_FACE.into();
            } else if h.starts_with("https://") || h.starts_with("http://") {
                s.hub = h;
            } else {
                bail!("下载地址要以 https:// 开头");
            }
        }
        // Also when nothing changed: this is how a failed download is tried again.
        s.save(&lib)?;
        restart();
        status_json(&lib)
    })
    .await?;
    Ok(Json(v))
}

async fn retry(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    let n = blocking(move || lib.retry_smart()).await?;
    restart();
    Ok(Json(json!({ "retried": n })))
}

#[derive(Deserialize)]
struct Which {
    task: String,
}

/// Throw away the results of a feature that is switched off.
async fn clear(State(lib): State<AppState>, Json(b): Json<Which>) -> ApiResult<Json<Value>> {
    blocking(move || {
        let t = Task::ALL
            .into_iter()
            .find(|t| t.key() == b.task)
            .context("没有这个功能")?;
        if Settings::load(&lib)?.on(t) {
            bail!("先关闭这个功能，再清除它的结果");
        }
        lib.clear_smart(t)
    })
    .await?;
    Ok(Json(json!({ "ok": true })))
}

async fn failures(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(json!(blocking(move || lib.smart_failures(200)).await?)))
}

/// Delete downloaded models that no feature uses.
async fn cleanup(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    let freed = blocking(move || models::remove_others(&lib, &Settings::load(&lib)?.needs())).await?;
    Ok(Json(json!({ "freed": freed })))
}

/// Timeline rows in the order of the hits.
fn hits_json(lib: &Library, hits: &[(i64, f32)]) -> Result<Value> {
    let c = lib.conn()?;
    let mut rows = HashMap::new();
    for part in hits.chunks(900) {
        let mut st = c.prepare(&format!(
            "SELECT {TIMELINE_COLS} FROM {TIMELINE_FROM} WHERE a.id IN ({})",
            vec!["?"; part.len()].join(",")
        ))?;
        for r in st.query_map(rusqlite::params_from_iter(part.iter().map(|h| h.0)), timeline_row)? {
            let r = r?;
            rows.insert(r.id, r);
        }
    }
    let items: Vec<_> = hits.iter().filter_map(|h| rows.remove(&h.0)).collect();
    Ok(json!({ "total": items.len(), "items": items }))
}

#[derive(Deserialize)]
struct SearchQuery {
    /// What to look for. Not called `q`: that is the filter by words, which works along with it.
    text: String,
    limit: Option<String>,
}

fn limit(s: &Option<String>) -> usize {
    crate::num(s).map_or(HITS, |n| n.clamp(1, 5000) as usize)
}

async fn search(
    State(lib): State<AppState>,
    Query(q): Query<SearchQuery>,
    Query(filter): Query<Filter>,
) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let s = Settings::load(&lib)?;
        let part = s.component(Task::Clip);
        if !s.clip || !part.installed(&lib) || !Component::Runtime.installed(&lib) {
            bail!("还没有开启智能搜索，请到“素材与设置”里开启");
        }
        let vector = {
            let mut text = lock(&ENGINE.text);
            if text.as_ref().is_none_or(|t| t.0 != s.clip_model) {
                *text = None;
                let rt = Runtime::load(&Component::Runtime.dir(&lib))?;
                *text = Some((
                    s.clip_model.clone(),
                    Textual::open(rt, &part.dir(&lib))?,
                    Instant::now(),
                ));
            }
            let (_, model, used) = text.as_mut().context("no model")?;
            *used = Instant::now();
            model.embed(q.text.trim())?
        };
        hits_json(&lib, &lib.nearest(&quantize(&vector), &filter, limit(&q.limit))?)
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct Limit {
    limit: Option<String>,
}

async fn similar(
    State(lib): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<Limit>,
    Query(filter): Query<Filter>,
) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let v = lib.clip_vector(id)?.context("这张照片还没有识别过")?;
        let mut hits = lib.nearest(&v, &filter, limit(&q.limit) + 1)?;
        hits.retain(|h| h.0 != id);
        hits_json(&lib, &hits)
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct PeopleQuery {
    hidden: Option<String>,
}

async fn people(State(lib): State<AppState>, Query(q): Query<PeopleQuery>) -> ApiResult<Json<Value>> {
    let hidden = q.hidden.as_deref() == Some("1");
    let v = blocking(move || {
        let on = Settings::load(&lib)?.faces;
        Ok(json!({ "on": on, "people": lib.people(hidden)? }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct PersonPatch {
    name: Option<String>,
    hidden: Option<bool>,
    /// A face to show for the person.
    cover: Option<i64>,
}

async fn update_person(
    State(lib): State<AppState>,
    Path(id): Path<i64>,
    Json(p): Json<PersonPatch>,
) -> ApiResult<Json<Value>> {
    blocking(move || lib.update_person(id, p.name.as_deref(), p.hidden, p.cover)).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct Merge {
    into: i64,
    from: Vec<i64>,
}

async fn merge(State(lib): State<AppState>, Json(b): Json<Merge>) -> ApiResult<Json<Value>> {
    blocking(move || lib.merge_people(b.into, &b.from)).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct Assign {
    faces: Vec<i64>,
    /// 0 = somebody new, null = nobody.
    person: Option<i64>,
    name: Option<String>,
}

async fn assign(State(lib): State<AppState>, Json(b): Json<Assign>) -> ApiResult<Json<Value>> {
    let person = blocking(move || lib.assign_faces(&b.faces, b.person, b.name.as_deref())).await?;
    Ok(Json(json!({ "person": person })))
}

#[derive(Deserialize)]
struct Assets {
    asset_ids: Vec<i64>,
}

async fn remove_from_person(
    State(lib): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<Assets>,
) -> ApiResult<Json<Value>> {
    let n = blocking(move || lib.remove_from_person(id, &b.asset_ids)).await?;
    Ok(Json(json!({ "removed": n })))
}

async fn face_thumb(State(lib): State<AppState>, Path(id): Path<i64>, headers: HeaderMap) -> ApiResult<Response> {
    let path = blocking(move || lib.face_picture(id)).await?;
    Ok(jpeg_file(path, &headers))
}
