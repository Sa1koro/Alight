//! Downloading what local AI needs: ONNX Runtime and models, into the library folder.
//! Nothing is fetched before the user turns a feature on.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component as Part, Path, PathBuf};
use std::time::Duration;

use alight_core::Library;
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{map, proxy};

pub const HUGGING_FACE: &str = "https://huggingface.co";

#[derive(Debug, Clone, Copy, Serialize)]
pub struct ClipModel {
    pub id: &'static str,
    pub name: &'static str,
    pub note: &'static str,
    /// Download size in MB, roughly.
    pub mb: u32,
}

/// Multilingual ones only: people search in Chinese. All from Immich's collection.
pub const CLIP_MODELS: &[ClipModel] = &[
    ClipModel {
        id: "ViT-B-16-SigLIP2__webli",
        name: "标准",
        note: "速度快，适合大多数电脑",
        mb: 1500,
    },
    ClipModel {
        id: "ViT-L-16-SigLIP2-256__webli",
        name: "精细",
        note: "找得更准，识别要慢几倍",
        mb: 3600,
    },
    ClipModel {
        id: "ViT-SO400M-16-SigLIP2-384__webli",
        name: "最好",
        note: "最准，建议有 8 GB 显存",
        mb: 4600,
    },
];

/// Files packed in a Python wheel, which is a zip file; versions and checksums are fixed here.
struct Wheel {
    dir: &'static str,
    url: &'static str,
    sha256: &'static str,
    files: &'static [(&'static str, &'static str)],
}

#[cfg(windows)]
const RUNTIME: Wheel = Wheel {
    dir: "runtime-directml-1.24.4",
    url: "https://files.pythonhosted.org/packages/60/53/2bd2696fac19cf8ca55496a0bcfe431f3aff9579eabbb0e231dc238acf6f/onnxruntime_directml-1.24.4-cp313-cp313-win_amd64.whl",
    sha256: "2f1031cb2281e5b27cca9efe0b9399317c7286e4d226f7a79d4ab79bbd94d19e",
    files: &[
        ("onnxruntime/capi/onnxruntime.dll", "onnxruntime.dll"),
        ("onnxruntime/capi/DirectML.dll", "DirectML.dll"),
    ],
};
#[cfg(not(windows))]
const RUNTIME: Wheel = Wheel {
    dir: "runtime-1.32.0",
    url: "https://files.pythonhosted.org/packages/92/74/1f7c51522822e93aa91f633ebcd75688e2deebeca5901b2e6da8a8c5ad7c/onnxruntime-1.32.0-cp313-cp313-manylinux_2_28_x86_64.whl",
    sha256: "02ea12a28c069ea8510093d95a7f6ff8126bfd9fc5c0d3381c03b80fb2b424ba",
    files: &[("onnxruntime/capi/libonnxruntime.so.1.32.0", "libonnxruntime.so")],
};

const OCR: Wheel = Wheel {
    dir: "text-ppocrv6-small",
    url: "https://files.pythonhosted.org/packages/95/6b/9867b4316ef83931a631470c9a79145a4f1206866085363b012b7bf58c75/rapidocr-3.10.1-py3-none-any.whl",
    sha256: "2ee479ab844a802aaffb22b8dd3ae05b5a5f73094578cfdd533c16bf8431a31d",
    files: &[
        ("rapidocr/models/PP-OCRv6_det_small.onnx", "det.onnx"),
        ("rapidocr/models/PP-OCRv6_rec_small.onnx", "rec.onnx"),
    ],
};

/// Something that can be installed. `dir` names it on disk and in the results.
#[derive(Debug, Clone, PartialEq)]
pub enum Component {
    Runtime,
    Text,
    Faces,
    Clip(String),
}

/// Written last: a folder without it is incomplete.
const READY: &str = "ready";

impl Component {
    fn folder(&self) -> String {
        match self {
            Component::Runtime => RUNTIME.dir.into(),
            Component::Text => OCR.dir.into(),
            Component::Faces => "faces-buffalo_l".into(),
            Component::Clip(id) => format!("clip-{id}"),
        }
    }
    pub fn title(&self) -> &'static str {
        match self {
            Component::Runtime => "运行库",
            Component::Text => "文字识别模型",
            Component::Faces => "人脸模型",
            Component::Clip(_) => "图片搜索模型",
        }
    }
    pub fn dir(&self, lib: &Library) -> PathBuf {
        lib.models_dir.join(self.folder())
    }
    pub fn installed(&self, lib: &Library) -> bool {
        self.dir(lib).join(READY).is_file()
    }
}

/// Where downloads report to and learn that they should stop.
pub trait Watch {
    fn progress(&self, done: u64, total: u64);
    fn stop(&self) -> bool;
}

/// Raised to leave a download when it is no longer wanted.
#[derive(Debug)]
pub struct Stopped;
impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("已停止")
    }
}
impl std::error::Error for Stopped {}

