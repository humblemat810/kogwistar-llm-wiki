use serde_json::{json, Value};

use kogwistar_llm_wiki_port::mcp_runtime::InMemoryMcpGateway;
use kogwistar_llm_wiki_port::mcp_server::handle_stdio_message;

fn call(gateway: &InMemoryMcpGateway, method: &str, params: Value, request_id: &str) -> Value {
    let message = json!({
        "jsonrpc": "2.0",
        "id": request_id,
        "method": method,
        "params": params,
    });
    handle_stdio_message(&message, gateway)
        .expect("MCP response")
        .expect("MCP result")
}

fn structured(response: &Value) -> &Value {
    &response["result"]["structuredContent"]
}

#[test]
fn success_trace_includes_runtime_and_tool() {
    let gateway = InMemoryMcpGateway::default();
    let response = call(
        &gateway,
        "tools/call",
        json!({
            "name": "ingest",
            "arguments": {
                "workspace_id": "trace-ws",
                "source_uri": "https://example.com/trace.md",
                "title": "Trace source",
                "raw_text": "trace evidence",
            },
        }),
        "req-success",
    );
    assert_eq!(response["result"]["isError"], false);
    let trace = structured(&response);
    assert_eq!(trace["runtime"], "rust");
    assert_eq!(trace["command"], "ingest");
    assert_eq!(trace["workspace_id"], "trace-ws");
    assert_eq!(trace["request_id"], "req-success");
    assert!(trace["trace_id"]
        .as_str()
        .is_some_and(|value| !value.is_empty()));
    assert!(trace["run_id"]
        .as_str()
        .is_some_and(|value| !value.is_empty()));
    assert_eq!(trace["persistence_outcome"], "committed");
}

#[test]
fn denial_trace_reports_unknown_tool_without_hiding() {
    let gateway = InMemoryMcpGateway::default();
    let response = call(
        &gateway,
        "tools/call",
        json!({"name": "nonexistent_tool", "arguments": {"workspace_id": "ws"}}),
        "req-denial",
    );
    assert_eq!(response["result"]["isError"], true);
    let trace = structured(&response);
    assert_eq!(trace["runtime"], "rust");
    assert_eq!(trace["command"], "nonexistent_tool");
    assert_eq!(trace["request_id"], "req-denial");
    assert_eq!(trace["persistence_outcome"], "failed");
    assert!(trace["error"]
        .as_str()
        .is_some_and(|message| message.contains("unknown tool")));
}

#[test]
fn persistence_failure_trace_surfaces_error() {
    let gateway = InMemoryMcpGateway::default();
    let response = call(
        &gateway,
        "tools/call",
        json!({
            "name": "ingest",
            "arguments": {"workspace_id": "ws"},
        }),
        "req-persistence-failure",
    );
    assert_eq!(response["result"]["isError"], true);
    let trace = structured(&response);
    assert_eq!(trace["runtime"], "rust");
    assert_eq!(trace["command"], "ingest");
    assert_eq!(trace["request_id"], "req-persistence-failure");
    assert_eq!(trace["persistence_outcome"], "failed");
    assert!(trace["error"]
        .as_str()
        .is_some_and(|message| message.contains("source_uri")));
}

#[test]
fn search_trace_carries_workspace_and_count() {
    let gateway = InMemoryMcpGateway::default();
    let ingest = call(
        &gateway,
        "tools/call",
        json!({
            "name": "ingest",
            "arguments": {
                "workspace_id": "trace-ws",
                "source_uri": "https://example.com/trace.md",
                "title": "Trace source",
                "raw_text": "trace evidence",
            },
        }),
        "req-ingest",
    );
    let response = call(
        &gateway,
        "tools/call",
        json!({
            "name": "search",
            "arguments": {
                "workspace_id": "trace-ws",
                "query_text": "trace evidence",
            },
        }),
        "req-search",
    );
    let trace = structured(&response);
    assert_eq!(trace["command"], "search");
    assert_eq!(trace["workspace_id"], "trace-ws");
    assert_eq!(trace["count"], 1);
    assert_eq!(trace["persistence_outcome"], "not_applicable");
    assert_ne!(trace["run_id"], structured(&ingest)["run_id"]);
}

#[test]
fn cross_workspace_search_does_not_leak_trace() {
    let gateway = InMemoryMcpGateway::default();
    call(
        &gateway,
        "tools/call",
        json!({
            "name": "ingest",
            "arguments": {
                "workspace_id": "private-ws",
                "source_uri": "https://example.com/private.md",
                "title": "Private",
                "raw_text": "private data",
            },
        }),
        "req-private-ingest",
    );
    let response = call(
        &gateway,
        "tools/call",
        json!({
            "name": "search",
            "arguments": {
                "workspace_id": "other-ws",
                "query_text": "private data",
            },
        }),
        "req-public-search",
    );
    let trace = structured(&response);
    assert_eq!(trace["workspace_id"], "other-ws");
    assert_eq!(trace["count"], 0);
    assert_eq!(trace["persistence_outcome"], "not_applicable");
}
