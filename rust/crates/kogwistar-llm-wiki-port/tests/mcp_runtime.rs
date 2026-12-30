use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::json;
use sha2::{Digest, Sha256};

use kogwistar_llm_wiki_port::cli_runtime::InMemoryCliRuntime;
use kogwistar_llm_wiki_port::llm_client::{LlmClient, LlmProviderError};
use kogwistar_llm_wiki_port::mcp_runtime::InMemoryMcpGateway;
use kogwistar_llm_wiki_port::mcp_server::dispatch;
use kogwistar_llm_wiki_port::models::IngestPipelineRequest;

struct MockLlmClient {
    response: String,
}

impl LlmClient for MockLlmClient {
    fn call_async<'a>(
        &'a self,
        prompt: &'a str,
    ) -> kogwistar_llm_wiki_port::http_client::HttpFuture<'a, Result<String, LlmProviderError>>
    {
        let response = format!("{}: {}", self.response, prompt);
        Box::pin(async move { Ok(response) })
    }
}

impl std::fmt::Debug for MockLlmClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MockLlmClient")
            .field("response", &self.response)
            .finish()
    }
}

fn request() -> IngestPipelineRequest {
    IngestPipelineRequest {
        workspace_id: "ws".to_string(),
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
        provenance_policy: kogwistar_llm_wiki_port::models::ProvenancePolicy::Optional,
        provenance: None,
        parse_limits: BTreeMap::new(),
    }
}

#[test]
fn status_tool_runs_end_to_end_without_python() {
    let mut runtime = InMemoryCliRuntime::default();
    runtime.ingest(request()).unwrap();
    let gateway = InMemoryMcpGateway::new(runtime);
    let result = dispatch("status", &json!({"workspace_id": "ws"}), &gateway).unwrap();
    assert_eq!(result["workspace_id"], "ws");
    assert_eq!(result["graph_spaces"][0]["node_count"], 1);
}

#[test]
fn query_tool_returns_grounded_absence_without_python() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let result = dispatch(
        "query",
        &json!({"workspace_id": "ws", "query_text": "alpha"}),
        &gateway,
    )
    .unwrap();
    assert_eq!(result["answer"]["text"], "No matching knowledge yet.");
    assert_eq!(result["answer"]["workspace_id"], "ws");
}

#[test]
fn search_tool_returns_empty_hits_without_python() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let result = dispatch(
        "search",
        &json!({"workspace_id": "ws", "query_text": "alpha"}),
        &gateway,
    )
    .unwrap();
    assert_eq!(result["command"], "search");
    assert_eq!(result["workspace_id"], "ws");
    assert_eq!(result["hits"], json!([]));
    assert_eq!(result["count"], 0);
}

#[test]
fn ingest_then_search_returns_grounded_hit() {
    let gateway = InMemoryMcpGateway::default();
    let ingested = dispatch(
        "ingest",
        &json!({
            "workspace_id": "ws",
            "source_uri": "https://example.com/alpha.md",
            "title": "Alpha source",
            "raw_text": "alpha evidence is stored in this document",
        }),
        &gateway,
    )
    .unwrap();

    let result = dispatch(
        "search",
        &json!({"workspace_id": "ws", "query_text": "alpha evidence"}),
        &gateway,
    )
    .unwrap();

    let nodes = result["nodes"].as_array().expect("lens nodes array");
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0]["label"], "Alpha source");
    assert_eq!(
        nodes[0]["payload"]["summary"],
        "alpha evidence is stored in this document"
    );
    assert_eq!(
        nodes[0]["payload"]["doc_id"],
        ingested["source_document_id"]
    );
    let node_id = nodes[0]["id"].as_str().expect("node id must be a string");
    assert!(
        !node_id.is_empty() && node_id.len() >= 32,
        "node ID must be a non-empty stable ID, got: {node_id}"
    );
    assert_ne!(
        nodes[0]["id"], ingested["source_document_id"],
        "node ID must be distinct from source_document_id (graph node, not source doc)"
    );
}

