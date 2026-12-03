// T5.15 daemon / projection / maintenance lifecycle loops - mirroring Python daemon.py
use std::sync::atomic::{AtomicBool, Ordering};

/// Mirrors Python `DaemonLoop`daemon loop base: single-threaded polling loop with a thread-safe stop signal.
#[derive(Debug, Default)]
pub struct DaemonLoop {
    pub poll_interval_secs: f64,
    running: AtomicBool,
    max_iterations: Option<usize>,
    instance_id: String,
}

impl Clone for DaemonLoop {
    fn clone(&self) -> Self {
        Self {
            poll_interval_secs: self.poll_interval_secs,
            running: AtomicBool::new(self.running.load(Ordering::Acquire)),
            max_iterations: self.max_iterations,
            instance_id: self.instance_id.clone(),
        }
    }
}

impl DaemonLoop {
    pub fn new(poll_interval_secs: f64) -> Self {
        Self {
            poll_interval_secs,
            running: AtomicBool::new(false),
            max_iterations: None,
            instance_id: uuid::Uuid::new_v4().simple().to_string(),
        }
    }

    pub fn with_max_iterations(mut self, max: usize) -> Self {
        self.max_iterations = Some(max);
        self
    }

    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    /// Mirrors Python `stop`: thread-safe, sets stop flag.
    pub fn stop(&self) {
        self.running.store(false, Ordering::Release);
    }

    /// Mirrors Python `start`: clears stop flag so loop may run.
    pub fn start(&self) {
        self.running.store(true, Ordering::Release);
    }

    /// Run one bounded poll pass while running. Returns iteration count.
    /// Used for tests without spawning real threads or sleeping.
    pub fn run_pass<F>(&self, mut poll: F) -> usize
    where
        F: FnMut() -> bool,
    {
        let mut count = 0usize;
        self.start();
        while self.is_running() {
            if !poll() {
                break;
            }
            count += 1;
            if let Some(max) = self.max_iterations {
                if count >= max {
                    break;
                }
            }
        }
        self.stop();
        count
    }

    /// Mirrors Python `run_forever_pass`BaseWorker.run_forever error-resilient supervision loop
    /// from src/kogwistar_llm_wiki/worker.py: catch every poll error, log it
    /// through on_error, continue the loop, and sleep poll_interval_secs
    /// between iterations. Returns the number of successful iterations.
    /// The max_iterations bound applies to the total number of poll attempts,
    /// including errors, not just successful iterations.
    pub fn run_forever_pass<F, E>(
        &self,
        mut poll: F,
        mut on_error: E,
        sleep_between_polls: impl Fn(f64),
    ) -> usize
    where
        F: FnMut() -> Result<bool, String>,
        E: FnMut(&str),
    {
        let mut count = 0usize;
        let mut iterations = 0usize;
        self.start();
        while self.is_running() {
            if let Some(max) = self.max_iterations {
                if iterations >= max {
                    break;
                }
            }
            match poll() {
                Ok(true) => {
                    count += 1;
                    iterations += 1;
                    sleep_between_polls(self.poll_interval_secs);
                }
                Ok(false) => break,
                Err(message) => {
                    on_error(&message);
                    iterations += 1;
                    sleep_between_polls(self.poll_interval_secs);
                }
            }
        }
        self.stop();
        count
    }
}

/// Mirrors Python `MaintenanceDaemon` (grouped maintenance daemon runtime).
#[derive(Clone, Debug, Default)]
pub struct MaintenanceDaemon {
    pub inner: DaemonLoop,
    pub background_interval_secs: f64,
    pub data_dir: Option<String>,
    pub contact_providers: Vec<String>,
    pub has_contact_authorizer: bool,
}

impl MaintenanceDaemon {
    pub fn new(poll_interval_secs: f64) -> Self {
        Self {
            inner: DaemonLoop::new(poll_interval_secs),
            background_interval_secs: 600.0,
            data_dir: None,
            contact_providers: Vec::new(),
            has_contact_authorizer: false,
        }
    }

    pub fn with_background_interval(mut self, secs: f64) -> Self {
        self.background_interval_secs = secs.max(1.0);
        self
    }

    pub fn with_data_dir(mut self, path: impl Into<String>) -> Self {
        self.data_dir = Some(path.into());
        self
    }

    pub fn with_contact_providers(mut self, providers: Vec<String>, has_authorizer: bool) -> Self {
        self.contact_providers = providers;
        self.has_contact_authorizer = has_authorizer;
        self
    }

    pub fn start(&self) {
        self.inner.start();
    }

    pub fn stop(&self) {
        self.inner.stop();
    }

    pub fn is_running(&self) -> bool {
        self.inner.is_running()
    }

    pub fn instance_id(&self) -> &str {
        self.inner.instance_id()
    }
}

/// Mirrors Python `ProjectionDaemon`.
#[derive(Clone, Debug, Default)]
pub struct ProjectionDaemon {
    pub inner: DaemonLoop,
    pub vault_root: Option<String>,
}

