//! Lets a file operation run while indexing is in progress.
//!
//! A file operation (`ops`, `purge`) holds the gate exclusively from start to end.
//! Background work that opens the user's files (scan, metadata, thumbnails, hashing)
//! holds it shared only for a short slice at a time and steps aside as soon as an
//! operation is waiting. So a move never happens while a background reader has one of
//! its files open (on Windows an open handle can make the rename fail), and the user
//! does not have to wait hours for a scan to finish before tidying up.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::Duration;

use anyhow::Result;
use rayon::prelude::*;

#[derive(Default)]
pub struct OpsGate {
    lock: RwLock<()>,
    waiting: AtomicUsize,
}

impl OpsGate {
    /// For a file operation. Waits for the background slice in progress, not for the whole task.
    pub(crate) fn exclusive(&self) -> Result<RwLockWriteGuard<'_, ()>> {
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let guard = self.lock.write();
        self.waiting.fetch_sub(1, Ordering::SeqCst);
        guard.map_err(|_| anyhow::anyhow!("文件操作异常中断，请重新启动后重试"))
    }

    /// For one slice of background work. Waits while an operation is waiting or running,
    /// so a stream of slices can never starve it.
    pub(crate) fn shared(&self) -> RwLockReadGuard<'_, ()> {
        loop {
            while self.wanted() {
                std::thread::sleep(Duration::from_millis(20));
            }
            let guard = self.lock.read().unwrap_or_else(|e| e.into_inner());
            if !self.wanted() {
                return guard;
            }
        }
    }

    /// An operation is waiting: finish the current item and release the gate.
    pub(crate) fn wanted(&self) -> bool {
        self.waiting.load(Ordering::SeqCst) > 0
    }

    /// Run `work` over `items` in parallel slices, each under a shared hold. Items not yet
    /// started when an operation asks for the gate are put back and run after it. `done`
    /// receives each slice's results (index into `items`, result) outside the hold.
    pub(crate) fn sliced<T, R>(
        &self,
        items: &[T],
        slice: usize,
        cancelled: impl Fn() -> bool,
        work: impl Fn(&T) -> R + Sync,
        mut done: impl FnMut(Vec<(usize, R)>) -> Result<()>,
    ) -> Result<()>
    where
        T: Sync,
        R: Send,
    {
        let mut queue: VecDeque<usize> = (0..items.len()).collect();
        while !queue.is_empty() && !cancelled() {
            let take: Vec<usize> = queue.drain(..slice.min(queue.len())).collect();
            let results: Vec<(usize, Option<R>)> = {
                let _shared = self.shared();
                take.par_iter()
                    .map(|&i| (i, (!self.wanted()).then(|| work(&items[i]))))
                    .collect()
            };
            let mut finished = Vec::with_capacity(results.len());
            let mut later = Vec::new();
            for (i, r) in results {
                match r {
                    Some(r) => finished.push((i, r)),
                    None => later.push(i),
                }
            }
            for i in later.into_iter().rev() {
                queue.push_front(i);
            }
            done(finished)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    #[test]
    fn an_operation_gets_in_between_slices_and_nothing_is_lost() {
        let gate = Arc::new(OpsGate::default());
        let op_ran = Arc::new(AtomicBool::new(false));
        let items: Vec<u32> = (0..400).collect();
        let mut seen = Vec::new();
        let mut op = None;
        gate.sliced(
            &items,
            16,
            || false,
            |&n| {
                std::thread::sleep(Duration::from_millis(1));
                n
            },
            |results| {
                if op.is_none() {
                    let (gate, op_ran) = (gate.clone(), op_ran.clone());
                    op = Some(std::thread::spawn(move || {
                        let _g = gate.exclusive().unwrap();
                        op_ran.store(true, Ordering::SeqCst);
                    }));
                    // Give the operation time to queue up behind the next slice.
                    std::thread::sleep(Duration::from_millis(50));
                }
                seen.extend(results.into_iter().map(|(_, n)| n));
                Ok(())
            },
        )
        .unwrap();
        op.unwrap().join().unwrap();
        assert!(op_ran.load(Ordering::SeqCst));
        seen.sort();
        assert_eq!(seen, items);
    }
}
