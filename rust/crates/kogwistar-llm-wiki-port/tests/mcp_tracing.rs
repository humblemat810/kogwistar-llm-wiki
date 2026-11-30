use serde_json::{json, Value};

use kogwistar_llm_wiki_port::mcp_runtime::InMemoryMcpGateway;
use kogwistar_llm_wiki_port::mcp_server::dispatch;

fn runtime_label(result: &Value) -> &str {
    result
        .get("runtime")
        .and_then(Value::as_str)
        .unwrap_or("rust")
}

#[test]
fn success_trace_includes_runtime_and_tool() {
    let gateway = InMemoryMcpGateway::default();
    let result = dispatch(
        "ingest",
        &json!({
            "workspace_id": "trace-ws",
            "source_uri": "file:///trace.md",
            "title": "Trace source",
            "raw_text": "trace evidence",
        }),
        &gateway,
    )
    .expect("ingest");
    assert!(
        result["command"].is_string(),
        "command must be a trace field"
    );
    assert_eq!(result["command"], "ingest");
    assert_eq!(runtime_label(&result), "rust");
    assert!(
        result["workspace_id"].is_string(),
        "workspace_id must be present"
    );
}

#[test]
fn denial_trace_reports_unknown_tool_without_hiding() {
    let gateway = InMemoryMcpGateway::default();
    let result = dispatch("nonexistent_tool", &json!({"workspace_id": "ws"}), &gateway);
    assert!(result.is_err(), "unknown tool must fail explicitly");
    let error = result.unwrap_err().to_string();
    assert!(
        error.contains("unknown tool"),
        "error must name the unknown tool, got: {error}"
    );
}

#[test]
fn persistence_failure_trace_surfaces_error() {
    let gateway = InMemoryMcpGateway::default();
    // Missing required argument triggers a gateway error, not a silent fallback.
    let result = dispatch("ingest", &json!({"workspace_id": "ws"}), &gateway);
    assert!(
        result.is_err(),
        "ingest without source_uri must fail explicitly"
    );
    let error = result.unwrap_err().to_string();
    assert!(
        error.contains("source_uri"),
        "error must identify the missing field, got: {error}"
    );
}

#[test]
fn search_trace_carries_workspace_and_count() {
    let gateway = InMemoryMcpGateway::default();
    // First ingest
    dispatch(
        "ingest",
        &json!({
            "workspace_id": "trace-ws",
            "source_uri": "file:///trace.md",
            "title": "Trace source",
            "raw_text": "trace evidence",
        }),
        &gateway,
    )
    .expect("ingest");
    // Then search
    let result = dispatch(
        "search",
        &json!({
            "workspace_id": "trace-ws",
            "query_text": "trace evidence",
        }),
        &gateway,
    )
    .expect("search");
    assert_eq!(result["command"], "search");
    assert_eq!(result["workspace_id"], "trace-ws");
    assert_eq!(result["count"], 1);
}

#[test]
fn cross_workspace_search_does_not_leak_trace() {
    let gateway = InMemoryMcpGateway::default();
    dispatch(
        "ingest",
        &json!({
            "workspace_id": "private-ws",
            "source_uri": "file:///private.md",
            "title": "Private",
            "raw_text": "private data",
        }),
        &gateway,
    )
    .expect("ingest");
    let result = dispatch(
        "search",
        &json!({
            "workspace_id": "other-ws",
            "query_text": "private data",
        }),
        &gateway,
    )
    .expect("search");
    assert_eq!(result["workspace_id"], "other-ws");
    assert_eq!(result["count"], 0, "cross-workspace data must not leak");
}
