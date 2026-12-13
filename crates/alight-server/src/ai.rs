//! AI hand-off API used by the web UI: stories (素材包), prompts, built-in generation through a
//! user-configured model, outputs, memories, Obsidian export and settings.
//!
//! Nothing leaves this machine unless the user configured a provider and pressed "generate",
//! or enabled the MCP endpoint and connected an AI client to it.

use std::net::SocketAddr;
use std::sync::OnceLock;
use std::time::Duration;

use alight_core::ai::{self, NewStory, Settings, StoryPatch};
use alight_core::query::Filter;
use alight_core::Library;
use anyhow::{bail, Context};
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{blocking, ApiResult, AppState};

static LISTEN: OnceLock<SocketAddr> = OnceLock::new();

/// Create the AI tables and remember the listen address (for client set-up snippets).
pub fn init(lib: &Library, listen: SocketAddr) -> anyhow::Result<()> {
    let _ = LISTEN.set(listen);
    let c = lib.conn()?;
    ai::ensure_schema(&c)?;
    ai::load_settings(&c)?;
    Ok(())
}

pub fn local_url() -> String {
    let a = LISTEN
        .get()
        .copied()
        .unwrap_or_else(|| "127.0.0.1:7878".parse().unwrap());
    if a.ip().is_unspecified() {
        format!("http://127.0.0.1:{}", a.port())
    } else {
        format!("http://{a}")
    }
}

/// Settings with `public_url` defaulted to this server's address.
pub fn with_local_url(mut s: Settings) -> Settings {
    if s.public_url.is_empty() {
        s.public_url = local_url();
    }
    s
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/ai/settings", get(get_settings).put(put_settings))
        .route("/api/ai/settings/token", post(new_token))
        .route("/api/ai/settings/test", post(test_provider))
        .route("/api/ai/presets", get(presets))
        .route("/api/ai/stories", get(list_stories).post(create_story))
        .route(
            "/api/ai/stories/{id}",
            get(get_story).patch(update_story).delete(delete_story),
        )
        .route("/api/ai/stories/{id}/prompt", get(story_prompt))
        .route("/api/ai/stories/{id}/generate", post(generate))
        .route("/api/ai/stories/{id}/outputs", post(add_output))
        .route("/api/ai/stories/{id}/obsidian", post(export_obsidian))
        .route("/api/ai/outputs/{id}", patch(update_output).delete(delete_output))
        .route("/api/ai/memories", get(list_memories).post(add_memory))
        .route("/api/ai/memories/{id}", patch(update_memory).delete(delete_memory))
        .route("/api/ai/overview", get(overview))
        .route("/api/ai/assets/{id}/image", get(asset_image))
}

// ---------- settings ----------

fn settings_view(s: &Settings) -> Value {
    let mut v = json!(s);
    v["provider"]["api_key"] = json!("");
    v["provider"]["api_key_set"] = json!(!s.provider.api_key.is_empty());
    let url = local_url();
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "alight-server".into());
    v["connect"] = json!({
        "mcp_url": format!("{url}/mcp"),
        "exe": exe,
        "claude_desktop": {
            "mcpServers": { "alight": { "command": exe, "args": ["mcp", "--url", url, "--token", s.token] } }
        },
        "claude_code": format!("claude mcp add --transport http alight {url}/mcp --header \"Authorization: Bearer {}\"", s.token),
        "http_header": format!("Authorization: Bearer {}", s.token),
    });
    v
}

async fn get_settings(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    let s = blocking(move || ai::load_settings(&lib.conn()?)).await?;
    Ok(Json(settings_view(&s)))
}

#[derive(Deserialize)]
struct SettingsPatch {
    mcp_enabled: Option<bool>,
    mcp_write: Option<bool>,
    privacy: Option<ai::Privacy>,
    provider: Option<ProviderPatch>,
    obsidian_vault: Option<String>,
    obsidian_folder: Option<String>,
    public_url: Option<String>,
}
#[derive(Deserialize)]
struct ProviderPatch {
    kind: Option<String>,
    base_url: Option<String>,
    /// Omitted or null keeps the stored key; "" clears it.
    api_key: Option<String>,
    model: Option<String>,
}

