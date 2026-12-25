//! Model Context Protocol server for AI clients (Claude Desktop, Claude Code, Cursor, Cherry Studio,
//! LM Studio...).
//!
//! - Streamable HTTP: `POST /mcp` on the Alight server, JSON responses, bearer token required.
//! - stdio: `alight-server mcp` forwards stdin/stdout JSON-RPC to the running server, for clients
//!   that only start local commands.
//!
//! Off until the user enables it in the UI. Read tools expose privacy-filtered metadata and small
//! previews; write tools only touch the library database and the configured Obsidian vault.

use std::io::{BufRead, Write};
use std::time::Duration;

use alight_core::ai::{self, Settings};
use alight_core::query::Filter;
use alight_core::Library;
use anyhow::{bail, Context, Result};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::AppState;

const PROTOCOLS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

pub fn router() -> Router<AppState> {
    Router::new().route("/mcp", post(http_post).get(http_get).delete(http_get))
}

async fn http_get() -> Response {
    // No server-initiated stream; clients fall back to plain POST.
    StatusCode::METHOD_NOT_ALLOWED.into_response()
}

fn deny(code: StatusCode, msg: &str) -> Response {
    (
        code,
        Json(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32001, "message": msg } })),
    )
        .into_response()
}

async fn http_post(State(lib): State<AppState>, headers: HeaderMap, body: String) -> Response {
    // A web page in the user's browser must not be able to drive this endpoint.
    if let Some(origin) = headers.get("origin").and_then(|o| o.to_str().ok()) {
        let host = origin.split("://").nth(1).unwrap_or("").split(':').next().unwrap_or("");
        if !matches!(host, "localhost" | "127.0.0.1" | "[") {
            return deny(StatusCode::FORBIDDEN, "origin not allowed");
        }
    }
    let l = lib.clone();
    let settings = match tokio::task::spawn_blocking(move || ai::load_settings(&l.conn()?)).await {
        Ok(Ok(s)) => s,
        _ => return deny(StatusCode::INTERNAL_SERVER_ERROR, "library unavailable"),
    };
    if !settings.mcp_enabled {
        return deny(
            StatusCode::FORBIDDEN,
            "栖光的 AI 接口（MCP）未开启：请在栖光“AI 素材包 → 设置”里开启",
        );
    }
    let token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim);
    if token != Some(settings.token.as_str()) {
        return deny(StatusCode::UNAUTHORIZED, "令牌不正确：请从栖光设置里复制最新的连接配置");
    }
    let msg: Value = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": e.to_string() } })),
            )
                .into_response()
        }
    };
    let out = tokio::task::spawn_blocking(move || match msg {
        Value::Array(batch) => {
            let r: Vec<Value> = batch.into_iter().filter_map(|m| handle(&lib, &settings, m)).collect();
            (!r.is_empty()).then_some(Value::Array(r))
        }
        m => handle(&lib, &settings, m),
    })
    .await
    .ok()
    .flatten();
    match out {
        Some(v) => Json(v).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

/// One JSON-RPC message. Notifications (no id) get no response.
fn handle(lib: &Library, s: &Settings, msg: Value) -> Option<Value> {
    let id = msg.get("id").cloned()?;
    let method = msg["method"].as_str().unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(json!({}));
    let result = match method {
        "initialize" => Ok(initialize(&params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools(s) })),
        "tools/call" => Ok(call_tool(lib, s, &params)),
        "prompts/list" => Ok(json!({ "prompts": prompt_list() })),
        "prompts/get" => get_prompt(lib, s, &params),
        "resources/list" => Ok(json!({ "resources": [] })),
        "resources/templates/list" => Ok(json!({ "resourceTemplates": [] })),
        _ => {
            return Some(
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("method not found: {method}") } }),
            )
        }
    };
    Some(match result {
        Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
        Err(e) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32602, "message": format!("{e:#}") } }),
    })
}