/// `hub` is Hugging Face or a mirror of it.
pub fn install(lib: &Library, what: &Component, hub: &str, watch: &dyn Watch) -> Result<()> {
    if what.installed(lib) {
        return Ok(());
    }
    let dir = what.dir(lib);
    std::fs::create_dir_all(&dir)?;
    let net = Net::new(lib)?;
    match what {
        Component::Runtime => net.wheel(&RUNTIME, &dir, watch)?,
        Component::Text => net.wheel(&OCR, &dir, watch)?,
        Component::Faces => net.repository(hub, "buffalo_l", &dir, watch)?,
        Component::Clip(id) => net.repository(hub, id, &dir, watch)?,
    }
    std::fs::write(dir.join(READY), b"")?;
    Ok(())
}

/// Delete downloaded parts and models that are not in `keep`. Only in our own models folder.
pub fn remove_others(lib: &Library, keep: &[Component]) -> Result<u64> {
    let keep: Vec<String> = keep.iter().map(|c| c.folder()).collect();
    let mut freed = 0;
    let Ok(entries) = std::fs::read_dir(&lib.models_dir) else {
        return Ok(0);
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let ours = ["runtime-", "text-", "faces-", "clip-"]
            .iter()
            .any(|p| name.starts_with(p));
        if !ours || !e.file_type()?.is_dir() || keep.contains(&name) {
            continue;
        }
        freed += map::file_sizes(&e.path()).iter().sum::<u64>();
        std::fs::remove_dir_all(e.path()).with_context(|| format!("无法删除 {}", e.path().display()))?;
    }
    Ok(freed)
}

struct Net {
    /// The proxy setting, shared with the map.
    proxy: String,
}

struct Item {
    url: String,
    /// Relative to the target folder.
    path: PathBuf,
    size: u64,
    sha256: Option<String>,
}

impl Net {
    fn new(lib: &Library) -> Result<Net> {
        Ok(Net {
            proxy: map::load(lib)?.proxy,
        })
    }

    fn get(&self, url: &str, from: u64) -> Result<ureq::http::Response<ureq::Body>> {
        let agent = map::new_agent(&proxy::route(&self.proxy, url), None)?;
        let mut req = agent.get(url).header("Accept-Encoding", "identity");
        if from > 0 {
            req = req.header("Range", format!("bytes={from}-"));
        }
        let host = url.split('/').nth(2).unwrap_or(url);
        let resp = req.call().map_err(|e| anyhow!("连接 {host} 失败：{e}"))?;
        match resp.status().as_u16() {
            200 | 206 | 416 => Ok(resp),
            s => bail!("{host} 返回 {s}"),
        }
    }

    fn wheel(&self, w: &Wheel, dir: &Path, watch: &dyn Watch) -> Result<()> {
        let item = Item {
            url: w.url.into(),
            path: "download.whl".into(),
            size: 0,
            sha256: Some(w.sha256.into()),
        };
        let file = dir.join(&item.path);
        self.fetch(&item, dir, &mut |done, total| watch.progress(done, total), watch)?;
        let mut zip = zip::ZipArchive::new(File::open(&file)?)?;
        for (from, to) in w.files {
            let mut src = zip.by_name(from).with_context(|| format!("下载的文件里没有 {from}"))?;
            std::io::copy(&mut src, &mut File::create(dir.join(to))?)?;
        }
        drop(zip);
        std::fs::remove_file(&file)?;
        Ok(())
    }

    fn repository(&self, hub: &str, name: &str, dir: &Path, watch: &dyn Watch) -> Result<()> {
        let hub = hub.trim_end_matches('/');
        let list = self
            .get(
                &format!("{hub}/api/models/immich-app/{name}/tree/main?recursive=true"),
                0,
            )?
            .body_mut()
            .read_to_string()
            .context("模型文件列表读不到")?;
        let items = files_of(
            &serde_json::from_str(&list).context("模型文件列表的格式不对")?,
            |p| format!("{hub}/immich-app/{name}/resolve/main/{p}"),
        )?;
        let total: u64 = items.iter().map(|i| i.size).sum();
        let mut before = 0;
        for i in &items {
            self.fetch(i, dir, &mut |done, _| watch.progress(before + done, total), watch)?;
            before += i.size;
        }
        Ok(())
    }

