//! Recursive `notify` watcher with a debounce thread.
//!
//! The watcher thread coalesces bursts (editors save atomically via temp file +
//! rename, producing several events) into one [`WatchBatch`] and forwards it over
//! a channel. The UI thread drains batches each event-loop tick and calls
//! [`crate::index::VaultIndex::apply_paths`], so no large IO happens on every
//! render tick.
//!
//! Failure to create/watch is returned as `Err(String)`; the app shows a
//! degraded notice and manual rescan (`r`) remains available.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use notify::{Event, EventKind, RecursiveMode, Watcher};

/// A coalesced set of changed paths (debounced).
#[derive(Debug, Clone)]
pub struct WatchBatch {
    pub paths: Vec<PathBuf>,
}

/// Handle to a running watcher. Dropping it stops and joins the thread.
pub struct WatcherHandle {
    rx: Receiver<WatchBatch>,
    stop: Arc<AtomicBool>,
    disconnected: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
    debounce: Duration,
}

impl WatcherHandle {
    pub fn debounce(&self) -> Duration {
        self.debounce
    }

    /// Non-blocking receive of the next batch.
    pub fn try_recv(&self) -> Option<WatchBatch> {
        self.rx.try_recv().ok()
    }

    /// True once the watcher thread has stopped (channel closed / backend error).
    pub fn is_disconnected(&self) -> bool {
        self.disconnected.load(Ordering::Relaxed)
    }
}

impl Drop for WatcherHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

/// Spawn a recursive watcher rooted at `root`, debouncing for `debounce`.
pub fn spawn(root: &Path, debounce: Duration) -> Result<WatcherHandle, String> {
    let (raw_tx, raw_rx) = mpsc::channel::<notify::Result<Event>>();
    let (batch_tx, batch_rx) = mpsc::channel::<WatchBatch>();
    let stop = Arc::new(AtomicBool::new(false));
    let disconnected = Arc::new(AtomicBool::new(false));

    let mut watcher = notify::recommended_watcher(move |res| {
        let _ = raw_tx.send(res);
    })
    .map_err(|err| format!("file watcher unavailable: {err}"))?;
    watcher
        .watch(root, RecursiveMode::Recursive)
        .map_err(|err| format!("cannot watch {}: {err}", root.display()))?;

    let stop_thread = Arc::clone(&stop);
    let disconnected_thread = Arc::clone(&disconnected);
    let debounce = debounce.max(Duration::from_millis(10));

    let join = thread::spawn(move || {
        // Keep the watcher alive for the lifetime of the thread.
        let _watcher = watcher;
        while !stop_thread.load(Ordering::Relaxed) {
            match raw_rx.recv_timeout(Duration::from_millis(200)) {
                Ok(Ok(event)) => {
                    let mut paths: BTreeSet<PathBuf> = BTreeSet::new();
                    if !matches!(event.kind, EventKind::Access(_)) {
                        paths.extend(event.paths);
                    }
                    // Keep collecting until the backend has been quiet for one
                    // full debounce window.
                    loop {
                        match raw_rx.recv_timeout(debounce) {
                            Ok(Ok(ev)) => {
                                if !matches!(ev.kind, EventKind::Access(_)) {
                                    paths.extend(ev.paths);
                                }
                            }
                            Ok(Err(_)) => {}
                            Err(RecvTimeoutError::Timeout) => break,
                            Err(RecvTimeoutError::Disconnected) => {
                                disconnected_thread.store(true, Ordering::Relaxed);
                                return;
                            }
                        }
                    }
                    if !paths.is_empty() {
                        let batch = WatchBatch {
                            paths: paths.into_iter().collect(),
                        };
                        if batch_tx.send(batch).is_err() {
                            return;
                        }
                    }
                }
                Ok(Err(_)) => {}
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    disconnected_thread.store(true, Ordering::Relaxed);
                    return;
                }
            }
        }
        disconnected_thread.store(true, Ordering::Relaxed);
    });

    Ok(WatcherHandle {
        rx: batch_rx,
        stop,
        disconnected,
        join: Some(join),
        debounce,
    })
}
