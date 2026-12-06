//! Shared health and startup-recovery helpers mirroring Python .

use crate::configuration::workspace::WorkspaceNamespaces;
use crate::daemons::projection_daemon::RecoveryReport;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

/// Mirrors Python `service_id`.
pub fn service_id(workspace_id: &str, service_kind: &str) -> String {
    format!("kogwistar-llm-wiki:{}:{}", workspace_id, service_kind)
}

/// Mirrors Python `host_name`.
///
/// The host identity is a platform integration, not a domain value. The
/// native path reads the operating system host name. A browser has no host
/// name, so the host injects the identity it wants the service to publish.
/// The contract is the same either way.
pub fn host_name() -> Option<String> {
    host_identity_provider().host_name()
}

/// The source of the host identity.
pub trait HostIdentityProvider: Send + Sync {
    /// The host name the service publishes, when it has one.
    fn host_name(&self) -> Option<String>;
}

/// The operating system host name.
#[derive(Clone, Copy, Debug, Default)]
pub struct OperatingSystemHostIdentity;

impl HostIdentityProvider for OperatingSystemHostIdentity {
    fn host_name(&self) -> Option<String> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            hostname::get()
                .ok()
                .and_then(|value| value.to_str().map(str::to_owned))
        }
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
    }
}

/// A host identity the host configured.
#[derive(Clone, Debug, Default)]
pub struct ConfiguredHostIdentity {
    name: Option<String>,
}

impl ConfiguredHostIdentity {
    /// Build a configured host identity.
    pub fn new(name: Option<String>) -> Self {
        Self { name }
    }
}

impl HostIdentityProvider for ConfiguredHostIdentity {
    fn host_name(&self) -> Option<String> {
        self.name.clone()
    }
}

/// The process-wide host identity provider.
static HOST_IDENTITY: OnceLock<Arc<dyn HostIdentityProvider>> = OnceLock::new();

/// Install the process-wide host identity provider.
///
/// The first installation wins, so a later caller cannot silently replace
/// the identity the service already published.
pub fn set_host_identity_provider(provider: Arc<dyn HostIdentityProvider>) {
    let _ = HOST_IDENTITY.set(provider);
}

/// The installed host identity provider.
pub fn host_identity_provider() -> Arc<dyn HostIdentityProvider> {
    HOST_IDENTITY
        .get_or_init(|| Arc::new(OperatingSystemHostIdentity))
        .clone()
}

#[allow(clippy::too_many_arguments, unused_variables)]
/// Mirrors Python `declare_service_health` contract.
pub fn declare_service_health(
    workspace_id: &str,
    service_kind: &str,
    instance_id: &str,
    deterministic: bool,
    llm_assisted: bool,
    operator_tags: &[String],
    config_metadata: Option<HashMap<String, Value>>,
    status: &str,
) {
    // Contract: registers service and starts instance
    // Delegate to Python side via PyO3 seam
}

#[allow(unused_variables)]
/// Mirrors Python `heartbeat_service_health` contract.
pub fn heartbeat_service_health(
    workspace_id: &str,
    service_kind: &str,
    instance_id: &str,
    status: &str,
    last_error: Option<&str>,
) {
    // Contract: updates instance heartbeat
    // Delegate to Python side via PyO3 seam
}

#[allow(unused_variables)]
/// Mirrors Python `stop_service_health` contract.
pub fn stop_service_health(workspace_id: &str, service_kind: &str, instance_id: &str) {
    // Contract: stops service instance
    // Delegate to Python side via PyO3 seam
}

#[allow(unused_variables)]
/// Mirrors Python `log_startup_recovery` contract.
pub fn log_startup_recovery(_prefix: &str, _result: &RecoveryReport) {
    // Contract: logs recovery summary
    // Delegate to Python side via PyO3 seam
}

#[allow(unused_variables)]
/// Mirrors Python `core_startup_recovery` contract.
pub fn core_startup_recovery(
    workspace_id: &str,
    daemon_id: &str,
    include_maintenance: bool,
    include_projection: bool,
    vault_root: Option<&str>,
) -> RecoveryReport {
    let _namespaces = startup_namespaces(workspace_id, include_maintenance, include_projection);

    RecoveryReport {
        workspace_id: workspace_id.to_string(),
        ..Default::default()
    }
}

fn startup_namespaces(
    workspace_id: &str,
    include_maintenance: bool,
    include_projection: bool,
) -> Vec<String> {
    let ns = WorkspaceNamespaces {
        workspace_id: workspace_id.to_string(),
    };
    let mut candidates = vec!["conversation".to_string(), ns.conv_bg(), ns.conv_fg()];
    if include_maintenance {
        candidates.push(ns.maintenance_jobs());
    }
    if include_projection {
        candidates.push(ns.projection_jobs());
    }
    candidates.sort();
    candidates.dedup();
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_id_format() {
        assert_eq!(
            service_id("ws1", "maintenance_daemon"),
            "kogwistar-llm-wiki:ws1:maintenance_daemon"
        );
    }

    #[test]
    fn startup_namespaces_includes_maintenance() {
        let namespaces = startup_namespaces("ws1", true, false);
        assert!(namespaces.iter().any(|n| n == "ws:ws1:maintenance_jobs"));
    }

    #[test]
    fn a_configured_host_identity_is_reported() {
        let provider = ConfiguredHostIdentity::new(Some("browser-host".to_owned()));
        assert_eq!(provider.host_name().as_deref(), Some("browser-host"));
    }

    #[test]
    fn an_unset_host_identity_is_absent() {
        let provider = ConfiguredHostIdentity::default();
        assert!(provider.host_name().is_none());
    }
}