    /// One file, continued where it stopped last time and checked at the end.
    fn fetch(&self, item: &Item, dir: &Path, report: &mut dyn FnMut(u64, u64), watch: &dyn Watch) -> Result<()> {
        let out = dir.join(&item.path);
        if out.is_file() {
            // Only checked files get their final name.
            return Ok(());
        }
        if let Some(d) = out.parent() {
            std::fs::create_dir_all(d)?;
        }
        let mut part = out.clone().into_os_string();
        part.push(".part");
        let part = PathBuf::from(part);
        let mut tries = 0;
        loop {
            let before = std::fs::metadata(&part).map_or(0, |m| m.len());
            match self.transfer(item, &part, report, watch) {
                Ok(()) => break,
                Err(e) if e.is::<Stopped>() => return Err(e),
                Err(e) => {
                    // As long as something arrives, a connection that breaks is no reason to give up.
                    let after = std::fs::metadata(&part).map_or(0, |m| m.len());
                    tries = if after > before { 0 } else { tries + 1 };
                    if tries >= 3 {
                        return Err(e);
                    }
                    tracing::warn!("download interrupted, trying again: {e:#}");
                    for _ in 0..10 * (tries + 1) {
                        if watch.stop() {
                            return Err(Stopped.into());
                        }
                        std::thread::sleep(Duration::from_millis(200));
                    }
                }
            }
        }
        if let Some(want) = &item.sha256 {
            if !sha256_of(&part)?.eq_ignore_ascii_case(want) {
                std::fs::remove_file(&part)?;
                bail!("下载的文件不完整或被改动过，请重试");
            }
        }
        std::fs::rename(&part, &out)?;
        Ok(())
    }

    fn transfer(&self, item: &Item, part: &Path, report: &mut dyn FnMut(u64, u64), watch: &dyn Watch) -> Result<()> {
        let mut file = File::options().create(true).append(true).open(part)?;
        let mut have = file.seek(SeekFrom::End(0))?;
        if item.size > 0 && have == item.size {
            return Ok(());
        }
        let mut resp = self.get(&item.url, have)?;
        match resp.status().as_u16() {
            // Nothing left to send; the checksum decides.
            416 => return Ok(()),
            206 => {}
            _ => {
                file.set_len(0)?;
                have = 0;
            }
        }
        let rest = resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
        let total = if item.size > 0 {
            item.size
        } else {
            rest.map_or(0, |r| have + r)
        };
        let mut body = resp.body_mut().with_config().limit(u64::MAX).reader();
        let mut buf = vec![0u8; 256 << 10];
        loop {
            if watch.stop() {
                return Err(Stopped.into());
            }
            report(have, total);
            let n = body.read(&mut buf).context("下载中断")?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n]).context("写不进库目录，磁盘可能满了")?;
            have += n as u64;
        }
        ensure!(total == 0 || have == total, "下载中断");
        Ok(())
    }
}

/// The files to download from a repository listing. Variants for other hardware are left out.
fn files_of(list: &serde_json::Value, url: impl Fn(&str) -> String) -> Result<Vec<Item>> {
    let mut out = Vec::new();
    for f in list.as_array().context("模型文件列表的格式不对")? {
        let path = f["path"].as_str().unwrap_or_default();
        let wanted = path.starts_with("visual/")
            || path.starts_with("textual/")
            || path.starts_with("detection/")
            || path.starts_with("recognition/")
            || path == "config.json";
        let other = path.contains("rknpu") || path.contains("fp16") || path.ends_with(".armnn");
        if f["type"] != "file" || !wanted || other {
            continue;
        }
        let rel = Path::new(path);
        ensure!(
            rel.components().all(|c| matches!(c, Part::Normal(_))) && !path.contains(['\\', ':', '?', '#']),
            "模型文件列表里有不安全的路径"
        );
        out.push(Item {
            url: url(path),
            path: rel.into(),
            size: f["size"].as_u64().unwrap_or(0),
            sha256: f["lfs"]["oid"]
                .as_str()
                .map(|s| s.trim_start_matches("sha256:").to_string()),
        });
    }
    ensure!(!out.is_empty(), "没有找到模型文件");
    Ok(out)
}

fn sha256_of(path: &Path) -> Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Space each installed part takes, by folder name.
pub fn sizes(lib: &Library, parts: &[Component]) -> HashMap<String, u64> {
    parts
        .iter()
        .filter(|c| c.installed(lib))
        .map(|c| (c.folder(), map::file_sizes(&c.dir(lib)).iter().sum()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn picks_files_from_a_listing() {
        let ok = json!([
            { "type": "directory", "path": "visual" },
            { "type": "file", "path": "README.md", "size": 5 },
            { "type": "file", "path": "config.json", "size": 7 },
            { "type": "file", "path": "visual/model.onnx", "size": 9, "lfs": { "oid": "ab" } },
            { "type": "file", "path": "visual/fp16/model.armnn", "size": 9 },
            { "type": "file", "path": "textual/rknpu/rk3588/model.rknn", "size": 9 },
        ]);
        let items = files_of(&ok, |p| format!("u/{p}")).unwrap();
        let got: Vec<_> = items
            .iter()
            .map(|i| (i.url.as_str(), i.size, i.sha256.as_deref()))
            .collect();
        assert_eq!(
            got,
            [("u/config.json", 7, None), ("u/visual/model.onnx", 9, Some("ab"))]
        );
        for bad in ["visual/../../x", "visual/a\\..\\b", "visual/c:x"] {
            assert!(files_of(&json!([{ "type": "file", "path": bad }]), |p| p.into()).is_err());
        }
        assert!(files_of(&json!([]), |p| p.into()).is_err());
    }
}
