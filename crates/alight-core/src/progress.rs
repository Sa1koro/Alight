use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

use serde::Serialize;

/// Shared progress of the indexing pipeline, read by the UI.
#[derive(Default)]
pub struct Progress {
    running: AtomicBool,
    cancel: AtomicBool,
    stage: Mutex<String>,
    done: AtomicU64,
    total: AtomicU64,
    last_error: Mutex<Option<String>>,
    log: Mutex<Vec<String>>,
}

#[derive(Serialize)]
pub struct ProgressSnapshot {
    pub running: bool,
    pub stage: String,
    pub done: u64,
    pub total: u64,
    pub last_error: Option<String>,
    pub log: Vec<String>,
}

impl Progress {
    pub fn try_start(&self) -> bool {
        let ok = self
            .running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok();
        if ok {
            self.cancel.store(false, Ordering::SeqCst);
            *self.last_error.lock().unwrap() = None;
            self.log.lock().unwrap().clear();
        }
        ok
    }
    pub fn finish(&self) {
        self.set_stage("idle", 0);
        self.running.store(false, Ordering::SeqCst);
    }
    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
    pub fn set_stage(&self, stage: &str, total: u64) {
        *self.stage.lock().unwrap() = stage.to_string();
        self.total.store(total, Ordering::SeqCst);
        self.done.store(0, Ordering::SeqCst);
    }
    pub fn add_total(&self, n: u64) {
        self.total.fetch_add(n, Ordering::SeqCst);
    }
    pub fn inc(&self, n: u64) {
        self.done.fetch_add(n, Ordering::SeqCst);
    }
    pub fn error(&self, msg: String) {
        tracing::warn!("{msg}");
        *self.last_error.lock().unwrap() = Some(msg);
    }
    pub fn note(&self, msg: String) {
        tracing::info!("{msg}");
        let mut log = self.log.lock().unwrap();
        log.push(msg);
        if log.len() > 50 {
            log.remove(0);
        }
    }
    pub fn snapshot(&self) -> ProgressSnapshot {
        ProgressSnapshot {
            running: self.running.load(Ordering::SeqCst),
            stage: self.stage.lock().unwrap().clone(),
            done: self.done.load(Ordering::SeqCst),
            total: self.total.load(Ordering::SeqCst),
            last_error: self.last_error.lock().unwrap().clone(),
            log: self.log.lock().unwrap().clone(),
        }
    }
}