#[test]
fn search_is_workspace_scoped() {
    let gateway = InMemoryMcpGateway::default();
    dispatch(
        "ingest",
        &json!({
            "workspace_id": "private-ws",
            "source_uri": "https://example.com/private.md",
            "title": "Private alpha source",
            "raw_text": "alpha private knowledge",
        }),
        &gateway,
    )
    .unwrap();

    let result = dispatch(
        "search",
        &json!({"workspace_id": "other-ws", "query_text": "alpha"}),
        &gateway,
    )
    .unwrap();

    let nodes = result["nodes"].as_array().expect("lens nodes array");
    assert_eq!(nodes.len(), 0);
}

#[test]
fn query_tool_llm_mode_fail_closed_when_not_configured() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let err = dispatch(
        "query",
        &json!({
            "workspace_id": "ws",
            "query_text": "alpha",
            "llm_mode": "generative",
        }),
        &gateway,
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("no LLM client configured"),
        "expected fail-closed error, got: {err}"
    );
}

#[test]
fn query_tool_llm_mode_returns_generated_answer_when_configured() {
    let gateway = InMemoryMcpGateway::new_with_llm_client(Arc::new(MockLlmClient {
        response: "synthesized".to_owned(),
    }));
    let result = dispatch(
        "query",
        &json!({
            "workspace_id": "ws",
            "query_text": "what is alpha?",
            "llm_mode": "generative",
        }),
        &gateway,
    )
    .unwrap();
    assert_eq!(result["llm_mode"], "generative");
    assert!(result["answer"]["text"]
        .as_str()
        .unwrap()
        .contains("synthesized"));
    assert_eq!(result["answer"]["workspace_id"], "ws");
}

#[test]
fn query_tool_llm_mode_generates_from_context_when_knowledge_exists() {
    let gateway = InMemoryMcpGateway::default();
    dispatch(
        "ingest",
        &json!({
            "workspace_id": "ws",
            "source_uri": "https://example.com/alpha.md",
            "title": "Alpha source",
            "raw_text": "alpha evidence is stored in this document",
        }),
        &gateway,
    )
    .unwrap();

    let mut runtime = InMemoryCliRuntime::default();
    runtime.ingest(request()).unwrap();
    let gateway = InMemoryMcpGateway::new_with_llm_client_and_runtime(
        Arc::new(MockLlmClient {
            response: "llm-answer".to_owned(),
        }),
        runtime,
    );

    let result = dispatch(
        "query",
        &json!({
            "workspace_id": "ws",
            "query_text": "alpha evidence",
            "llm_mode": "generative",
        }),
        &gateway,
    )
    .unwrap();
    assert_eq!(result["llm_mode"], "generative");
    assert!(result["answer"]["text"]
        .as_str()
        .unwrap()
        .contains("llm-answer"));
}

#[test]
fn ingest_then_search_returns_grounded_hit_with_gateway_default() {
    let gateway = InMemoryMcpGateway::default();
    dispatch(
        "ingest",
        &json!({
            "workspace_id": "ws",
            "source_uri": "https://example.com/alpha.md",
            "title": "Alpha source",
            "raw_text": "alpha evidence is stored in this document",
        }),
        &gateway,
    )
    .unwrap();

    let result = dispatch(
        "search",
        &json!({"workspace_id": "ws", "query_text": "alpha evidence"}),
        &gateway,
    )
    .unwrap();

    let nodes = result["nodes"].as_array().expect("lens nodes array");
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0]["label"], "Alpha source");
}

#[test]
fn propose_tool_returns_proposal_without_python() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let result = dispatch(
        "propose",
        &json!({
            "workspace_id": "ws",
            "request": {"kind": "patch"},
            "proposal": {"change": "add node"},
        }),
        &gateway,
    )
    .unwrap();
    assert_eq!(result["command"], "propose");
    assert_eq!(result["status"], "proposed");
    assert!(!result["interaction_id"].is_null());
}

#[test]
fn confirm_tool_returns_confirmed_without_python() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let proposed = dispatch(
        "propose",
        &json!({
            "workspace_id": "ws",
            "request": {"kind": "patch"},
            "proposal": {"change": "add node"},
        }),
        &gateway,
    )
    .unwrap();
    let interaction_id = proposed["interaction_id"].as_str().unwrap();
    let result = dispatch(
        "confirm",
        &json!({
            "workspace_id": "ws",
            "interaction_id": interaction_id,
            "confirmed": true,
        }),
        &gateway,
    )
    .unwrap();
    assert_eq!(result["command"], "confirm");
    assert_eq!(result["confirmed"], true);
    assert_eq!(result["status"], "confirmed");
}

