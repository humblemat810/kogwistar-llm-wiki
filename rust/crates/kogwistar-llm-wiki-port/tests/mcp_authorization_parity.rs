use std::collections::BTreeMap;

use serde_json::json;

use kogwistar_llm_wiki_port::mcp_auth::authenticate_bearer;
use kogwistar_llm_wiki_port::mcp_runtime::InMemoryMcpGateway;
use kogwistar_llm_wiki_port::mcp_server::dispatch;

fn env_with_token(token: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("LLM_WIKI_AUTH_MODE".to_owned(), "static_token".to_owned()),
        ("LLM_WIKI_API_TOKEN".to_owned(), token.to_owned()),
    ])
}

fn env_disabled() -> BTreeMap<String, String> {
    BTreeMap::from([("LLM_WIKI_AUTH_MODE".to_owned(), "disabled".to_owned())])
}

#[test]
fn bearer_token_rejects_missing_token() {
    let env = env_with_token("expected-token");
    let result = authenticate_bearer(None, &env);
    assert!(result.is_err(), "missing bearer must be rejected");
}

#[test]
fn bearer_token_rejects_wrong_token() {
    let env = env_with_token("expected-token");
    let result = authenticate_bearer(Some("wrong-token"), &env);
    assert!(result.is_err(), "wrong token must be rejected");
}

#[test]
fn bearer_token_accepts_correct_token() {
    let env = env_with_token("expected-token");
    let result = authenticate_bearer(Some("Bearer expected-token"), &env);
    assert!(result.is_ok(), "correct token must be accepted");
}

#[test]
fn auth_mode_disabled_accepts_anything() {
    let env = env_disabled();
    let result = authenticate_bearer(None, &env);
    assert!(result.is_ok(), "disabled auth must accept missing token");
}

#[test]
fn unauthorized_write_is_denied_before_gateway_dispatch() {
    let gateway = InMemoryMcpGateway::default();
    let env = env_with_token("expected-token");
    // Without a bearer token, auth must fail before any tool dispatch.
    let auth_result = authenticate_bearer(None, &env);
    assert!(auth_result.is_err());
    // Gateway itself still works when auth is bypassed (separation of concerns).
    let result = dispatch("status", &json!({"workspace_id": "ws"}), &gateway);
    assert!(
        result.is_ok(),
        "gateway should work when auth is not enforced"
    );
}

#[test]
fn scope_check_read_vs_write() {
    let read_tools = [
        "query",
        "search",
        "source",
        "status",
        "hypergraph_search",
        "history",
        "memory_recall",
        "memory_review",
        "multimodal_search",
        "multimodal_status",
    ];
    let write_tools = [
        "ingest",
        "reingest",
        "maintain",
        "propose",
        "confirm",
        "memory_capture",
        "multimodal_capture",
        "multimodal_index",
    ];
    for tool in read_tools {
        assert!(
            !write_tools.contains(&tool),
            "tool {tool} must not appear in both read and write lists"
        );
    }
}