impl ProjectionDaemon {
    pub fn new(poll_interval_secs: f64) -> Self {
        Self {
            inner: DaemonLoop::new(poll_interval_secs),
            vault_root: None,
        }
    }

    pub fn with_vault_root(mut self, path: impl Into<String>) -> Self {
        self.vault_root = Some(path.into());
        self
    }

    pub fn start(&self) {
        self.inner.start();
    }

    pub fn stop(&self) {
        self.inner.stop();
    }

    pub fn is_running(&self) -> bool {
        self.inner.is_running()
    }

    pub fn instance_id(&self) -> &str {
        self.inner.instance_id()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daemon_loop_starts_and_stops() {
        let loop_ = DaemonLoop::new(10.0);
        assert!(!loop_.is_running());
        loop_.start();
        assert!(loop_.is_running());
        loop_.stop();
        assert!(!loop_.is_running());
    }

    #[test]
    fn run_pass_terminates_on_poll_false() {
        let loop_ = DaemonLoop::new(10.0);
        let mut calls = 0usize;
        let count = loop_.run_pass(|| {
            calls += 1;
            calls < 3
        });
        assert_eq!(count, 2);
        assert!(!loop_.is_running());
    }

    #[test]
    fn run_pass_respects_max_iterations() {
        let loop_ = DaemonLoop::new(10.0).with_max_iterations(5);
        let count = loop_.run_pass(|| true);
        assert_eq!(count, 5);
        assert!(!loop_.is_running());
    }

    #[test]
    fn maintenance_and_projection_daemon_stop() {
        let maint = MaintenanceDaemon::new(10.0);
        let proj = ProjectionDaemon::new(10.0);
        maint.start();
        proj.start();
        assert!(maint.is_running());
        assert!(proj.is_running());
        maint.stop();
        proj.stop();
        assert!(!maint.is_running());
        assert!(!proj.is_running());
    }

    #[test]
    fn maintenance_daemon_config() {
        let maint = MaintenanceDaemon::new(10.0)
            .with_background_interval(300.0)
            .with_data_dir("/tmp/data")
            .with_contact_providers(vec!["provider1".to_string()], true);
        assert_eq!(maint.background_interval_secs, 300.0);
        assert_eq!(maint.data_dir, Some("/tmp/data".to_string()));
        assert_eq!(maint.contact_providers.len(), 1);
        assert!(maint.has_contact_authorizer);
    }

    #[test]
    fn projection_daemon_vault_root() {
        let proj = ProjectionDaemon::new(10.0).with_vault_root("/vault");
        assert_eq!(proj.vault_root, Some("/vault".to_string()));
    }

    #[test]
    fn daemon_loop_instance_id() {
        let loop_ = DaemonLoop::new(10.0);
        assert!(!loop_.instance_id().is_empty());
    }

    #[test]
    fn run_forever_pass_recovers_from_poll_errors() {
        let loop_ = DaemonLoop::new(10.0).with_max_iterations(5);
        let mut calls = 0usize;
        let errors: std::sync::Arc<std::sync::Mutex<Vec<String>>> =
            std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let errors_for_poll = errors.clone();
        let count = loop_.run_forever_pass(
            || {
                calls += 1;
                if calls == 2 {
                    return Err("poll blew up".to_owned());
                }
                Ok(true)
            },
            move |message| {
                errors_for_poll
                    .lock()
                    .expect("error log lock")
                    .push(message.to_owned());
            },
            |_| {},
        );
        assert_eq!(count, 4);
        assert_eq!(
            errors.lock().expect("error log lock").as_slice(),
            ["poll blew up"]
        );
        assert!(!loop_.is_running());
    }

    #[test]
    fn run_forever_pass_stops_when_poll_reports_done() {
        let loop_ = DaemonLoop::new(10.0);
        let mut calls = 0usize;
        let count = loop_.run_forever_pass(
            || {
                calls += 1;
                Ok(calls < 3)
            },
            |message| {
                let _ = message;
            },
            |_| {},
        );
        assert_eq!(count, 2);
        assert!(!loop_.is_running());
    }

    #[test]
    fn run_forever_pass_sleeps_between_iterations() {
        let loop_ = DaemonLoop::new(2.5).with_max_iterations(3);
        let sleeps: std::sync::Arc<std::sync::Mutex<Vec<f64>>> =
            std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sleeps_for_poll = sleeps.clone();
        let count = loop_.run_forever_pass(
            || Ok(true),
            |message| {
                let _ = message;
            },
            move |interval| {
                sleeps_for_poll
                    .lock()
                    .expect("sleep log lock")
                    .push(interval);
            },
        );
        assert_eq!(count, 3);
        let recorded = sleeps.lock().expect("sleep log lock");
        assert_eq!(recorded.as_slice(), [2.5, 2.5, 2.5]);
        assert!(!loop_.is_running());
    }
}