#[test]
fn confirm_tool_returns_declined_without_python() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let proposed = dispatch(
        "propose",
        &json!({
            "workspace_id": "ws",
            "request": {"kind": "patch"},
            "proposal": {"change": "add node"},
        }),
        &gateway,
    )
    .unwrap();
    let interaction_id = proposed["interaction_id"].as_str().unwrap();
    let result = dispatch(
        "confirm",
        &json!({
            "workspace_id": "ws",
            "interaction_id": interaction_id,
            "confirmed": false,
        }),
        &gateway,
    )
    .unwrap();
    assert_eq!(result["command"], "confirm");
    assert_eq!(result["confirmed"], false);
    assert_eq!(result["status"], "declined");
}

#[test]
fn unknown_tool_is_rejected() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let err = dispatch("no_such_tool", &json!({}), &gateway).unwrap_err();
    assert!(err.to_string().contains("unknown tool: no_such_tool"));
}

#[test]
fn all_23_mcp_tools_are_dispatched_through_runtime() {
    let runtime = InMemoryCliRuntime::default();
    // The curation_guideline tool requires a guideline store, so this
    // dispatch sweep runs against a temp-dir-backed store.
    let curation_dir = tempfile::TempDir::new().expect("tempdir");
    let gateway = InMemoryMcpGateway::new(runtime).with_curation_store(
        kogwistar_llm_wiki_port::curation_guideline::CurationGuidelineStore::new(
            curation_dir.path(),
        ),
    );
    gateway.register_multimodal_source_map(json!({
        "workspace_id": "ws", "source_namespace": "ws", "source_id": "source-1", "source_revision_id": "source-1@rev-1",
        "raw_text": "a rabbit in a lecture", "source_digest": format!("{:x}", Sha256::digest(b"a rabbit in a lecture"))
    })).unwrap();
    let specs = kogwistar_llm_wiki_port::mcp_server::tool_specs().unwrap();
    assert_eq!(
        specs.len(),
        23,
        "MCP tool specs must define exactly 23 tools"
    );
    let names: Vec<_> = specs.iter().map(|s| s.name.as_str()).collect();
    let mut interaction_id = None;
    for name in [
        "status",
        "query",
        "search",
        "ingest",
        "source",
        "reingest",
        "maintain",
        "hypergraph_search",
        "history",
        "memory_recall",
        "memory_capture",
        "memory_review",
        "multimodal_capture",
        "multimodal_index",
        "multimodal_search",
        "multimodal_status",
        "propose",
        "confirm",
        "curation_guideline",
        "document_edit",
        "node_history",
        "knowledge_diff",
    ] {
        assert!(names.contains(&name), "tool {name} missing from MCP specs");
        let args = if name == "memory_capture" {
            json!({"workspace_id": "ws", "record": {"workspace_id": "ws", "kind": "decision", "statement": "t", "rationale": "r", "confidence": "verified", "evidence": []}})
        } else if name == "ingest" || name == "reingest" {
            json!({"workspace_id": "ws", "source_uri": "https://example.com/test.md"})
        } else if name == "propose" {
            json!({
                "workspace_id": "ws",
                "request": {"kind": "patch"},
                "proposal": {"change": "add node"},
            })
        } else if name == "confirm" {
            json!({
                "workspace_id": "ws",
                "interaction_id": interaction_id.as_deref().unwrap_or("missing"),
                "confirmed": true,
            })
        } else if name == "multimodal_capture" {
            json!({"workspace_id": "ws", "units": [{"view_id": "view-1", "workspace_id": "ws", "source_id": "source-1", "source_revision_id": "source-1@rev-1", "source_namespace": "ws", "modality": "text", "locator": {"start_char": 0, "end_char": 21}, "text": "a rabbit in a lecture"}]})
        } else if name == "node_history" {
            json!({"workspace_id": "ws", "node_id": "node-not-found"})
        } else {
            json!({"workspace_id": "ws"})
        };
        let result = dispatch(name, &args, &gateway);
        let value = match result {
            Ok(value) => value,
            Err(error) => panic!("tool {name} must be handled by MCP runtime: {error}"),
        };
        if name == "propose" {
            interaction_id = value["interaction_id"].as_str().map(str::to_owned);
        }
    }
}
