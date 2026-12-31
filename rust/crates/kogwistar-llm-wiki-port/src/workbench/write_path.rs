//! Durable write-path adapters for the Rust workbench HTTP transport.
//!
//! Mirrors Python `WorkbenchApi.submit_interaction`, `get_interaction`,
//! `validate_proposal`, and `confirm_cockpit_proposal`.
//!
//! Grounding scope: the Rust lens includes ingested nodes, edges, and
//! hyperedges. Unknown evidence remains fail-closed with
//! `evidence_not_in_scoped_lens`. See T13.5 in `doc/rust_port_tracklist.md`.
//!
//! Runtime surface: the Rust CLI and container expose these routes through
//! the workbench HTTP listener. See T13.7 in `doc/rust_port_tracklist.md`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use crate::cli_runtime::InMemoryCliRuntime;
use crate::cockpit::validate_cockpit_proposal;
use crate::ingest::artifacts::ArtifactNode;
use crate::lens_projection::{
    project_bounded, validate_edit_proposal, LensNode, RetrievalMode, SemanticLensRequest,
    SemanticLensSnapshot,
};
use crate::models::JsonObject;

use super::management::{InMemoryWorkbenchManagement, ManagementError};
use super::workbench_http::WorkbenchApi;

const DEFAULT_GRAPH_SPACE: &str = "default";
const DEFAULT_MAX_NODES: usize = 40;
const DEFAULT_MAX_EDGES: usize = 80;
const DEFAULT_MAX_HYPEREDGES: usize = 12;
const DEFAULT_HOP_LIMIT: u32 = 1;

fn request_for_workspace(workspace_id: &str) -> SemanticLensRequest {
    let mut request = SemanticLensRequest::new(
        workspace_id,
        [DEFAULT_GRAPH_SPACE],
        RetrievalMode::Auto,
        DEFAULT_MAX_NODES,
        None,
        false,
        DEFAULT_HOP_LIMIT,
        Vec::new(),
        Value::Null,
        None,
    )
    .expect("lens request parameters are validated before projection");
    request.max_edges = DEFAULT_MAX_EDGES;
    request.max_hyperedges = DEFAULT_MAX_HYPEREDGES;
    request
}

/// Rust workbench write path backed by the in-memory CLI runtime.
pub struct InMemoryWorkbenchWritePath {
    runtime: Arc<Mutex<InMemoryCliRuntime>>,
    management: Mutex<InMemoryWorkbenchManagement>,
}

impl InMemoryWorkbenchWritePath {
    /// Build a write path over one shared in-memory runtime.
    pub fn new(runtime: Arc<Mutex<InMemoryCliRuntime>>) -> Self {
        Self {
            runtime,
            management: Mutex::new(InMemoryWorkbenchManagement::default()),
        }
    }

    pub fn with_management_config(
        mut self,
        settings_path: Option<std::path::PathBuf>,
        model_catalog: Option<Value>,
    ) -> Self {
        self.management
            .get_mut()
            .expect("management lock poisoned")
            .configure(settings_path, model_catalog);
        self
    }

    pub fn with_management_environment(mut self, environment: BTreeMap<String, String>) -> Self {
        self.management
            .get_mut()
            .expect("management lock poisoned")
            .configure_environment(environment);
        self
    }

    pub fn seed_management(&self, operation: &str, payload: Value) -> Result<(), ManagementError> {
        let payload = payload
            .as_object()
            .map(|items| {
                items
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect()
            })
            .unwrap_or_default();
        self.management
            .lock()
            .expect("management lock poisoned")
            .seed(operation, payload)
    }

    /// Resolve the bounded lens snapshot for one workspace.
    ///
    fn snapshot(&self, workspace_id: &str) -> SemanticLensSnapshot {
        let runtime = self.runtime.lock().expect("runtime lock poisoned");
        let nodes: Vec<LensNode> = runtime
            .workspace_documents(workspace_id)
            .iter()
            .filter_map(|document| lens_node(&document.node, workspace_id))
            .collect();
        let edges = runtime.workspace_lens_edges(workspace_id);
        let request = request_for_workspace(workspace_id);
        project_bounded(
            &request,
            nodes,
            edges,
            InMemoryCliRuntime::current_time_ms() as u64,
        )
    }
}

impl WorkbenchApi for InMemoryWorkbenchWritePath {
    fn readiness(&self) -> JsonObject {
        let mut body = JsonObject::new();
        body.insert("ready".to_owned(), Value::Bool(true));
        body.insert("write_path".to_owned(), Value::String("rust".to_owned()));
        body
    }