async fn put_settings(State(lib): State<AppState>, Json(p): Json<SettingsPatch>) -> ApiResult<Json<Value>> {
    let s = blocking(move || {
        let c = lib.conn()?;
        let mut s = ai::load_settings(&c)?;
        if let Some(v) = p.mcp_enabled {
            s.mcp_enabled = v;
        }
        if let Some(v) = p.mcp_write {
            s.mcp_write = v;
        }
        if let Some(mut v) = p.privacy {
            v.image_edge = v.image_edge.clamp(256, 2048);
            s.privacy = v;
        }
        if let Some(pp) = p.provider {
            if let Some(v) = pp.kind {
                s.provider.kind = v;
            }
            if let Some(v) = pp.base_url {
                s.provider.base_url = v.trim().to_string();
            }
            if let Some(v) = pp.api_key {
                s.provider.api_key = v.trim().to_string();
            }
            if let Some(v) = pp.model {
                s.provider.model = v.trim().to_string();
            }
        }
        if let Some(v) = p.obsidian_vault {
            s.obsidian_vault = v.trim().trim_matches('"').to_string();
        }
        if let Some(v) = p.obsidian_folder {
            s.obsidian_folder = v.trim().trim_matches(['/', '\\']).to_string();
        }
        if let Some(v) = p.public_url {
            s.public_url = v.trim().trim_end_matches('/').to_string();
        }
        ai::save_settings(&c, &s)?;
        Ok(s)
    })
    .await?;
    Ok(Json(settings_view(&s)))
}

async fn new_token(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    let s = blocking(move || {
        let c = lib.conn()?;
        let mut s = ai::load_settings(&c)?;
        s.token = ai::new_token();
        ai::save_settings(&c, &s)?;
        Ok(s)
    })
    .await?;
    Ok(Json(settings_view(&s)))
}

async fn test_provider(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let s = ai::load_settings(&lib.conn()?)?;
        let t = std::time::Instant::now();
        let (text, model) = call_model(&s.provider, "", "请只回复“栖光连接成功”。", &[])?;
        Ok(json!({ "reply": text, "model": model, "ms": t.elapsed().as_millis() as u64 }))
    })
    .await?;
    Ok(Json(v))
}

async fn presets() -> Json<Value> {
    Json(json!({
        "purposes": ai::PRESETS.iter().map(|p| json!({ "key": p.key, "label": p.label, "instructions": p.instructions })).collect::<Vec<_>>(),
        "platforms": ai::PLATFORMS.iter().map(|(k, d)| json!({ "key": k, "label": d.split('：').next().unwrap_or(k), "description": d })).collect::<Vec<_>>(),
    }))
}

// ---------- stories ----------

#[derive(Deserialize)]
struct Limit {
    limit: Option<i64>,
}

async fn list_stories(State(lib): State<AppState>, Query(q): Query<Limit>) -> ApiResult<Json<Value>> {
    let v = blocking(move || ai::list_stories(&lib.conn()?, q.limit.unwrap_or(200).clamp(1, 1000))).await?;
    Ok(Json(json!(v)))
}

async fn create_story(State(lib): State<AppState>, Json(b): Json<NewStory>) -> ApiResult<Json<Value>> {
    let id = blocking(move || ai::create_story(&lib.conn()?, &b)).await?;
    Ok(Json(json!({ "id": id })))
}

async fn get_story(State(lib): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let c = lib.conn()?;
        let s = ai::story(&c, id)?;
        let settings = ai::load_settings(&c)?;
        let facts = ai::story_facts(&c, &s, &settings.privacy)?;
        Ok(json!({ "story": s, "facts": facts }))
    })
    .await?;
    Ok(Json(v))
}

