//! Maintenance operation-mode comparison / migration contracts.
//
//! Mirrors Python contract src/kogwistar_llm_wiki/maintenance/maintenance_migration.py.
//! Pure over serde_json::Value, independent of the graph engine.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Operation mode for ingestion comparison (Python OperationMode).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationMode {
    #[default]
    ParseFirst,
    MaintenanceFirst,
    Hybrid,
}

/// Comparison result for one operation mode (Python OperationModeComparison).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OperationModeComparison {
    pub operation_mode: OperationMode,
    pub artifacts: Value,
    pub initial_latency_ms: i64,
    pub accepted_patch_count: i64,
    pub fallback_rate: f64,
    pub graph_quality: String,
    pub total_model_cost: f64,
}

/// Run one request through operation modes and collect metrics.
//
/// run_mode is a mode-specific pipeline runner returning artifacts as JSON.
#[must_use]
pub fn compare_ingest_operation_modes<F>(
    base_workspace: &str,
    run_mode: F,
    modes: &[OperationMode],
) -> Vec<OperationModeComparison>
where
    F: Fn(OperationMode) -> Value,
{
    let _ = base_workspace; // reserved for multi-workspace isolation in caller
    let mut comparisons = Vec::new();
    for mode in modes {
        let started = std::time::Instant::now();
        let artifacts = run_mode(*mode);
        let elapsed_ms = started.elapsed().as_millis() as i64;
        let graph_quality = artifacts
            .get("graph_status")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        comparisons.push(OperationModeComparison {
            operation_mode: *mode,
            artifacts,
            initial_latency_ms: elapsed_ms,
            accepted_patch_count: 0,
            fallback_rate: 0.0,
            graph_quality,
            total_model_cost: 0.0,
        });
    }
    comparisons
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artifacts_for(mode: OperationMode) -> Value {
        serde_json::json!({
            "graph_status": match mode {
                OperationMode::ParseFirst => "stale",
                OperationMode::MaintenanceFirst => "fresh",
                OperationMode::Hybrid => "fresh",
            },
            "mode": mode as u8,
        })
    }

    #[test]
    fn compare_returns_all_modes_with_latency() {
        let modes = [
            OperationMode::ParseFirst,
            OperationMode::MaintenanceFirst,
            OperationMode::Hybrid,
        ];
        let results = compare_ingest_operation_modes("ws:1", artifacts_for, &modes);
        assert_eq!(results.len(), 3);
        let by_mode: std::collections::BTreeMap<OperationMode, &OperationModeComparison> =
            results.iter().map(|c| (c.operation_mode, c)).collect();
        assert!(
            by_mode
                .get(&OperationMode::ParseFirst)
                .unwrap()
                .initial_latency_ms
                >= 0
        );
        assert!(
            by_mode
                .get(&OperationMode::MaintenanceFirst)
                .unwrap()
                .initial_latency_ms
                >= 0
        );
        assert!(
            by_mode
                .get(&OperationMode::Hybrid)
                .unwrap()
                .initial_latency_ms
                >= 0
        );
    }

    #[test]
    fn compare_graph_quality_matches_mode() {
        let modes = [OperationMode::ParseFirst, OperationMode::Hybrid];
        let results = compare_ingest_operation_modes("ws:1", artifacts_for, &modes);
        let first = results
            .iter()
            .find(|c| c.operation_mode == OperationMode::ParseFirst)
            .unwrap();
        assert_eq!(first.graph_quality, "stale");
        let hybrid = results
            .iter()
            .find(|c| c.operation_mode == OperationMode::Hybrid)
            .unwrap();
        assert_eq!(hybrid.graph_quality, "fresh");
    }

    #[test]
    fn compare_defaults_zero_metrics() {
        let modes = [OperationMode::MaintenanceFirst];
        let results = compare_ingest_operation_modes("ws:1", artifacts_for, &modes);
        let c = &results[0];
        assert_eq!(c.accepted_patch_count, 0);
        assert_eq!(c.fallback_rate, 0.0);
        assert_eq!(c.total_model_cost, 0.0);
    }

    #[test]
    fn operation_mode_serializes_round_trip() {
        for mode in [
            OperationMode::ParseFirst,
            OperationMode::MaintenanceFirst,
            OperationMode::Hybrid,
        ] {
            let back: OperationMode =
                serde_json::from_str(&serde_json::to_string(&mode).unwrap()).unwrap();
            assert_eq!(mode, back);
        }
    }
}