fn initialize(params: &Value) -> Value {
    let asked = params["protocolVersion"].as_str().unwrap_or("");
    let version = if PROTOCOLS.contains(&asked) {
        asked
    } else {
        PROTOCOLS[0]
    };
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {}, "prompts": {} },
        "serverInfo": { "name": "alight", "title": "栖光 Alight", "version": env!("CARGO_PKG_VERSION") },
        "instructions": "栖光 Alight 是用户本地的照片/视频库（只读索引，不会改动原文件）。\
            用户会在栖光里选中照片、写下说明，保存成“素材包”（story）；先用 list_stories 找到最近的素材包，再用 get_story 读取说明、元数据和预览图。\
            也可以用 search_assets / library_overview 自己检索素材或了解人生脉络，用 create_story 组织新的素材包。\
            写好的文案、回忆录用 save_output 存回栖光；对用户的长期了解用 remember 记下（用户能在栖光里查看和删除）。\
            地点只有坐标，请谨慎推断地名；日期标注为推测的不要当成确定事实。",
    })
}

// ---------- tools ----------

fn tool(name: &str, title: &str, desc: &str, props: Value, required: &[&str], read_only: bool) -> Value {
    json!({
        "name": name,
        "title": title,
        "description": desc,
        "inputSchema": { "type": "object", "properties": props, "required": required },
        "annotations": { "readOnlyHint": read_only, "destructiveHint": false, "openWorldHint": false },
    })
}

fn tools(s: &Settings) -> Vec<Value> {
    let ids = json!({ "type": "array", "items": { "type": "integer" } });
    let mut t = vec![
        tool("list_stories", "列出素材包", "List the user's story packs (素材包): photos the user selected in Alight plus their own notes. Newest first.",
            json!({ "limit": { "type": "integer", "default": 20 } }), &[], true),
        tool("get_story", "读取素材包", "Read one story pack: the user's note, per-photo captions, metadata (time, place, camera...) and JPEG previews, plus earlier AI outputs.",
            json!({
                "story_id": { "type": "integer" },
                "include_images": { "type": "boolean", "default": true },
                "max_images": { "type": "integer", "default": 8, "description": "at most 20" },
                "image_edge": { "type": "integer", "default": 768, "description": "long edge in px, 256-1536" }
            }), &["story_id"], true),
        tool("search_assets", "检索素材", "Search the photo/video library by date range, kind, camera, place (near a coordinate), tag, album, text in file/folder names, favourites. Returns metadata; use get_assets for previews.",
            json!({
                "from": { "type": "string", "description": "YYYY, YYYY-MM or YYYY-MM-DD (local capture time), inclusive" },
                "to": { "type": "string", "description": "YYYY, YYYY-MM or YYYY-MM-DD, inclusive" },
                "kind": { "type": "string", "enum": ["photo", "video", "live", "pano360"] },
                "camera": { "type": "string", "description": "part of the camera make/model, e.g. iPhone, R5, Insta360" },
                "text": { "type": "string", "description": "words that must all occur in the place name (e.g. 杭州), tags, albums, notes, camera, file or folder names" },
                "tag": { "type": "string" },
                "album": { "type": "string" },
                "favorite": { "type": "boolean" },
                "near": { "type": "object", "properties": { "lat": { "type": "number" }, "lon": { "type": "number" }, "radius_km": { "type": "number", "default": 5 } }, "required": ["lat", "lon"] },
                "limit": { "type": "integer", "default": 40, "description": "at most 200" },
                "order": { "type": "string", "enum": ["oldest", "newest", "best"], "default": "oldest", "description": "best = favourites and ratings first" }
            }), &[], true),
        tool("get_assets", "读取素材", "Metadata and JPEG previews for specific asset ids (from search results or stories).",
            json!({ "asset_ids": ids, "include_images": { "type": "boolean", "default": true }, "image_edge": { "type": "integer", "default": 768 } }),
            &["asset_ids"], true),
        tool("library_overview", "影像库脉络", "Overview of the library or a date range: photos per year, cameras per year, frequent places, and the biggest 'events' (runs of busy days) with sample asset ids. Use for life timelines, memoir outlines and understanding the user.",
            json!({ "from": { "type": "string" }, "to": { "type": "string" }, "max_events": { "type": "integer", "default": 30 } }), &[], true),
        tool("list_memories", "读取用户画像", "What has been remembered about the user so far (profile notes the user can review in Alight).",
            json!({}), &[], true),
    ];
    if s.mcp_write {
        t.extend([
            tool("create_story", "新建素材包", "Create a story pack from asset ids with a title and note, e.g. after searching for a trip.",
                json!({
                    "title": { "type": "string" }, "note": { "type": "string" }, "asset_ids": ids,
                    "purpose": { "type": "string", "enum": ai::PURPOSES }
                }), &["asset_ids"], false),
            tool("save_output", "保存生成结果", "Save generated text (social posts, memoir chapter, captions...) into Alight, attached to a story pack. The user sees it in Alight and can export it to Obsidian.",
                json!({
                    "story_id": { "type": "integer" },
                    "kind": { "type": "string", "description": "xiaohongshu | moments | weibo | douyin | instagram | x | blog | memoir | profile | free" },
                    "title": { "type": "string" }, "content": { "type": "string", "description": "Markdown" }
                }), &["kind", "content"], false),
            tool("remember", "记住用户画像", "Store a durable fact about the user (interests, places, habits, people, life events) learned from their photos and notes. One fact per call; the user can edit or delete it in Alight. Never store sensitive guesses (health, religion, politics, sexuality, finances).",
                json!({ "topic": { "type": "string", "description": "e.g. 兴趣, 地点, 设备, 人物, 经历" }, "content": { "type": "string" }, "story_id": { "type": "integer" } }),
                &["content"], false),
            tool("tag_assets", "打标签", "Add tags to assets (marked as AI tags in Alight).",
                json!({ "asset_ids": ids, "tags": { "type": "array", "items": { "type": "string" } } }), &["asset_ids", "tags"], false),
            tool("export_to_obsidian", "导出到 Obsidian", "Write or update the story's note (with previews and saved outputs) in the user's Obsidian vault, and refresh the timeline note.",
                json!({ "story_id": { "type": "integer" } }), &["story_id"], false),
        ]);
    }
    t
}

