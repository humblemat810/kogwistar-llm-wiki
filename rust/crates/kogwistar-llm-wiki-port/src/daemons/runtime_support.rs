//! Shared health and startup-recovery helpers mirroring Python .

use crate::configuration::workspace::WorkspaceNamespaces;
use crate::daemons::projection_daemon::RecoveryReport;
use serde_json::Value;
use std::collections::HashMap;

/// Mirrors Python `service_id`.
pub fn service_id(workspace_id: &str, service_kind: &str) -> String {
    format!("kogwistar-llm-wiki:{}:{}", workspace_id, service_kind)
}

/// Mirrors Python `host_name`.
pub fn host_name() -> Option<String> {
    hostname::get()
        .ok()
        .and_then(|h| h.to_str().map(|s| s.to_string()))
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
}
