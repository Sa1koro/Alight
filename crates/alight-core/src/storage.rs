//! Where the library folder (database + thumbnail cache) lives, and moving it elsewhere.
//!
//! Resolution order: `--library` on the command line, then the `ALIGHT_LIBRARY` environment
//! variable, then `alight.json` next to the program, then `library-data` next to the program.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::library::Library;

pub const CONFIG_FILE: &str = "alight.json";

#[derive(Serialize, Deserialize, Default)]
struct Config {
    library: Option<PathBuf>,
}

fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn config_path() -> PathBuf {
    exe_dir().join(CONFIG_FILE)
}

fn configured() -> Option<PathBuf> {
    let bytes = std::fs::read(config_path()).ok()?;
    serde_json::from_slice::<Config>(&bytes).ok()?.library
}

/// The library folder to open and what chose it: "cli", "env", "config" or "default".
pub fn resolve_library_dir(cli: Option<PathBuf>) -> (PathBuf, &'static str) {
    if let Some(p) = cli {
        return (p, "cli");
    }
    if let Some(p) = std::env::var_os("ALIGHT_LIBRARY").filter(|v| !v.is_empty()) {
        return (PathBuf::from(p), "env");
    }
    if let Some(p) = configured() {
        return (p, "config");
    }
    (exe_dir().join("library-data"), "default")
}

#[derive(Serialize)]
pub struct StorageInfo {
    pub dir: String,
    pub db_bytes: u64,
    pub cache_bytes: u64,
    pub cache_files: u64,
    pub free_bytes: Option<u64>,
    pub config_file: String,
    /// Library folder the config file points at, when it differs from the one in use
    /// (a move that takes effect after restarting).
    pub next_dir: Option<String>,
}

fn dir_size(dir: &Path) -> (u64, u64) {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .fold((0, 0), |(b, n), e| {
            (b + e.metadata().map(|m| m.len()).unwrap_or(0), n + 1)
        })
}

impl Library {
    pub fn storage_info(&self) -> Result<StorageInfo> {
        let db_bytes = ["library.db", "library.db-wal", "library.db-shm"]
            .iter()
            .filter_map(|f| std::fs::metadata(self.dir.join(f)).ok())
            .map(|m| m.len())
            .sum();
        let (cache_bytes, cache_files) = dir_size(&self.cache_dir);
        let here = std::fs::canonicalize(&self.dir).unwrap_or(self.dir.clone());
        let next_dir = configured()
            .filter(|p| std::fs::canonicalize(p).unwrap_or(p.clone()) != here)
            .map(|p| p.to_string_lossy().into_owned());
        Ok(StorageInfo {
            dir: crate::library::strip_verbatim(&here).to_string_lossy().into_owned(),
            db_bytes,
            cache_bytes,
            cache_files,
            free_bytes: crate::volume::free_space(&self.dir),
            config_file: config_path().to_string_lossy().into_owned(),
            next_dir,
        })
    }

    /// Copy the database, thumbnail cache and AI models to `dest` (which must be empty or new), then point
    /// `alight.json` at it. Takes effect after a restart; the old folder is left untouched so the
    /// user can delete it once the new one works. Runs as a progress task, like a scan.
    pub fn copy_library_to(&self, dest: &Path) -> Result<()> {
        if dest.exists() && std::fs::read_dir(dest)?.next().is_some() {
            bail!("目标文件夹不是空的：{}", dest.display());
        }
        let here = std::fs::canonicalize(&self.dir)?;
        std::fs::create_dir_all(dest).with_context(|| format!("无法创建 {}", dest.display()))?;
        let dest = std::fs::canonicalize(dest)?;
        if dest.starts_with(&here) {
            bail!("不能移到当前库目录里面");
        }
        let p = &self.progress;
        // A consistent snapshot of the database, WAL included.
        p.set_stage("复制数据库", 0);
        let db_dest = dest.join("library.db");
        self.conn()?
            .execute("VACUUM INTO ?1", [db_dest.to_string_lossy().as_ref()])
            .context("复制数据库失败")?;

        let files: Vec<PathBuf> = [&self.cache_dir, &self.models_dir]
            .into_iter()
            .flat_map(walkdir::WalkDir::new)
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
            .map(|e| e.into_path())
            .collect();
        p.set_stage("复制缩略图和模型", files.len() as u64);
        for f in &files {
            if p.cancelled() {
                bail!("已取消。新位置里复制了一半的文件可以直接删除，当前库目录没有变化");
            }
            let rel = f.strip_prefix(&self.dir).unwrap_or(f);
            let out = dest.join(rel);
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(f, &out).with_context(|| format!("复制 {} 失败", f.display()))?;
            p.inc(1);
        }
        let cfg = Config {
            library: Some(crate::library::strip_verbatim(&dest)),
        };
        std::fs::write(config_path(), serde_json::to_vec_pretty(&cfg)?)
            .with_context(|| format!("无法写入 {}", config_path().display()))?;
        p.note(format!(
            "库目录已复制到 {}，重启栖光后生效。确认一切正常后，可以手动删除旧目录 {}",
            dest.display(),
            self.dir.display()
        ));
        Ok(())
    }
}