fn text(s: impl Into<String>) -> Value {
    json!({ "type": "text", "text": s.into() })
}

fn call_tool(lib: &Library, s: &Settings, params: &Value) -> Value {
    let name = params["name"].as_str().unwrap_or("");
    let args = params.get("arguments").cloned().unwrap_or(json!({}));
    match run_tool(lib, s, name, &args) {
        Ok(content) => json!({ "content": content }),
        Err(e) => json!({ "content": [text(format!("错误：{e:#}"))], "isError": true }),
    }
}

fn i64s(v: &Value) -> Vec<i64> {
    v.as_array()
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default()
}

fn images(lib: &Library, ids: &[i64], edge: u32, max: usize) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    for (i, &id) in ids.iter().enumerate() {
        if out.len() / 2 >= max {
            break;
        }
        if let Some(p) = lib.ai_image(id, edge)? {
            let data = base64::engine::general_purpose::STANDARD.encode(std::fs::read(p)?);
            out.push(text(format!("素材 {}（ID {id}）的预览：", i + 1)));
            out.push(json!({ "type": "image", "data": data, "mimeType": "image/jpeg" }));
        }
    }
    Ok(out)
}

fn write_allowed(s: &Settings) -> Result<()> {
    if !s.mcp_write {
        bail!("用户在栖光里关闭了 AI 写入权限");
    }
    Ok(())
}

