//! Projection daemon lifecycle contracts mirroring Python .

use crate::daemon_loop::DaemonLoop;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Mirrors Python `RecoveryReport` for startup recovery.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RecoveryReport {
    pub workspace_id: String,
    pub repaired_count: usize,
    pub scanned_count: usize,
    pub queues: Vec<String>,
    pub lane_rows: Vec<String>,
    pub checkpoints: Vec<String>,
    pub run_history: Vec<String>,
    pub dead_letters: Vec<String>,
    pub findings: Vec<String>,
}

/// Engine trait for projection operations.
pub trait ProjectionEngines: Send + Sync + std::fmt::Debug {}

/// Worker trait for projection operations.
pub trait ProjectionWorker: Send + Sync {}

/// Mirrors Python `ProjectionDaemonRuntime` contract.
#[derive(Debug)]
pub struct ProjectionDaemonRuntime<E: ProjectionEngines> {
    pub engines: Arc<E>,
    pub workspace_id: String,
    pub vault_root: String,
    pub poll_interval: Duration,
    inner: DaemonLoop,
    stop_flag: Arc<AtomicBool>,
    #[allow(dead_code)]
    instance_id: String,
}

impl<E: ProjectionEngines> ProjectionDaemonRuntime<E> {
    pub fn new(
        engines: Arc<E>,
        workspace_id: String,
        vault_root: String,
        poll_interval: Duration,
    ) -> Self {
        let instance_id = format!("projection-{}", uuid::Uuid::new_v4().simple());
        Self {
            engines,
            workspace_id,
            vault_root,
            poll_interval,
            inner: DaemonLoop::new(poll_interval.as_secs_f64()),
            stop_flag: Arc::new(AtomicBool::new(false)),
            instance_id,
        }
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::Release);
        self.inner.stop();
    }

    pub fn is_running(&self) -> bool {
        self.inner.is_running()
    }

    pub fn recover_startup_state(&self) -> RecoveryReport {
        RecoveryReport {
            workspace_id: self.workspace_id.clone(),
            ..Default::default()
        }
    }

    pub fn run(&self) -> Result<(), DaemonError> {
        self.inner.start();
        self.stop_flag.store(false, Ordering::Release);

        while self.inner.is_running() && !self.stop_flag.load(Ordering::Acquire) {
            std::thread::sleep(self.poll_interval);
        }

        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DaemonError {
    #[error("daemon stopped")]
    Stopped,
    #[error("startup recovery failed: {0}")]
    StartupRecovery(String),
    #[error("health heartbeat failed: {0}")]
    Heartbeat(String),
}

#[cfg(test)]
mod tests {
    use crate::daemon_loop::{DaemonLoop, ProjectionDaemon as DaemonLoopProjectionDaemon};

    #[test]
    fn projection_daemon_start_stop() {
        let daemon = DaemonLoopProjectionDaemon::new(10.0);
        daemon.start();
        assert!(daemon.is_running());
        daemon.stop();
        assert!(!daemon.is_running());
    }

    #[test]
    fn projection_daemon_max_iterations() {
        let loop_ = DaemonLoop::new(10.0).with_max_iterations(3);
        let count = loop_.run_pass(|| true);
        assert_eq!(count, 3);
    }
}
