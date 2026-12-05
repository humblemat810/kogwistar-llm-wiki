// Frozen acceptance batch for the W3C trace context contract.
//
// The vectors come from the shared fixture so the Python edge and the Rust
// edge cannot drift apart.

use kogwistar_llm_wiki_port::w3c_trace::{
    W3cTraceContext, W3cTraceContextError, parse_trace_context_headers,
};
use serde_json::Value;

const FIXTURE: &str =
    include_str!("../../../../tests/fixtures/w3c-trace-context-v1.json");

fn fixture() -> Value {
    serde_json::from_str(FIXTURE).expect("fixture parses")
}

#[test]
fn the_valid_vectors_parse_into_every_w3c_field() {
    let fixture = fixture();
    for case in fixture["valid"].as_array().expect("valid cases") {
        let tracestate = case["tracestate"].as_str();
        let context = W3cTraceContext::parse_headers(
            case["traceparent"].as_str().expect("traceparent"),
            tracestate,
        )
        .expect("valid context");
        let expected = &case["expected"];
        assert_eq!(context.trace_id, expected["trace_id"].as_str().unwrap());
        assert_eq!(context.span_id, expected["span_id"].as_str().unwrap());
        assert_eq!(
            context.parent_span_id,
            expected["parent_span_id"].as_str().map(str::to_owned)
        );
        assert_eq!(
            context.trace_flags,
            expected["trace_flags"].as_u64().expect("flags") as u8
        );
        assert_eq!(
            context.tracestate,
            expected["tracestate"].as_str().map(str::to_owned)
        );
        assert_eq!(context.to_traceparent(), case["rendered"].as_str().unwrap());
    }
}

#[test]
fn the_invalid_vectors_are_rejected_with_the_expected_reason() {
    let fixture = fixture();
    for case in fixture["invalid"].as_array().expect("invalid cases") {
        let error = W3cTraceContext::parse_traceparent(
            case["traceparent"].as_str().expect("traceparent"),
        )
        .expect_err("invalid context");
        let expected = case["error"].as_str().expect("error");
        let actual = match error {
            W3cTraceContextError::InvalidTraceparent => "invalid_traceparent",
            W3cTraceContextError::UnsupportedVersion => "unsupported_version",
            W3cTraceContextError::InvalidTraceId => "invalid_trace_id",
            W3cTraceContextError::InvalidSpanId => "invalid_span_id",
            W3cTraceContextError::InvalidTraceFlags => "invalid_trace_flags",
            W3cTraceContextError::InvalidTracestate => "invalid_tracestate",
        };
        assert_eq!(actual, expected, "case {}", case["name"]);
    }
}

#[test]
fn the_header_helper_ignores_a_malformed_context() {
    assert!(parse_trace_context_headers(&[]).is_none());
    assert!(parse_trace_context_headers(&[("traceparent".to_owned(), "nonsense".to_owned())]).is_none());
    let parsed = parse_trace_context_headers(&[
        (
            "traceparent".to_owned(),
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".to_owned(),
        ),
        ("tracestate".to_owned(), "vendor=value".to_owned()),
    ])
    .expect("valid context");
    assert_eq!(parsed.tracestate.as_deref(), Some("vendor=value"));
}

#[test]
fn the_trace_payload_shape_keeps_every_field() {
    let context = W3cTraceContext::parse_headers(
        "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
        Some("vendor=value"),
    )
    .expect("valid context");
    let payload = context.to_value();
    assert_eq!(payload["trace_id"], "4bf92f3577b34da6a3ce929d0e0e4736");
    assert_eq!(payload["span_id"], "00f067aa0ba902b7");
    assert_eq!(payload["trace_flags"], 1);
    assert_eq!(payload["tracestate"], "vendor=value");
    assert!(payload.get("parent_span_id").is_none());
}

struct SuccessGateway;

impl kogwistar_llm_wiki_port::mcp_server::McpGateway for SuccessGateway {
    fn call_mcp_tool(
        &self,
        _name: &str,
        _arguments: &serde_json::Value,
    ) -> Result<serde_json::Value, kogwistar_llm_wiki_port::mcp_server::McpServerError> {
        Ok(serde_json::json!({"ok": true}))
    }
}

#[test]
fn the_mcp_trace_payload_carries_the_w3c_context() {
    use kogwistar_llm_wiki_port::mcp_server::{
        handle_stdio_message_with_context, McpCallContext,
    };

    let context = McpCallContext {
        identity: None,
        trace_id: Some("legacy-trace".to_owned()),
        trace_context: Some(
            W3cTraceContext::parse_headers(
                "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
                Some("vendor=value"),
            )
            .expect("valid context"),
        ),
    };
    let message = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": "query", "arguments": {"workspace_id": "ws"}}
    });
    let response = handle_stdio_message_with_context(&message, &SuccessGateway, &context)
        .expect("call succeeds")
        .expect("response");
    let result = &response["result"];
    let structured = result
        .get("structuredContent")
        .unwrap_or_else(|| result.get("content").unwrap_or(result));

    assert_eq!(structured["trace_id"], "legacy-trace");
    assert_eq!(
        structured["trace_context"]["trace_id"],
        "4bf92f3577b34da6a3ce929d0e0e4736"
    );
    assert_eq!(structured["trace_context"]["span_id"], "00f067aa0ba902b7");
    assert_eq!(structured["trace_context"]["trace_flags"], 1);
    assert_eq!(structured["trace_context"]["tracestate"], "vendor=value");
}

#[test]
fn the_mcp_trace_payload_keeps_the_legacy_identifier_without_a_w3c_context() {
    use kogwistar_llm_wiki_port::mcp_server::{
        handle_stdio_message_with_context, McpCallContext,
    };

    let context = McpCallContext {
        identity: None,
        trace_id: Some("legacy-trace".to_owned()),
        trace_context: None,
    };
    let message = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": "query", "arguments": {"workspace_id": "ws"}}
    });
    let response = handle_stdio_message_with_context(&message, &SuccessGateway, &context)
        .expect("call succeeds")
        .expect("response");
    let result = &response["result"];
    let structured = result
        .get("structuredContent")
        .unwrap_or_else(|| result.get("content").unwrap_or(result));

    assert_eq!(structured["trace_id"], "legacy-trace");
    assert!(structured.get("trace_context").is_none());
}