    fn close(&self) {}

    fn write_path_capabilities(&self) -> JsonObject {
        let mut body = JsonObject::new();
        body.insert("available".to_owned(), Value::Bool(true));
        body.insert("node_grounding".to_owned(), Value::Bool(true));
        body.insert("edge_grounding".to_owned(), Value::Bool(true));
        body
    }

    fn management(
        &self,
        operation: &str,
        payload: &JsonObject,
    ) -> Result<JsonObject, ManagementError> {
        self.management
            .lock()
            .expect("management lock poisoned")
            .dispatch(operation, payload)
    }

    fn submit_interaction(&self, payload: &JsonObject) -> Result<JsonObject, String> {
        let request = serde_json::to_value(payload).map_err(|error| error.to_string())?;
        let mut runtime = self.runtime.lock().expect("runtime lock poisoned");
        let interaction = runtime
            .submit_interaction(&request)
            .map_err(|error| error.to_string())?;
        serde_json::from_value(interaction).map_err(|error| error.to_string())
    }

    fn get_interaction(&self, workspace_id: &str, interaction_id: &str) -> Option<JsonObject> {
        let runtime = self.runtime.lock().expect("runtime lock poisoned");
        runtime
            .get_interaction(workspace_id, interaction_id)
            .and_then(|interaction| serde_json::from_value(interaction).ok())
    }

    fn validate_proposal(&self, payload: &JsonObject) -> Result<JsonObject, String> {
        let request = payload.get("request").and_then(Value::as_object);
        let proposal = payload.get("proposal").and_then(Value::as_object);
        let (Some(request), Some(proposal)) = (request, proposal) else {
            return Ok(rejected_proposal("invalid_proposal_request"));
        };
        let workspace_id = request
            .get("workspace_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if workspace_id.is_empty() {
            return Ok(rejected_proposal("invalid_proposal_request"));
        }
        let snapshot = self.snapshot(&workspace_id);
        let proposal_value = Value::Object(proposal.clone());
        let (accepted, reason, target_ids) = match proposal.get("maintenance_patch") {
            Some(Value::Object(_)) => {
                let (accepted, reason) = validate_cockpit_proposal(
                    &snapshot,
                    &proposal_value,
                    Some(workspace_id.as_str()),
                );
                (accepted, reason, string_list(proposal.get("target_ids")))
            }
            _ => {
                let validation = validate_edit_proposal(&snapshot, &proposal_value);
                (
                    validation.accepted,
                    validation.reason,
                    validation.target_ids,
                )
            }
        };
        let mut body = JsonObject::new();
        body.insert("accepted".to_owned(), Value::Bool(accepted));
        body.insert("requires_confirmation".to_owned(), Value::Bool(true));
        body.insert("reason".to_owned(), Value::String(reason));
        body.insert(
            "target_ids".to_owned(),
            Value::Array(target_ids.into_iter().map(Value::String).collect()),
        );
        body.insert(
            "lens_id".to_owned(),
            Value::String(snapshot.lens_id.clone()),
        );
        Ok(body)
    }