fn run_tool(lib: &Library, s: &Settings, name: &str, a: &Value) -> Result<Vec<Value>> {
    let c = lib.conn()?;
    let edge = a["image_edge"].as_u64().unwrap_or(768).clamp(256, 1536) as u32;
    let want_images = s.privacy.images && a["include_images"].as_bool().unwrap_or(true);
    match name {
        "list_stories" => {
            let list = ai::list_stories(&c, a["limit"].as_i64().unwrap_or(20).clamp(1, 200))?;
            if list.is_empty() {
                return Ok(vec![text("还没有素材包。用户可以在栖光里选中照片后点“发送给 AI”创建，也可以用 search_assets + create_story 创建。")]);
            }
            let mut md = String::from(
                "| ID | 标题 | 用途 | 素材数 | 拍摄时间 | 用户说明 | 已有结果 |\n|---|---|---|---|---|---|---|\n",
            );
            for x in list {
                let span = match (&x.first_taken, &x.last_taken) {
                    (Some(a), Some(b)) if a[..10] == b[..10] => a[..10].to_string(),
                    (Some(a), Some(b)) => format!("{}~{}", &a[..10], &b[..10]),
                    _ => "?".into(),
                };
                let note: String = x.note.replace('\n', " ").chars().take(60).collect();
                md.push_str(&format!(
                    "| {} | {} | {} | {} | {} | {} | {} |\n",
                    x.id, x.title, x.purpose, x.count, span, note, x.outputs
                ));
            }
            Ok(vec![text(md)])
        }
        "get_story" => {
            let id = a["story_id"].as_i64().context("缺少 story_id")?;
            let st = ai::story(&c, id)?;
            let facts = ai::story_facts(&c, &st, &s.privacy)?;
            let mut md = ai::story_prompt(&st, &facts, None);
            if !st.outputs.is_empty() {
                md.push_str("\n## 之前保存的结果\n\n");
                for o in st.outputs.iter().take(5) {
                    md.push_str(&format!(
                        "### {}（{}，{}）\n\n{}\n\n",
                        if o.title.is_empty() { &o.kind } else { &o.title },
                        o.kind,
                        o.created_at,
                        o.content
                    ));
                }
            }
            let mut out = vec![text(md)];
            if want_images {
                let ids: Vec<i64> = facts.iter().map(|f| f.id).collect();
                let max = a["max_images"].as_u64().unwrap_or(8).min(20) as usize;
                out.extend(images(lib, &ids, edge, max)?);
                if ids.len() > max {
                    out.push(text(format!(
                        "（共 {} 个素材，只附了前 {max} 张预览；需要更多可用 get_assets。）",
                        ids.len()
                    )));
                }
            } else if !s.privacy.images {
                out.push(text("（用户在隐私设置里关闭了发送图片。）"));
            }
            Ok(out)
        }
        "search_assets" => {
            let (f, order) = filter_from(&c, a)?;
            let (w, p) = f.sql();
            let total: i64 = c.query_row(
                &format!("SELECT COUNT(*) FROM asset a WHERE {w}"),
                rusqlite::params_from_iter(p.clone()),
                |r| r.get(0),
            )?;
            let limit = a["limit"].as_i64().unwrap_or(40).clamp(1, 200);
            let mut st = c.prepare(&format!(
                "SELECT a.id FROM asset a WHERE {w} ORDER BY {order} LIMIT {limit}"
            ))?;
            let ids: Vec<i64> = st
                .query_map(rusqlite::params_from_iter(p), |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            let facts = ai::facts(&c, &ids, &s.privacy)?;
            let mut md = format!("共 {total} 个匹配，显示 {} 个。\n\n", facts.len());
            for (i, f) in facts.iter().enumerate() {
                md.push_str(&ai::facts_markdown(f, i + 1));
            }
            Ok(vec![text(md)])
        }
        "get_assets" => {
            let ids = i64s(&a["asset_ids"]);
            if ids.is_empty() {
                bail!("缺少 asset_ids");
            }
            let facts = ai::facts(&c, &ids, &s.privacy)?;
            let mut md = String::new();
            for (i, f) in facts.iter().enumerate() {
                md.push_str(&ai::facts_markdown(f, i + 1));
            }
            let mut out = vec![text(md)];
            if want_images {
                out.extend(images(lib, &ids, edge, 20)?);
            }
            Ok(out)
        }
        "library_overview" => {
            let f = Filter {
                from: a["from"].as_str().map(String::from),
                to: a["to"].as_str().map(String::from),
                ..Default::default()
            };
            let v = ai::overview(
                &c,
                &f,
                &s.privacy,
                a["max_events"].as_u64().unwrap_or(30).min(100) as usize,
            )?;
            Ok(vec![text(ai::overview_markdown(&v))])
        }
        "list_memories" => {
            let m = ai::memories(&c)?;
            if m.is_empty() {
                return Ok(vec![text("还没有记住关于用户的内容。")]);
            }
            Ok(vec![text(
                m.iter()
                    .map(|m| format!("- [{}] {}（#{}）", m.topic, m.content, m.id))
                    .collect::<Vec<_>>()
                    .join("\n"),
            )])
        }
        "create_story" => {
            write_allowed(s)?;
            let new = ai::NewStory {
                title: a["title"].as_str().unwrap_or("").into(),
                note: a["note"].as_str().unwrap_or("").into(),
                purpose: a["purpose"].as_str().unwrap_or("free").into(),
                platforms: Vec::new(),
                asset_ids: i64s(&a["asset_ids"]),
                captions: Default::default(),
            };
            let id = ai::create_story(&c, &new)?;
            Ok(vec![text(format!(
                "已创建素材包 {id}，用户可在栖光“AI 素材包”里看到。"
            ))])
        }
        "save_output" => {
            write_allowed(s)?;
            let id = ai::add_output(
                &c,
                a["story_id"].as_i64(),
                a["kind"].as_str().unwrap_or("free"),
                a["title"].as_str().unwrap_or(""),
                a["content"].as_str().unwrap_or(""),
                "mcp",
                None,
            )?;
            Ok(vec![text(format!("已保存（结果 #{id}）。"))])
        }
        "remember" => {
            write_allowed(s)?;
            let id = ai::add_memory(
                &c,
                a["topic"].as_str().unwrap_or(""),
                a["content"].as_str().unwrap_or(""),
                "mcp",
                a["story_id"].as_i64(),
            )?;
            Ok(vec![text(format!("已记住（#{id}）。"))])
        }
        "tag_assets" => {
            write_allowed(s)?;
            let ids = i64s(&a["asset_ids"]);
            let tags: Vec<String> = a["tags"]
                .as_array()
                .map(|t| t.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                .unwrap_or_default();
            if ids.is_empty() || tags.is_empty() {
                bail!("缺少 asset_ids 或 tags");
            }
            lib.tag_assets(&ids, &tags, &[], "ai")?;
            Ok(vec![text(format!(
                "已给 {} 个素材加上标签：{}",
                ids.len(),
                tags.join("、")
            ))])
        }
        "export_to_obsidian" => {
            write_allowed(s)?;
            let id = a["story_id"].as_i64().context("缺少 story_id")?;
            let r = ai::export_obsidian(lib, &c, id, &crate::ai::with_local_url(s.clone()))?;
            Ok(vec![text(format!(
                "已写入 Obsidian：{}（{} 张图）",
                r.note.display(),
                r.images
            ))])
        }
        _ => bail!("未知工具：{name}"),
    }
}

/// Filter from search_assets arguments, resolving names (camera, tag, album) to stored values.
fn filter_from(c: &Connection, a: &Value) -> Result<(Filter, &'static str)> {
    let mut f = Filter {
        from: a["from"].as_str().map(String::from),
        to: a["to"].as_str().map(String::from),
        kind: a["kind"].as_str().map(String::from),
        q: a["text"].as_str().filter(|s| !s.is_empty()).map(String::from),
        ..Default::default()
    };
    if a["favorite"].as_bool() == Some(true) {
        f.favorite = Some("1".into());
    }
    if let Some(cam) = a["camera"].as_str().filter(|s| !s.trim().is_empty()) {
        let pat = format!("%{}%", cam.trim());
        let mut st =
            c.prepare("SELECT DISTINCT model FROM asset WHERE model LIKE ?1 OR make || ' ' || model LIKE ?1")?;
        let models: Vec<String> = st.query_map([&pat], |r| r.get(0))?.collect::<Result<_, _>>()?;
        if models.is_empty() {
            bail!("库里没有型号包含“{cam}”的设备");
        }
        f.model = Some(models.join("|"));
    }
    if let Some(t) = a["tag"].as_str().filter(|s| !s.trim().is_empty()) {
        let id: Option<i64> = c
            .query_row("SELECT id FROM tag WHERE name = ?1 COLLATE NOCASE", [t.trim()], |r| {
                r.get(0)
            })
            .optional()?;
        f.tag = Some(id.with_context(|| format!("没有叫“{t}”的标签"))?.to_string());
    }
    if let Some(n) = a["album"].as_str().filter(|s| !s.trim().is_empty()) {
        let id: Option<i64> = c
            .query_row(
                "SELECT id FROM collection WHERE name = ?1 COLLATE NOCASE",
                [n.trim()],
                |r| r.get(0),
            )
            .optional()?;
        f.album = Some(id.with_context(|| format!("没有叫“{n}”的相册"))?.to_string());
    }
    if let (Some(lat), Some(lon)) = (a["near"]["lat"].as_f64(), a["near"]["lon"].as_f64()) {
        let km = a["near"]["radius_km"].as_f64().unwrap_or(5.0).clamp(0.05, 2000.0);
        let dlat = km / 111.0;
        let dlon = km / (111.0 * lat.to_radians().cos().abs().max(0.01));
        f.bbox = Some(format!("{},{},{},{}", lon - dlon, lat - dlat, lon + dlon, lat + dlat));
    }
    let order = match a["order"].as_str() {
        Some("newest") => "a.taken_at_local DESC, a.id DESC",
        Some("best") => "a.favorite DESC, a.rating DESC, a.taken_at_local, a.id",
        _ => "a.taken_at_local, a.id",
    };
    Ok((f, order))
}

// ---------- prompts ----------

fn prompt_list() -> Vec<Value> {
    ai::PRESETS
        .iter()
        .map(|p| {
            json!({
                "name": format!("alight_{}", p.key),
                "title": format!("栖光：{}", p.label),
                "description": p.instructions,
                "arguments": [
                    { "name": "story_id", "description": "素材包 ID（留空用最新的）", "required": false },
                    { "name": "extra", "description": "补充要求", "required": false }
                ]
            })
        })
        .collect()
}

fn get_prompt(lib: &Library, s: &Settings, params: &Value) -> Result<Value> {
    let name = params["name"].as_str().unwrap_or("");
    let key = name.strip_prefix("alight_").context("unknown prompt")?;
    let preset = ai::preset(key);
    let c = lib.conn()?;
    let args = &params["arguments"];
    let id = match args["story_id"].as_str().and_then(|v| v.trim().parse::<i64>().ok()) {
        Some(id) => id,
        None => ai::list_stories(&c, 1)?.first().map(|x| x.id).context("还没有素材包")?,
    };
    let mut st = ai::story(&c, id)?;
    st.purpose = preset.key.to_string();
    let facts = ai::story_facts(&c, &st, &s.privacy)?;
    let mut body = ai::story_prompt(&st, &facts, args["extra"].as_str());
    body.push_str(&format!(
        "\n（需要看图时调用 get_story，story_id = {id}。完成后用 save_output 把结果存回栖光{}。）",
        if preset.key == "profile" {
            "，并把确定的画像条目逐条用 remember 记下"
        } else {
            ""
        }
    ));
    Ok(json!({
        "description": format!("{}：{}", preset.label, st.title),
        "messages": [{ "role": "user", "content": text(body) }]
    }))
}

// ---------- stdio bridge ----------

/// `alight-server mcp`: relay newline-delimited JSON-RPC between stdin/stdout and the running server.
pub fn stdio_bridge(url: &str, token: &str) -> Result<()> {
    let endpoint = format!("{}/mcp", url.trim_end_matches('/'));
    let agent = crate::ai::agent(true, Duration::from_secs(600));
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let id = serde_json::from_str::<Value>(&line)
            .ok()
            .and_then(|v| v.get("id").cloned());
        let reply = match agent
            .post(&endpoint)
            .header("Authorization", &format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .send(line.as_bytes())
        {
            Ok(r) if r.status() == 202 => None,
            Ok(mut r) => {
                let body = r.body_mut().read_to_string().unwrap_or_default();
                match serde_json::from_str::<Value>(&body) {
                    Ok(v) if v.get("jsonrpc").is_some() || v.is_array() => Some(v),
                    _ => id.clone().map(|id| json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32000, "message": format!("栖光返回 {}：{body}", r.status()) } })),
                }
            }
            Err(e) => id.clone().map(|id| {
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32000,
                    "message": format!("连不上栖光（{endpoint}）：请先运行 start.bat 启动栖光。{e}") } })
            }),
        };
        // Notifications never get an answer; errors without an id get the request's id.
        if let (Some(mut v), Some(id)) = (reply, id) {
            if v.get("id").is_some_and(|i| i.is_null()) {
                v["id"] = id;
            }
            writeln!(stdout, "{}", serde_json::to_string(&v)?)?;
            stdout.flush()?;
        }
    }
    Ok(())
}
