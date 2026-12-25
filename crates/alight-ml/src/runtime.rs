//! ONNX Runtime, loaded from a library file when it is first needed.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{anyhow, Context, Result};
use ort::environment::Environment;
use ort::ep;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;

/// Shared by all models. A process can load ONNX Runtime only once, so this is never dropped.
pub struct Runtime {
    env: Environment,
}

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

/// ort's errors borrow or carry values that anyhow cannot hold.
pub(crate) fn err(e: impl std::fmt::Display) -> anyhow::Error {
    anyhow!("{e}")
}

/// File names of the runtime on this system. The first is the runtime, the rest it loads itself.
pub const LIBRARIES: &[&str] = if cfg!(windows) {
    &["onnxruntime.dll", "DirectML.dll"]
} else {
    &["libonnxruntime.so"]
};

impl Runtime {
    /// The runtime in `dir`; later calls return the one already loaded.
    pub fn load(dir: &Path) -> Result<&'static Runtime> {
        if let Some(r) = RUNTIME.get() {
            return Ok(r);
        }
        // Windows has an older DirectML of its own, which would be found first by name.
        for name in &LIBRARIES[1..] {
            let p: PathBuf = dir.join(name);
            ort::util::preload_dylib(p.as_os_str()).map_err(|e| anyhow!("无法加载 {}：{e}", p.display()))?;
        }
        let main = dir.join(LIBRARIES[0]);
        let env = ort::environment::init_from(&main)
            .map_err(|e| anyhow!("无法加载 {}：{e}", main.display()))?
            .with_name("alight")
            .with_telemetry(false)
            .build()
            .map_err(err)
            .context("ONNX Runtime 启动失败")?;
        Ok(RUNTIME.get_or_init(|| Runtime { env }))
    }

    /// Open a model. With `gpu`, the graphics card is used if there is one that can; the second
    /// value says whether it is. `sizes` fixes named dimensions, which the GPU needs to be fast.
    pub(crate) fn open(&self, model: &Path, gpu: bool, sizes: &[(&str, i64)]) -> Result<(Session, bool)> {
        if gpu && cfg!(windows) {
            match self.session(model, true, sizes) {
                Ok(s) => return Ok((s, true)),
                Err(e) => tracing::warn!("no GPU for {}: {e:#}", model.display()),
            }
        }
        Ok((self.session(model, false, sizes)?, false))
    }

    fn session(&self, model: &Path, gpu: bool, sizes: &[(&str, i64)]) -> Result<Session> {
        // Half of the cores: this runs in the background while the user does other things.
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).div_ceil(2);
        let mut b = Session::builder(&self.env)
            .map_err(err)?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(err)?
            .with_intra_threads(threads)
            .map_err(err)?
            .with_intra_op_spinning(false)
            .map_err(err)?;
        for (name, size) in sizes {
            b = b.with_dimension_override(name, *size).map_err(err)?;
        }
        if gpu {
            // DirectML works on one run at a time and plans its own memory.
            b = b
                .with_memory_pattern(false)
                .map_err(err)?
                .with_parallel_execution(false)
                .map_err(err)?
                .with_execution_providers([ep::DirectML::default()
                    .with_performance_preference(ep::directml::PerformancePreference::HighPerformance)
                    .build()
                    .error_on_failure()])
                .map_err(err)?;
        }
        b.commit_from_file(model)
            .map_err(err)
            .with_context(|| format!("无法打开模型 {}", model.display()))
    }
}
