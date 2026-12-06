//! Autosave: serialise on the UI thread, write on a worker thread.
//!
//! `serde_json` conversion of a notebook is fast and allocation-only, so it stays on the UI
//! thread (removing any chance of writing a half-edited document). The filesystem work — which
//! can block on a slow disk — happens on a dedicated thread.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::Duration;

use serde_json::Value;

/// Result of one background write, drained by the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveOutcome {
    Saved { path: PathBuf },
    Failed { path: PathBuf, message: String },
}

/// Handle to the saver thread.
pub struct Saver {
    tx: Sender<(PathBuf, Value)>,
    rx: Receiver<SaveOutcome>,
}

impl Saver {
    pub fn new() -> Self {
        let (tx, job_rx) = std::sync::mpsc::channel::<(PathBuf, Value)>();
        let (outcome_tx, rx) = std::sync::mpsc::channel::<SaveOutcome>();
        let spawned = std::thread::Builder::new()
            .name("storage-saver".into())
            .spawn(move || {
                while let Ok((path, value)) = job_rx.recv() {
                    let outcome = match super::ipynb::save_value(&path, &value) {
                        Ok(()) => SaveOutcome::Saved { path },
                        Err(error) => SaveOutcome::Failed {
                            path,
                            message: error.to_string(),
                        },
                    };
                    if outcome_tx.send(outcome).is_err() {
                        break;
                    }
                }
            });
        if let Err(error) = spawned {
            tracing::error!("could not start the saver thread: {error}");
        }
        Self { tx, rx }
    }

    /// Queue a snapshot for writing. Silently ignored if the saver thread is gone.
    pub fn submit(&self, path: PathBuf, value: Value) {
        if self.tx.send((path, value)).is_err() {
            tracing::warn!("saver thread is not running; snapshot dropped");
        }
    }

    /// Collect finished writes without blocking.
    pub fn poll(&self) -> Vec<SaveOutcome> {
        let mut outcomes = Vec::new();
        loop {
            match self.rx.try_recv() {
                Ok(outcome) => outcomes.push(outcome),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        outcomes
    }
}

impl Default for Saver {
    fn default() -> Self {
        Self::new()
    }
}

/// Decide whether a notebook should be autosaved now.
///
/// Autosave only touches files that already have a path, are dirty, are not being executed, and
/// whose last edit is older than the debounce interval.
pub fn autosave_due(
    dirty: bool,
    has_path: bool,
    kernel_busy: bool,
    since_edit: Option<Duration>,
    interval: Duration,
) -> bool {
    if !dirty || !has_path || kernel_busy {
        return false;
    }
    since_edit.is_some_and(|elapsed| elapsed >= interval)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autosave_requires_dirty_saved_idle_notebook() {
        let interval = Duration::from_secs(10);
        let elapsed = Some(Duration::from_secs(11));
        assert!(autosave_due(true, true, false, elapsed, interval));
        assert!(!autosave_due(false, true, false, elapsed, interval));
        assert!(!autosave_due(true, false, false, elapsed, interval));
        assert!(!autosave_due(true, true, true, elapsed, interval));
        assert!(!autosave_due(
            true,
            true,
            false,
            Some(Duration::from_secs(2)),
            interval
        ));
        assert!(!autosave_due(true, true, false, None, interval));
    }

    #[test]
    fn saver_writes_a_queued_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auto.ipynb");
        let saver = Saver::new();
        saver.submit(path.clone(), serde_json::json!({"nbformat": 4, "cells": []}));

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut outcomes = Vec::new();
        while std::time::Instant::now() < deadline && outcomes.is_empty() {
            outcomes = saver.poll();
            if outcomes.is_empty() {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        assert_eq!(outcomes, vec![SaveOutcome::Saved { path: path.clone() }]);
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.contains("\"nbformat\""));
    }
}
