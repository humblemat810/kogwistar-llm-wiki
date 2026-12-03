//! Maintenance daemon lifecycle contracts mirroring Python .

use crate::daemon_loop::DaemonLoop;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Mirrors Python `MaintenanceControlState` for daemon control plane.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct MaintenanceControlState {
    pub enabled: bool,
    pub request_enabled: bool,
    pub background_enabled: bool,
    pub profile: Option<String>,
    pub profile_ladder: Vec<ProfileLadderLevel>,
    pub profile_ladder_configured: bool,
    pub budget: Option<BudgetConfig>,
    pub status_reason: Option<String>,
    pub updated_by: Option<String>,
}

impl MaintenanceControlState {
    pub fn changed(
        &self,
        request_enabled: bool,
        background_enabled: bool,
        status_reason: &str,
        updated_by: &str,
    ) -> Self {
        let mut new = self.clone();
        new.request_enabled = request_enabled;
        new.background_enabled = background_enabled;
        new.status_reason = Some(status_reason.to_string());
        new.updated_by = Some(updated_by.to_string());
        new
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ProfileLadderLevel {
    pub name: String,
    pub provider: String,
    pub model: String,
    pub profile: String,
    pub budget: Option<BudgetConfig>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct BudgetConfig {
    pub max_call_tokens: u64,
    pub max_embed_tokens: u64,
    pub max_total_tokens: u64,
    pub call_price_per_million: u64,
    pub embed_price_per_million: u64,
}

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
    pub repaired_lane_projections: Vec<RepairedLaneProjection>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RepairedLaneProjection {
    pub namespace: String,
    pub repaired_count: usize,
    pub scanned_count: usize,
}

/// Mirrors Python `ProviderResolver` trait.
pub trait ProviderResolver: Send + Sync + std::fmt::Debug {
    fn resolve(&self) -> WorkflowProviderSettings;
}

/// Mirrors Python `WorkerFactory` trait.
pub trait WorkerFactory: Send + Sync {
    type Engine: Send + Sync;
    type Worker: Send + Sync;
    fn create(
        &self,
        engines: Arc<Self::Engine>,
        provider_settings: WorkflowProviderSettings,
        fair_scheduling: bool,
    ) -> Box<dyn MaintenanceWorker>;
}

/// Mirrors Python `WorkflowProviderSettings`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct WorkflowProviderSettings {
    pub provider: String,
    pub model: String,
    pub profile: String,
}

/// Engine trait for maintenance operations.
pub trait MaintenanceEngines: Send + Sync + std::fmt::Debug {}

/// Worker trait for maintenance operations.
pub trait MaintenanceWorker: Send + Sync {}

/// Mirrors Python `MaintenanceDaemonRuntime` contract.
#[derive(Debug)]
pub struct MaintenanceDaemonRuntime<
    E: MaintenanceEngines,
    W: MaintenanceWorker,
    F: WorkerFactory<Engine = E, Worker = W>,
> {
    pub engines: Arc<E>,
    pub workspace_id: String,
    pub poll_interval: Duration,
    pub background_interval: Duration,
    pub data_dir: Option<PathBuf>,
    pub control_state: MaintenanceControlState,
    pub provider_resolver: Box<dyn ProviderResolver>,
    pub worker_factory: F,
    inner: DaemonLoop,
    stop_flag: Arc<AtomicBool>,
    #[allow(dead_code)]
    instance_id: String,
}

impl<E: MaintenanceEngines, W: MaintenanceWorker, F: WorkerFactory<Engine = E, Worker = W>>
    MaintenanceDaemonRuntime<E, W, F>
{
    pub fn new(
        engines: Arc<E>,
        workspace_id: String,
        poll_interval: Duration,
        background_interval: Duration,
        data_dir: Option<PathBuf>,
        provider_resolver: Box<dyn ProviderResolver>,
        worker_factory: F,
    ) -> Self {
        let instance_id = format!("maintenance-{}", uuid::Uuid::new_v4().simple());
        let provider_settings = provider_resolver.resolve();
        let _worker = worker_factory.create(engines.clone(), provider_settings, false);
        Self {
            engines,
            workspace_id,
            poll_interval,
            background_interval,
            data_dir,
            control_state: MaintenanceControlState::default(),
            provider_resolver,
            worker_factory,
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
    use super::*;
    use crate::daemon_loop::{DaemonLoop, MaintenanceDaemon as DaemonLoopMaintenanceDaemon};

    #[test]
    fn maintenance_daemon_start_stop() {
        let daemon = DaemonLoopMaintenanceDaemon::new(10.0);
        daemon.start();
        assert!(daemon.is_running());
        daemon.stop();
        assert!(!daemon.is_running());
    }

    #[test]
    fn maintenance_daemon_max_iterations() {
        let loop_ = DaemonLoop::new(10.0).with_max_iterations(3);
        let count = loop_.run_pass(|| true);
        assert_eq!(count, 3);
    }

    #[test]
    fn control_state_changed() {
        let state = MaintenanceControlState::default();
        let changed = state.changed(false, false, "test_reason", "test_actor");
        assert!(!changed.request_enabled);
        assert!(!changed.background_enabled);
        assert_eq!(changed.status_reason, Some("test_reason".to_string()));
        assert_eq!(changed.updated_by, Some("test_actor".to_string()));
    }
}
