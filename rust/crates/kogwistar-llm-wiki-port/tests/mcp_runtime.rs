use std::collections::BTreeMap;

use serde_json::json;

use kogwistar_llm_wiki_port::cli_runtime::InMemoryCliRuntime;
use kogwistar_llm_wiki_port::mcp_runtime::InMemoryMcpGateway;
use kogwistar_llm_wiki_port::mcp_server::dispatch;
use kogwistar_llm_wiki_port::models::IngestPipelineRequest;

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

    assert_eq!(result["workspace_id"], "other-ws");
    assert_eq!(result["nodes"], json!([]));
}

#[test]
fn ingest_tool_runs_end_to_end_without_python() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let result = dispatch(
        "ingest",
        &json!({
            "workspace_id": "ws",
            "source_uri": "https://example.com/source.md",
            "raw_text": "alpha beta gamma",
            "title": "Source",
        }),
        &gateway,
    )
    .unwrap();
    assert_eq!(result["command"], "ingest");
    assert_eq!(result["workspace_id"], "ws");
    assert_eq!(result["source_uri"], "https://example.com/source.md");
}

#[test]
fn source_tool_returns_not_found_without_python() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let result = dispatch(
        "source",
        &json!({"workspace_id": "ws", "source_uri": "https://example.com/missing.md"}),
        &gateway,
    )
    .unwrap();
    assert_eq!(result["command"], "source");
    assert_eq!(result["workspace_id"], "ws");
    assert_eq!(result["found"], false);
}

#[test]
fn reingest_tool_accepts_without_python() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let result = dispatch(
        "reingest",
        &json!({"workspace_id": "ws", "source_uri": "https://example.com/source.md"}),
        &gateway,
    )
    .unwrap();
    assert_eq!(result["command"], "reingest");
    assert_eq!(result["workspace_id"], "ws");
    assert_eq!(result["status"], "reingested");
}

#[test]
fn maintain_tool_accepts_without_python() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let result = dispatch(
        "maintain",
        &json!({
            "workspace_id": "ws",
            "topic": "graph hygiene",
            "objective": "tidy links",
        }),
        &gateway,
    )
    .unwrap();
    assert_eq!(result["command"], "maintain");
    assert_eq!(result["workspace_id"], "ws");
    assert_eq!(result["status"], "queued");
    assert!(!result["job_ids"].as_array().expect("job ids").is_empty());
}

#[test]
fn hypergraph_search_tool_returns_empty_hits_without_python() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let result = dispatch(
        "hypergraph_search",
        &json!({"workspace_id": "ws", "query_text": "alpha"}),
        &gateway,
    )
    .unwrap();
    assert_eq!(result["command"], "hypergraph_search");
    assert_eq!(result["workspace_id"], "ws");
    assert_eq!(result["hits"], json!([]));
    assert_eq!(result["count"], 0);
}

#[test]
fn history_tool_returns_empty_events_without_python() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let result = dispatch("history", &json!({"workspace_id": "ws"}), &gateway).unwrap();
    assert_eq!(result["command"], "history");
    assert_eq!(result["workspace_id"], "ws");
    assert_eq!(result["events"], json!([]));
    assert_eq!(result["count"], 0);
}

#[test]
fn memory_recall_tool_runs_without_python() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let result = dispatch(
        "memory_recall",
        &json!({"workspace_id": "ws", "query_text": "decision"}),
        &gateway,
    )
    .unwrap();
    assert_eq!(result["command"], "memory_recall");
    assert_eq!(result["workspace_id"], "ws");
}

#[test]
fn memory_capture_tool_runs_without_python() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let result = dispatch(
        "memory_capture",
        &json!({
            "workspace_id": "ws",
            "record": {
                "workspace_id": "ws",
                "session_id": "s1",
                "kind": "decision",
                "statement": "use Rust",
                "confidence": "verified",
                "rationale": "test rationale",
                "evidence": [{"kind": "source_span", "evidence_id": "e1"}],
            },
        }),
        &gateway,
    )
    .unwrap();
    assert_eq!(result["command"], "memory_capture");
    assert_eq!(result["captured"], 1);
}

#[test]
fn memory_capture_rejects_empty_records() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let err = dispatch(
        "memory_capture",
        &json!({"workspace_id": "ws", "records": []}),
        &gateway,
    )
    .unwrap_err();
    assert!(err.to_string().contains("requires at least one record"));
}

#[test]
fn memory_review_tool_runs_without_python() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let result = dispatch(
        "memory_review",
        &json!({"workspace_id": "ws", "limit": 10}),
        &gateway,
    )
    .unwrap();
    assert_eq!(result["command"], "memory_review");
    assert_eq!(result["workspace_id"], "ws");
}

#[test]
fn multimodal_capture_tool_runs_without_python() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let result = dispatch(
        "multimodal_capture",
        &json!({
            "workspace_id": "ws",
            "units": [{
                "view_id": "unit-1",
                "workspace_id": "ws",
                "source_id": "src-1",
                "source_revision_id": "rev-1",
                "modality": "text",
                "locator": {"kind": "file"},
            }],
        }),
        &gateway,
    )
    .unwrap();
    assert_eq!(result["command"], "multimodal_capture");
    assert_eq!(result["workspace_id"], "ws");
    assert_eq!(result["captured"], 1);
}

#[test]
fn multimodal_index_tool_runs_without_python() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let result = dispatch(
        "multimodal_index",
        &json!({"workspace_id": "ws", "batch_size": 4}),
        &gateway,
    )
    .unwrap();
    assert_eq!(result["command"], "multimodal_index");
    assert_eq!(result["workspace_id"], "ws");
}

#[test]
fn multimodal_search_tool_returns_hits_without_python() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let result = dispatch(
        "multimodal_search",
        &json!({"workspace_id": "ws", "query_text": "query"}),
        &gateway,
    )
    .unwrap();
    assert_eq!(result["command"], "multimodal_search");
    assert_eq!(result["workspace_id"], "ws");
}

#[test]
fn multimodal_status_tool_reports_pending_without_python() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let result = dispatch(
        "multimodal_status",
        &json!({"workspace_id": "ws"}),
        &gateway,
    )
    .unwrap();
    assert_eq!(result["command"], "multimodal_status");
    assert_eq!(result["workspace_id"], "ws");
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
fn all_18_mcp_tools_are_dispatched_through_runtime() {
    let runtime = InMemoryCliRuntime::default();
    let gateway = InMemoryMcpGateway::new(runtime);
    let specs = kogwistar_llm_wiki_port::mcp_server::tool_specs().unwrap();
    assert_eq!(
        specs.len(),
        18,
        "MCP tool specs must define exactly 18 tools"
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
    ] {
        assert!(names.contains(&name), "tool {name} missing from MCP specs");
        let args = if name == "memory_capture" {
            json!({"workspace_id": "ws", "record": {"workspace_id": "ws", "kind": "decision", "statement": "t", "rationale": "r", "confidence": "verified"}})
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
            json!({"workspace_id": "ws", "units": []})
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