    fn confirm_proposal(&self, payload: &JsonObject) -> Result<JsonObject, String> {
        let workspace_id = payload
            .get("workspace_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let interaction_id = payload
            .get("interaction_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if workspace_id.is_empty() || interaction_id.is_empty() {
            return Ok(rejected_confirmation("interaction_confirmation_required"));
        }
        let confirmed = payload
            .get("confirmed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut runtime = self.runtime.lock().expect("runtime lock poisoned");
        let interaction = match runtime.confirm(&workspace_id, &interaction_id, confirmed) {
            Ok(interaction) => interaction,
            Err(_) => return Ok(rejected_confirmation("completed_interaction_not_found")),
        };
        let mut body = JsonObject::new();
        body.insert("workspace_id".to_owned(), Value::String(workspace_id));
        body.insert("interaction_id".to_owned(), Value::String(interaction_id));
        body.insert("confirmed".to_owned(), Value::Bool(confirmed));
        body.insert(
            "status".to_owned(),
            interaction.get("status").cloned().unwrap_or(Value::Null),
        );
        body.insert("interaction".to_owned(), interaction);
        Ok(body)
    }
}

/// Map one ingested artifact node into a bounded lens node.
///
/// The resolved node id is the anchor for grounding, so callers and tests
/// must use this helper rather than re-deriving the id.
pub fn lens_node(node: &ArtifactNode, workspace_id: &str) -> Option<LensNode> {
    let id = node
        .id
        .clone()
        .or_else(|| node.canonical_entity_id.clone())
        .unwrap_or_else(|| format!("{workspace_id}:{}", node.doc_id));
    Some(LensNode {
        id,
        graph_space: workspace_id.to_owned(),
        namespace: node.domain_id.clone(),
        label: node.label.clone(),
        node_type: node.kind.clone(),
        entity_revision: None,
        metadata: serde_json::to_value(&node.metadata).unwrap_or(Value::Null),
        grounding: serde_json::to_value(&node.mentions)
            .ok()
            .and_then(|value| value.as_array().cloned())
            .unwrap_or_default(),
        payload: serde_json::to_value(node).unwrap_or(Value::Null),
    })
}

/// Read a list of strings from an optional JSON array.
fn string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Build the Python-shaped rejected proposal response.
fn rejected_proposal(reason: &str) -> JsonObject {
    let mut body = JsonObject::new();
    body.insert("accepted".to_owned(), Value::Bool(false));
    body.insert("requires_confirmation".to_owned(), Value::Bool(true));
    body.insert("reason".to_owned(), Value::String(reason.to_owned()));
    body.insert("target_ids".to_owned(), Value::Array(Vec::new()));
    body
}

/// Build the Python-shaped rejected confirmation response.
fn rejected_confirmation(reason: &str) -> JsonObject {
    let mut body = JsonObject::new();
    body.insert("status".to_owned(), Value::String("rejected".to_owned()));
    body.insert("reason".to_owned(), Value::String(reason.to_owned()));
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lens_projection::{lens_id, LensEdge, SemanticLensRequest};
    use crate::models::{IngestPipelineRequest, JsonObject, ProvenancePolicy};
    use crate::workbench::workbench_http::{
        build_workbench_handler, HttpRequestContext, WorkbenchApi, WorkbenchHttpAuth,
    };
    use std::collections::{BTreeMap, HashMap};

    fn write_path() -> InMemoryWorkbenchWritePath {
        InMemoryWorkbenchWritePath::new(Arc::new(Mutex::new(InMemoryCliRuntime::default())))
    }

    fn lens_request(workspace_id: &str) -> SemanticLensRequest {
        request_for_workspace(workspace_id)
    }

    fn interaction_payload() -> JsonObject {
        let mut payload = JsonObject::new();
        payload.insert("workspace_id".to_owned(), Value::String("ws".to_owned()));
        payload.insert("query_text".to_owned(), Value::String("hello".to_owned()));
        payload
    }

    fn ingest_request(workspace_id: &str) -> IngestPipelineRequest {
        IngestPipelineRequest {
            workspace_id: workspace_id.to_string(),
            source_uri: "https://example.com/source.md".to_string(),
            title: "Source".to_string(),
            raw_text: "alpha beta gamma".to_string(),
            source_format: "markdown".to_string(),
            operation_mode: "parse_first".to_string(),
            parser_mode: "heuristic".to_string(),
            parser_lane: "page_index".to_string(),
            promotion_mode: "sync".to_string(),
            auto_accept_threshold: 0.85,
            llm_provider: None,
            llm_model: None,
            provenance_policy: ProvenancePolicy::Optional,
            provenance: None,
            parse_limits: BTreeMap::new(),
        }
    }

    fn seeded_write_path() -> (InMemoryWorkbenchWritePath, Arc<Mutex<InMemoryCliRuntime>>) {
        let runtime = Arc::new(Mutex::new(InMemoryCliRuntime::default()));
        runtime
            .lock()
            .expect("runtime lock poisoned")
            .ingest(ingest_request("ws"))
            .expect("ingest");
        (
            InMemoryWorkbenchWritePath::new(Arc::clone(&runtime)),
            runtime,
        )
    }

    fn ingested_node_id(runtime: &Arc<Mutex<InMemoryCliRuntime>>) -> String {
        let documents = runtime
            .lock()
            .expect("runtime lock poisoned")
            .workspace_documents("ws");
        let node = documents.first().expect("ingested document").node.clone();
        lens_node(&node, "ws").expect("lens node").id
    }

    fn ingest_edge(runtime: &Arc<Mutex<InMemoryCliRuntime>>, id: &str, hyperedge: bool) -> String {
        let node_id = ingested_node_id(runtime);
        let mut source_ids = vec![node_id];
        if hyperedge {
            source_ids.push("second-source".to_owned());
        }
        runtime
            .lock()
            .expect("runtime lock poisoned")
            .ingest_lens_edge(
                "ws",
                LensEdge {
                    id: id.to_owned(),
                    graph_space: DEFAULT_GRAPH_SPACE.to_owned(),
                    namespace: "ws".to_owned(),
                    source_ids,
                    target_ids: vec!["target".to_owned()],
                    relation: "related".to_owned(),
                    entity_revision: None,
                    metadata: Value::Object(serde_json::Map::new()),
                    grounding: Vec::new(),
                    payload: Value::Object(serde_json::Map::new()),
                },
            );
        id.to_owned()
    }

    fn grounded_proposal(workspace_id: &str, node_id: &str, evidence_id: &str) -> JsonObject {
        let mut request = JsonObject::new();
        request.insert(
            "workspace_id".to_owned(),
            Value::String(workspace_id.to_owned()),
        );
        let mut proposal = JsonObject::new();
        proposal.insert(
            "lens_id".to_owned(),
            Value::String(lens_id(&lens_request(workspace_id))),
        );
        proposal.insert("source_watermark".to_owned(), Value::Null);
        proposal.insert("operation".to_owned(), Value::String("update".to_owned()));
        proposal.insert(
            "target_ids".to_owned(),
            Value::Array(vec![Value::String(node_id.to_owned())]),
        );
        proposal.insert(
            "evidence_ids".to_owned(),
            Value::Array(vec![Value::String(evidence_id.to_owned())]),
        );
        let mut payload = JsonObject::new();
        payload.insert(
            "request".to_owned(),
            serde_json::to_value(&request).expect("request json"),
        );
        payload.insert(
            "proposal".to_owned(),
            serde_json::to_value(&proposal).expect("proposal json"),
        );
        payload
    }

    #[test]
    fn write_path_capabilities_report_edge_grounding() {
        let path = write_path();
        let capabilities = path.write_path_capabilities();
        assert_eq!(
            capabilities.get("available").and_then(Value::as_bool),
            Some(true)
        );
        assert_eq!(
            capabilities.get("node_grounding").and_then(Value::as_bool),
            Some(true)
        );
        assert_eq!(
            capabilities.get("edge_grounding").and_then(Value::as_bool),
            Some(true)
        );
    }

    #[test]
    fn validate_proposal_accepts_node_evidence_for_an_ingested_node() {
        let (path, runtime) = seeded_write_path();
        let node_id = ingested_node_id(&runtime);
        let payload = grounded_proposal("ws", &node_id, &node_id);
        let body = path.validate_proposal(&payload).expect("validate");
        assert_eq!(body.get("accepted").and_then(Value::as_bool), Some(true));
        assert_eq!(
            body.get("reason").and_then(Value::as_str),
            Some("ready_for_explicit_confirmation")
        );
    }

    #[test]
    fn validate_proposal_accepts_edge_evidence_for_an_ingested_edge() {
        let (path, runtime) = seeded_write_path();
        let node_id = ingested_node_id(&runtime);
        let edge_id = ingest_edge(&runtime, "edge-1", false);
        let payload = grounded_proposal("ws", &node_id, &edge_id);
        let body = path.validate_proposal(&payload).expect("validate");
        assert_eq!(body.get("accepted").and_then(Value::as_bool), Some(true));
        assert_eq!(
            body.get("reason").and_then(Value::as_str),
            Some("ready_for_explicit_confirmation")
        );
    }

    #[test]
    fn validate_proposal_accepts_hyperedge_evidence_for_an_ingested_hyperedge() {
        let (path, runtime) = seeded_write_path();
        let node_id = ingested_node_id(&runtime);
        let edge_id = ingest_edge(&runtime, "hyperedge-1", true);
        let payload = grounded_proposal("ws", &node_id, &edge_id);
        let body = path.validate_proposal(&payload).expect("validate");
        assert_eq!(body.get("accepted").and_then(Value::as_bool), Some(true));
        assert_eq!(
            body.get("reason").and_then(Value::as_str),
            Some("ready_for_explicit_confirmation")
        );
    }

    #[test]
    fn submit_interaction_then_get_returns_pending_record() {
        let path = write_path();
        let interaction = path
            .submit_interaction(&interaction_payload())
            .expect("submit");
        assert_eq!(
            interaction.get("status").and_then(Value::as_str),
            Some("pending")
        );
        let interaction_id = interaction
            .get("interaction_id")
            .and_then(Value::as_str)
            .expect("interaction id")
            .to_owned();
        let stored = path.get_interaction("ws", &interaction_id).expect("stored");
        assert_eq!(
            stored.get("status").and_then(Value::as_str),
            Some("pending")
        );
        assert_eq!(
            stored.get("workspace_id").and_then(Value::as_str),
            Some("ws")
        );
    }

    #[test]
    fn get_interaction_returns_none_when_missing() {
        let path = write_path();
        assert!(path.get_interaction("ws", "missing").is_none());
    }

    #[test]
    fn validate_proposal_rejects_invalid_request() {
        let path = write_path();
        let mut payload = JsonObject::new();
        payload.insert(
            "request".to_owned(),
            Value::String("not-an-object".to_owned()),
        );
        let body = path.validate_proposal(&payload).expect("validate");
        assert_eq!(body.get("accepted").and_then(Value::as_bool), Some(false));
        assert_eq!(
            body.get("requires_confirmation").and_then(Value::as_bool),
            Some(true)
        );
        assert_eq!(
            body.get("reason").and_then(Value::as_str),
            Some("invalid_proposal_request")
        );
    }

    #[test]
    fn validate_proposal_rejects_stale_lens_id() {
        let path = write_path();
        let mut request = JsonObject::new();
        request.insert("workspace_id".to_owned(), Value::String("ws".to_owned()));
        let mut proposal = JsonObject::new();
        proposal.insert("lens_id".to_owned(), Value::String("stale".to_owned()));
        let mut payload = JsonObject::new();
        payload.insert(
            "request".to_owned(),
            serde_json::to_value(&request).expect("request json"),
        );
        payload.insert(
            "proposal".to_owned(),
            serde_json::to_value(&proposal).expect("proposal json"),
        );
        let body = path.validate_proposal(&payload).expect("validate");
        assert_eq!(body.get("accepted").and_then(Value::as_bool), Some(false));
        assert_eq!(
            body.get("reason").and_then(Value::as_str),
            Some("stale_lens_id")
        );
    }

    #[test]
    fn validate_proposal_accepts_no_change_for_the_current_lens() {
        let path = write_path();
        let mut request = JsonObject::new();
        request.insert("workspace_id".to_owned(), Value::String("ws".to_owned()));
        let mut proposal = JsonObject::new();
        proposal.insert(
            "lens_id".to_owned(),
            Value::String(lens_id(&lens_request("ws"))),
        );
        proposal.insert("source_watermark".to_owned(), Value::Null);
        proposal.insert(
            "operation".to_owned(),
            Value::String("no_change".to_owned()),
        );
        let mut payload = JsonObject::new();
        payload.insert(
            "request".to_owned(),
            serde_json::to_value(&request).expect("request json"),
        );
        payload.insert(
            "proposal".to_owned(),
            serde_json::to_value(&proposal).expect("proposal json"),
        );
        let body = path.validate_proposal(&payload).expect("validate");
        assert_eq!(body.get("accepted").and_then(Value::as_bool), Some(true));
        assert_eq!(
            body.get("requires_confirmation").and_then(Value::as_bool),
            Some(true)
        );
        assert_eq!(
            body.get("lens_id").and_then(Value::as_str),
            Some(lens_id(&lens_request("ws")).as_str())
        );
    }

    #[test]
    fn confirm_proposal_requires_an_interaction_id() {
        let path = write_path();
        let mut payload = JsonObject::new();
        payload.insert("workspace_id".to_owned(), Value::String("ws".to_owned()));
        let body = path.confirm_proposal(&payload).expect("confirm");
        assert_eq!(body.get("status").and_then(Value::as_str), Some("rejected"));
        assert_eq!(
            body.get("reason").and_then(Value::as_str),
            Some("interaction_confirmation_required")
        );
    }

    #[test]
    fn confirm_proposal_rejects_an_unknown_interaction() {
        let path = write_path();
        let mut payload = JsonObject::new();
        payload.insert("workspace_id".to_owned(), Value::String("ws".to_owned()));
        payload.insert(
            "interaction_id".to_owned(),
            Value::String("missing".to_owned()),
        );
        let body = path.confirm_proposal(&payload).expect("confirm");
        assert_eq!(body.get("status").and_then(Value::as_str), Some("rejected"));
        assert_eq!(
            body.get("reason").and_then(Value::as_str),
            Some("completed_interaction_not_found")
        );
    }

    #[test]
    fn confirm_proposal_marks_the_interaction_confirmed() {
        let path = write_path();
        let interaction = path
            .submit_interaction(&interaction_payload())
            .expect("submit");
        let interaction_id = interaction
            .get("interaction_id")
            .and_then(Value::as_str)
            .expect("interaction id")
            .to_owned();
        let mut payload = JsonObject::new();
        payload.insert("workspace_id".to_owned(), Value::String("ws".to_owned()));
        payload.insert(
            "interaction_id".to_owned(),
            Value::String(interaction_id.clone()),
        );
        payload.insert("confirmed".to_owned(), Value::Bool(true));
        let body = path.confirm_proposal(&payload).expect("confirm");
        assert_eq!(
            body.get("status").and_then(Value::as_str),
            Some("confirmed")
        );
        assert_eq!(body.get("confirmed").and_then(Value::as_bool), Some(true));
        let stored = path.get_interaction("ws", &interaction_id).expect("stored");
        assert_eq!(
            stored.get("status").and_then(Value::as_str),
            Some("confirmed")
        );
    }

    #[test]
    fn http_interaction_routes_round_trip() {
        let handler = build_workbench_handler(
            Arc::new(write_path()),
            None,
            Vec::new(),
            WorkbenchHttpAuth::default(),
        );
        let submitted = handler.handle(HttpRequestContext {
            method: "POST".to_owned(),
            path: "/api/interactions".to_owned(),
            query: HashMap::new(),
            headers: HashMap::new(),
            body: Some(r#"{"workspace_id":"ws","query_text":"hello"}"#.to_owned()),
        });
        assert_eq!(submitted.status, 202);
        let interaction_id = submitted
            .body
            .get("interaction_id")
            .and_then(Value::as_str)
            .expect("interaction id")
            .to_owned();
        let mut query = HashMap::new();
        query.insert("workspace_id".to_owned(), vec!["ws".to_owned()]);
        query.insert("interaction_id".to_owned(), vec![interaction_id]);
        let fetched = handler.handle(HttpRequestContext {
            method: "GET".to_owned(),
            path: "/api/interactions".to_owned(),
            query,
            headers: HashMap::new(),
            body: None,
        });
        assert_eq!(fetched.status, 200);
        assert_eq!(
            fetched.body.get("status").and_then(Value::as_str),
            Some("pending")
        );
    }

    #[test]
    fn http_interaction_route_requires_query_parameters() {
        let handler = build_workbench_handler(
            Arc::new(write_path()),
            None,
            Vec::new(),
            WorkbenchHttpAuth::default(),
        );
        let response = handler.handle(HttpRequestContext {
            method: "GET".to_owned(),
            path: "/api/interactions".to_owned(),
            query: HashMap::new(),
            headers: HashMap::new(),
            body: None,
        });
        assert_eq!(response.status, 400);
    }

    #[test]
    fn http_interaction_route_reports_not_found() {
        let handler = build_workbench_handler(
            Arc::new(write_path()),
            None,
            Vec::new(),
            WorkbenchHttpAuth::default(),
        );
        let mut query = HashMap::new();
        query.insert("workspace_id".to_owned(), vec!["ws".to_owned()]);
        query.insert("interaction_id".to_owned(), vec!["missing".to_owned()]);
        let response = handler.handle(HttpRequestContext {
            method: "GET".to_owned(),
            path: "/api/interactions".to_owned(),
            query,
            headers: HashMap::new(),
            body: None,
        });
        assert_eq!(response.status, 404);
    }

    struct MinimalApi;

    impl WorkbenchApi for MinimalApi {
        fn readiness(&self) -> JsonObject {
            JsonObject::new()
        }

        fn close(&self) {}
    }

    #[test]
    fn http_write_path_routes_fail_closed_without_a_write_path() {
        let handler = build_workbench_handler(
            Arc::new(MinimalApi),
            None,
            Vec::new(),
            WorkbenchHttpAuth::default(),
        );
        for path in [
            "/api/proposal/validate",
            "/api/proposal/confirm",
            "/api/interactions",
        ] {
            let response = handler.handle(HttpRequestContext {
                method: "POST".to_owned(),
                path: path.to_owned(),
                query: HashMap::new(),
                headers: HashMap::new(),
                body: Some("{}".to_owned()),
            });
            assert_eq!(response.status, 503, "route {path} must fail closed");
        }
    }
}
