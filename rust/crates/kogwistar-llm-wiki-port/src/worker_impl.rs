use std::collections::BTreeSet;

use serde::Serialize;
use serde_json::{json, Value};

use crate::configuration::workspace::WorkspaceNamespaces;
use crate::ids::stable_id;
use crate::models::JsonObject;

// Durable projection worker contracts mirroring
// `src/kogwistar_llm_wiki/projections/worker_impl.py`.
// The job table in the conversation metastore is authoritative; the graph
// only keeps audit/status nodes for traceability.

#[must_use]
pub fn string_ids(value: Option<&Value>) -> Vec<String> {
    let Some(Value::Array(values)) = value else {
        return Vec::new();
    };
    values
        .iter()
        .filter_map(|item| match item {
            Value::String(text) => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_owned())
                }
            }
            Value::Number(number) => Some(number.to_string()),
            Value::Bool(value) => Some(value.to_string()),
            _ => None,
        })
        .filter(|item| !item.is_empty())
        .collect()
}

#[must_use]
pub fn json_int(value: Option<&Value>, default: i64) -> i64 {
    match value {
        Some(Value::Bool(true)) => 1,
        Some(Value::Bool(false)) => 0,
        Some(Value::Number(number)) => number.as_f64().map_or(default as f64, f64::trunc) as i64,
        Some(Value::String(text)) => text.trim().parse().unwrap_or(default),
        _ => default,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProjectionJob {
    pub job_id: String,
    pub entity_id: String,
    pub payload: JsonObject,
}

impl ProjectionJob {
    #[must_use]
    pub fn from_json(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        let job_id = object.get("job_id")?.as_str()?.to_owned();
        let entity_id = object
            .get("entity_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let payload = object
            .get("payload")
            .and_then(Value::as_object)
            .map(|payload| {
                payload
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect()
            })
            .unwrap_or_default();
        Some(Self {
            job_id,
            entity_id,
            payload,
        })
    }

    #[must_use]
    pub fn promoted_entity_id(&self) -> String {
        self.payload
            .get("promoted_entity_id")
            .and_then(Value::as_str)
            .unwrap_or(&self.entity_id)
            .to_owned()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProjectionManifest {
    pub workspace_id: String,
    pub desired_projected_ids: Vec<String>,
    pub ready_projected_ids: Vec<String>,
    pub failed_projected_ids: Vec<String>,
    pub projected_ids: Vec<String>,
    pub status: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectionStatus {
    Rebuilding,
    Processing,
    Ready,
    Failed,
}

impl ProjectionStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rebuilding => "rebuilding",
            Self::Processing => "processing",
            Self::Ready => "ready",
            Self::Failed => "failed",
        }
    }
}

/// Mirrors `_record_projection_manifest` transition rules.
#[must_use]
pub fn next_projection_manifest(
    previous: Option<&JsonObject>,
    workspace_id: &str,
    promoted_entity_id: &str,
    status: ProjectionStatus,
) -> ProjectionManifest {
    let desired = string_ids(previous.and_then(|payload| payload.get("desired_projected_ids")));
    let mut ready_ids = string_ids(previous.and_then(|payload| payload.get("ready_projected_ids")));
    let mut failed_ids =
        string_ids(previous.and_then(|payload| payload.get("failed_projected_ids")));
    let mut desired_ids: BTreeSet<String> = desired.iter().cloned().collect();
    desired_ids.insert(promoted_entity_id.to_owned());

    match status {
        ProjectionStatus::Ready => {
            ready_ids.push(promoted_entity_id.to_owned());
            failed_ids.retain(|item| item != promoted_entity_id);
        }
        ProjectionStatus::Failed => {
            ready_ids.retain(|item| item != promoted_entity_id);
            failed_ids.push(promoted_entity_id.to_owned());
        }
        ProjectionStatus::Rebuilding | ProjectionStatus::Processing => {
            ready_ids.retain(|item| item != promoted_entity_id);
            failed_ids.retain(|item| item != promoted_entity_id);
        }
    }

    let ready_ids = dedupe(ready_ids);
    let failed_ids = dedupe(failed_ids);
    let projected_ids = ready_ids.clone();
    ProjectionManifest {
        workspace_id: workspace_id.to_owned(),
        desired_projected_ids: desired_ids.into_iter().collect(),
        ready_projected_ids: ready_ids,
        failed_projected_ids: failed_ids,
        projected_ids,
        status: status.as_str().to_owned(),
    }
}

fn dedupe(values: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.clone()))
        .collect()
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProjectionStatusEvent {
    pub event_id: String,
    pub label: String,
    pub summary: String,
    pub metadata: JsonObject,
}

/// Mirrors `_emit_projection_status`: append-only status events, never
/// updates the original request node.
#[must_use]
pub fn projection_status_event(
    workspace_id: &str,
    req_node_id: &str,
    promoted_entity_id: &str,
    status: ProjectionStatus,
    error: Option<&str>,
) -> ProjectionStatusEvent {
    let namespaces = WorkspaceNamespaces {
        workspace_id: workspace_id.to_owned(),
    };
    let _conv_bg = namespaces.conv_bg();
    let status_text = status.as_str();
    let event_id = stable_id(
        "projection_status",
        &[req_node_id, promoted_entity_id, status_text],
    )
    .to_string();
    let mut metadata = JsonObject::from([
        (
            "workspace_id".to_owned(),
            Value::String(workspace_id.to_owned()),
        ),
        (
            "artifact_kind".to_owned(),
            Value::String("projection_status_event".to_owned()),
        ),
        (
            "projection_request_id".to_owned(),
            Value::String(req_node_id.to_owned()),
        ),
        (
            "promoted_entity_id".to_owned(),
            Value::String(promoted_entity_id.to_owned()),
        ),
        ("status".to_owned(), Value::String(status_text.to_owned())),
    ]);
    if let Some(error) = error {
        metadata.insert("error".to_owned(), Value::String(error.to_owned()));
    }
    ProjectionStatusEvent {
        event_id,
        label: format!("Projection Status: {promoted_entity_id} {status_text}"),
        summary: format!("Projection request {req_node_id} transitioned to {status_text}"),
        metadata,
    }
}

/// Mirrors `process_pending_projections` claim ordering: drain jobs in
/// bounded claim order and stop when the queue returns none.
#[must_use]
pub fn next_projection_claim_batch(
    queued_jobs: &[ProjectionJob],
    limit: usize,
) -> Vec<&ProjectionJob> {
    queued_jobs.iter().take(limit.max(1)).collect()
}

#[must_use]
pub fn projection_status_trace(
    workspace_id: &str,
    job_id: &str,
    status: ProjectionStatus,
) -> Value {
    json!({
        "event": "projection_status_recorded",
        "workspace_id": workspace_id,
        "job_id": job_id,
        "status": status.as_str()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_ids_decodes_json_list_without_scalars() {
        let raw = json!(["a", "", "b", 3, true]);
        assert_eq!(
            string_ids(Some(&raw)),
            vec![
                "a".to_owned(),
                "b".to_owned(),
                "3".to_owned(),
                "true".to_owned()
            ]
        );
        assert!(string_ids(Some(&json!("scalar"))).is_empty());
    }

    #[test]
    fn json_int_tolerates_legacy_string_values() {
        let raw = json!("7");
        assert_eq!(json_int(Some(&raw), 1), 7);
        assert_eq!(json_int(Some(&json!(2.5)), 1), 2);
        assert_eq!(json_int(Some(&json!(true)), 1), 1);
        assert_eq!(json_int(Some(&json!("bad")), 3), 3);
    }

    #[test]
    fn promoted_entity_id_prefers_payload_then_entity_id() {
        let job = ProjectionJob {
            job_id: "job-1".to_owned(),
            entity_id: "entity-1".to_owned(),
            payload: JsonObject::from([("promoted_entity_id".to_owned(), json!("promoted-1"))]),
        };
        assert_eq!(job.promoted_entity_id(), "promoted-1");
        let fallback = ProjectionJob {
            job_id: "job-2".to_owned(),
            entity_id: "entity-2".to_owned(),
            payload: JsonObject::new(),
        };
        assert_eq!(fallback.promoted_entity_id(), "entity-2");
    }

    #[test]
    fn manifest_ready_moves_entity_from_failed_to_ready() {
        let previous = json!({
            "desired_projected_ids": ["e1", "e2"],
            "ready_projected_ids": ["e1"],
            "failed_projected_ids": ["e2"],
        });
        let manifest = next_projection_manifest(
            serde_json::from_value::<JsonObject>(previous.clone())
                .ok()
                .as_ref(),
            "ws-a",
            "e2",
            ProjectionStatus::Ready,
        );
        assert!(manifest.desired_projected_ids.contains(&"e2".to_owned()));
        assert!(manifest.ready_projected_ids.contains(&"e2".to_owned()));
        assert!(!manifest.failed_projected_ids.contains(&"e2".to_owned()));
        assert_eq!(manifest.status, "ready");
        assert_eq!(manifest.projected_ids, manifest.ready_projected_ids);
    }

    #[test]
    fn manifest_failed_moves_entity_from_ready_to_failed() {
        let previous = json!({
            "desired_projected_ids": ["e1"],
            "ready_projected_ids": ["e1"],
            "failed_projected_ids": [],
        });
        let manifest = next_projection_manifest(
            serde_json::from_value::<JsonObject>(previous.clone())
                .ok()
                .as_ref(),
            "ws-a",
            "e1",
            ProjectionStatus::Failed,
        );
        assert!(!manifest.ready_projected_ids.contains(&"e1".to_owned()));
        assert!(manifest.failed_projected_ids.contains(&"e1".to_owned()));
        assert_eq!(manifest.status, "failed");
    }

    #[test]
    fn status_event_is_append_only_and_stable() {
        let event = projection_status_event(
            "ws-a",
            "req-1",
            "promoted-1",
            ProjectionStatus::Processing,
            Some("boom"),
        );
        assert!(!event.event_id.is_empty());
        assert_eq!(
            event.metadata.get("artifact_kind"),
            Some(&json!("projection_status_event"))
        );
        assert_eq!(event.metadata.get("error"), Some(&json!("boom")));
        let retry = projection_status_event(
            "ws-a",
            "req-1",
            "promoted-1",
            ProjectionStatus::Processing,
            Some("boom"),
        );
        assert_eq!(retry.metadata, event.metadata);
    }

    #[test]
    fn claim_batch_is_bounded_and_ordered() {
        let jobs = vec![
            ProjectionJob {
                job_id: "j1".to_owned(),
                entity_id: "e1".to_owned(),
                payload: JsonObject::new(),
            },
            ProjectionJob {
                job_id: "j2".to_owned(),
                entity_id: "e2".to_owned(),
                payload: JsonObject::new(),
            },
            ProjectionJob {
                job_id: "j3".to_owned(),
                entity_id: "e3".to_owned(),
                payload: JsonObject::new(),
            },
        ];
        let batch = next_projection_claim_batch(&jobs, 2);
        assert_eq!(batch.len(), 2);
        assert_eq!(batch[0].job_id, "j1");
        assert_eq!(batch[1].job_id, "j2");
    }
}