async fn update_story(
    State(lib): State<AppState>,
    Path(id): Path<i64>,
    Json(p): Json<StoryPatch>,
) -> ApiResult<Json<Value>> {
    blocking(move || ai::update_story(&lib.conn()?, id, &p)).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn delete_story(State(lib): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    blocking(move || ai::delete_story(&lib.conn()?, id)).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct PromptQuery {
    extra: Option<String>,
}

/// The full prompt (Markdown) for pasting into any chat app, plus which assets have images.
async fn story_prompt(
    State(lib): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<PromptQuery>,
) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let c = lib.conn()?;
        let s = ai::story(&c, id)?;
        let settings = ai::load_settings(&c)?;
        let facts = ai::story_facts(&c, &s, &settings.privacy)?;
        Ok(json!({
            "prompt": ai::story_prompt(&s, &facts, q.extra.as_deref()),
            "images": settings.privacy.images,
            "image_edge": settings.privacy.image_edge,
            "asset_ids": s.assets.iter().map(|a| a.id).collect::<Vec<_>>(),
        }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize, Default)]
struct GenerateReq {
    extra: Option<String>,
    max_images: Option<usize>,
}

async fn generate(
    State(lib): State<AppState>,
    Path(id): Path<i64>,
    body: Option<Json<GenerateReq>>,
) -> ApiResult<Json<Value>> {
    let b = body.map(|b| b.0).unwrap_or_default();
    let v = blocking(move || {
        let c = lib.conn()?;
        let s = ai::story(&c, id)?;
        let settings = ai::load_settings(&c)?;
        if settings.provider.kind.is_empty() || settings.provider.model.is_empty() {
            bail!("还没有配置 AI 模型：请在“AI 素材包 → 设置”里填写");
        }
        let facts = ai::story_facts(&c, &s, &settings.privacy)?;
        let prompt = ai::story_prompt(&s, &facts, b.extra.as_deref());
        let mut images = Vec::new();
        if settings.privacy.images {
            for f in facts.iter().take(b.max_images.unwrap_or(12).min(30)) {
                if let Some(p) = lib.ai_image(f.id, settings.privacy.image_edge)? {
                    images.push((format!("素材 {}（ID {}）", images.len() + 1, f.id), std::fs::read(p)?));
                }
            }
        }
        let system =
            "你是用户本地媒体库“栖光 Alight”里的写作助手。只依据提供的素材和用户说明写作，不确定的地方要说明。";
        let (text, model) = call_model(&settings.provider, system, &prompt, &images)?;
        let kind = s.purpose.clone();
        let label = ai::preset(&s.purpose).label;
        let oid = ai::add_output(&c, Some(id), &kind, label, &text, "builtin", Some(&model))?;
        Ok(json!({ "id": oid, "content": text, "model": model }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct OutputBody {
    kind: Option<String>,
    title: Option<String>,
    content: Option<String>,
}

async fn add_output(
    State(lib): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<OutputBody>,
) -> ApiResult<Json<Value>> {
    let oid = blocking(move || {
        ai::add_output(
            &lib.conn()?,
            Some(id),
            b.kind.as_deref().unwrap_or("free"),
            b.title.as_deref().unwrap_or(""),
            b.content.as_deref().unwrap_or(""),
            "manual",
            None,
        )
    })
    .await?;
    Ok(Json(json!({ "id": oid })))
}

async fn update_output(
    State(lib): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<OutputBody>,
) -> ApiResult<Json<Value>> {
    blocking(move || ai::update_output(&lib.conn()?, id, b.title.as_deref(), b.content.as_deref())).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn delete_output(State(lib): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    blocking(move || ai::delete_output(&lib.conn()?, id)).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn export_obsidian(State(lib): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let c = lib.conn()?;
        let s = with_local_url(ai::load_settings(&c)?);
        let r = ai::export_obsidian(&lib, &c, id, &s)?;
        Ok(json!({ "note": r.note.display().to_string(), "images": r.images }))
    })
    .await?;
    Ok(Json(v))
}

// ---------- memories, overview, images ----------

async fn list_memories(State(lib): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(json!(blocking(move || ai::memories(&lib.conn()?)).await?)))
}

#[derive(Deserialize)]
struct MemoryBody {
    topic: Option<String>,
    content: Option<String>,
}

async fn add_memory(State(lib): State<AppState>, Json(b): Json<MemoryBody>) -> ApiResult<Json<Value>> {
    let id = blocking(move || {
        ai::add_memory(
            &lib.conn()?,
            b.topic.as_deref().unwrap_or(""),
            b.content.as_deref().unwrap_or(""),
            "manual",
            None,
        )
    })
    .await?;
    Ok(Json(json!({ "id": id })))
}

async fn update_memory(
    State(lib): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<MemoryBody>,
) -> ApiResult<Json<Value>> {
    blocking(move || ai::update_memory(&lib.conn()?, id, b.topic.as_deref(), b.content.as_deref())).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn delete_memory(State(lib): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    blocking(move || ai::delete_memory(&lib.conn()?, id)).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn overview(State(lib): State<AppState>, Query(f): Query<Filter>) -> ApiResult<Json<Value>> {
    let v = blocking(move || {
        let c = lib.conn()?;
        let s = ai::load_settings(&c)?;
        let v = ai::overview(&c, &f, &s.privacy, 40)?;
        Ok(json!({ "markdown": ai::overview_markdown(&v), "data": v }))
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct EdgeQuery {
    edge: Option<u32>,
}

async fn asset_image(
    State(lib): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<EdgeQuery>,
) -> ApiResult<Response> {
    let p = blocking(move || {
        let edge = match q.edge {
            Some(e) => e,
            None => ai::load_settings(&lib.conn()?)?.privacy.image_edge,
        };
        lib.ai_image(id, edge)
    })
    .await?;
    Ok(match p.and_then(|p| std::fs::read(p).ok()) {
        Some(bytes) => (
            [
                (header::CONTENT_TYPE, "image/jpeg".to_string()),
                (header::CACHE_CONTROL, "private, max-age=86400".to_string()),
                (
                    header::CONTENT_DISPOSITION,
                    format!("inline; filename=\"alight-{id}.jpg\""),
                ),
            ],
            bytes,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    })
}

// ---------- model providers ----------

fn is_local(url: &str) -> bool {
    let rest = url.split("://").nth(1).unwrap_or(url);
    if rest.starts_with("[::1]") {
        return true;
    }
    let host = rest.split(['/', ':']).next().unwrap_or("");
    matches!(host, "127.0.0.1" | "localhost") || host.starts_with("192.168.") || host.starts_with("10.")
}

pub(crate) fn agent(local: bool, timeout: Duration) -> ureq::Agent {
    let mut b = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        );
    if local {
        b = b.proxy(None);
    }
    b.build().into()
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Call the configured model with text and JPEG images. Returns (text, model).
pub(crate) fn call_model(
    p: &ai::Provider,
    system: &str,
    prompt: &str,
    images: &[(String, Vec<u8>)],
) -> anyhow::Result<(String, String)> {
    if p.model.is_empty() {
        bail!("还没有填写模型名称");
    }
    match p.kind.as_str() {
        "anthropic" => {
            let base = if p.base_url.is_empty() {
                "https://api.anthropic.com"
            } else {
                p.base_url.trim_end_matches('/')
            };
            let mut content = Vec::new();
            for (label, img) in images {
                content.push(json!({ "type": "text", "text": label }));
                content.push(json!({ "type": "image", "source": { "type": "base64", "media_type": "image/jpeg", "data": b64(img) } }));
            }
            content.push(json!({ "type": "text", "text": prompt }));
            let mut body =
                json!({ "model": p.model, "max_tokens": 8000, "messages": [{ "role": "user", "content": content }] });
            if !system.is_empty() {
                body["system"] = json!(system);
            }
            let url = format!("{}/v1/messages", base.trim_end_matches("/v1"));
            let mut resp = agent(is_local(base), Duration::from_secs(600))
                .post(&url)
                .header("x-api-key", &p.api_key)
                .header("anthropic-version", "2023-06-01")
                .send_json(&body)
                .with_context(|| format!("无法连接 {url}"))?;
            let status = resp.status();
            let v: Value = resp.body_mut().read_json().context("模型返回的不是 JSON")?;
            if !status.is_success() {
                bail!(
                    "模型返回错误 {status}：{}",
                    v["error"]["message"].as_str().unwrap_or(&v.to_string())
                );
            }
            let text: String = v["content"]
                .as_array()
                .map(|a| a.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join(""))
                .unwrap_or_default();
            Ok((text, v["model"].as_str().unwrap_or(&p.model).to_string()))
        }
        "openai" | "" => {
            let base = if p.base_url.is_empty() {
                "http://127.0.0.1:11434/v1"
            } else {
                p.base_url.trim_end_matches('/')
            };
            let mut content = vec![json!({ "type": "text", "text": prompt })];
            for (label, img) in images {
                content.push(json!({ "type": "text", "text": label }));
                content.push(json!({ "type": "image_url", "image_url": { "url": format!("data:image/jpeg;base64,{}", b64(img)) } }));
            }
            let mut messages = Vec::new();
            if !system.is_empty() {
                messages.push(json!({ "role": "system", "content": system }));
            }
            // Text-only requests use a plain string: some local servers reject content arrays without images.
            if images.is_empty() {
                messages.push(json!({ "role": "user", "content": prompt }));
            } else {
                messages.push(json!({ "role": "user", "content": content }));
            }
            let url = format!("{base}/chat/completions");
            let mut req = agent(is_local(base), Duration::from_secs(900)).post(&url);
            if !p.api_key.is_empty() {
                req = req.header("Authorization", &format!("Bearer {}", p.api_key));
            }
            let mut resp = req
                .send_json(json!({ "model": p.model, "messages": messages, "stream": false }))
                .with_context(|| format!("无法连接 {url}"))?;
            let status = resp.status();
            let v: Value = resp.body_mut().read_json().context("模型返回的不是 JSON")?;
            if !status.is_success() {
                let msg = v["error"]["message"]
                    .as_str()
                    .or(v["error"].as_str())
                    .map(String::from)
                    .unwrap_or(v.to_string());
                bail!("模型返回错误 {status}：{msg}");
            }
            let text = v["choices"][0]["message"]["content"].as_str().unwrap_or("").to_string();
            // Reasoning models may wrap their thoughts in <think>...</think>; keep only the answer.
            let text = match text.find("</think>") {
                Some(i) if text.trim_start().starts_with("<think>") => text[i + 8..].trim().to_string(),
                _ => text,
            };
            Ok((text, v["model"].as_str().unwrap_or(&p.model).to_string()))
        }
        other => bail!("不支持的接口类型：{other}"),
    }
}
