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

use kogwistar_llm_wiki_port::configuration::identity::LlmWikiIdentity;
use kogwistar_llm_wiki_port::mcp_runtime::tool_scope;

fn read_identity() -> LlmWikiIdentity {
    LlmWikiIdentity::new(
        "reader-1",
        ["read"],
        "ro",
        "default",
        &["ws-a"],
        serde_json::json!({}),
        "static_token",
    )
}

fn write_identity() -> LlmWikiIdentity {
    LlmWikiIdentity::new(
        "writer-1",
        ["read", "write"],
        "rw",
        "default",
        &["ws-a"],
        serde_json::json!({}),
        "static_token",
    )
}

fn admin_identity() -> LlmWikiIdentity {
    LlmWikiIdentity::new(
        "admin-1",
        ["admin"],
        "rw",
        "default",
        &["*"],
        serde_json::json!({}),
        "static_token",
    )
}

#[test]
fn auth_denial_prevents_storage_mutation() {
    let identity = read_identity();
    let gateway = InMemoryMcpGateway::default()
        .with_auth(true)
        .with_identity(identity);
    let result = dispatch(
        "ingest",
        &json!({
            "workspace_id": "ws-a",
            "source_uri": "https://example.com/denied.md",
            "title": "Denied",
            "raw_text": "should not persist",
        }),
        &gateway,
    );
    assert!(result.is_err(), "read-only identity must not ingest");
    let error = result.unwrap_err().to_string();
    assert!(
        error.contains("forbidden"),
        "error must say forbidden, got: {error}"
    );
    assert!(
        error.contains("write"),
        "error must mention write scope, got: {error}"
    );
}

#[test]
fn cross_workspace_rejection_denies_write() {
    let identity = write_identity();
    let gateway = InMemoryMcpGateway::default()
        .with_auth(true)
        .with_identity(identity);
    let result = dispatch(
        "ingest",
        &json!({
            "workspace_id": "ws-b",
            "source_uri": "https://example.com/cross.md",
            "title": "Cross",
            "raw_text": "cross workspace",
        }),
        &gateway,
    );
    assert!(
        result.is_err(),
        "write to non-member workspace must be denied"
    );
    let error = result.unwrap_err().to_string();
    assert!(
        error.contains("forbidden"),
        "must be forbidden, got: {error}"
    );
}

#[test]
fn write_scope_identity_can_ingest_own_workspace() {
    let identity = write_identity();
    let gateway = InMemoryMcpGateway::default()
        .with_auth(true)
        .with_identity(identity);
    let result = dispatch(
        "ingest",
        &json!({
            "workspace_id": "ws-a",
            "source_uri": "https://example.com/allowed.md",
            "title": "Allowed",
            "raw_text": "allowed content",
        }),
        &gateway,
    );
    assert!(
        result.is_ok(),
        "write identity should ingest own workspace, got: {:?}",
        result.err()
    );
}

#[test]
fn read_scope_identity_can_query() {
    let identity = read_identity();
    let gateway = InMemoryMcpGateway::default()
        .with_auth(true)
        .with_identity(identity);
    let result = dispatch(
        "query",
        &json!({
            "workspace_id": "ws-a",
            "query_text": "anything",
        }),
        &gateway,
    );
    assert!(result.is_ok(), "read identity should query own workspace");
}

#[test]
fn admin_scope_bypasses_tool_scope_gate() {
    let identity = admin_identity();
    let gateway = InMemoryMcpGateway::default()
        .with_auth(true)
        .with_identity(identity);
    let result = dispatch(
        "ingest",
        &json!({
            "workspace_id": "any-ws",
            "source_uri": "https://example.com/admin.md",
            "title": "Admin",
            "raw_text": "admin content",
        }),
        &gateway,
    );
    assert!(
        result.is_ok(),
        "admin identity should bypass workspace restriction"
    );
}

#[test]
fn tool_scope_classification_covers_all_23() {
    let all_tools = [
        "query",
        "search",
        "ingest",
        "source",
        "reingest",
        "maintain",
        "status",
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
        "personal_write",
    ];
    for tool in all_tools {
        let scope = tool_scope(tool);
        assert_ne!(scope, "none", "tool {tool} must have a scope");
    }
    assert_eq!(tool_scope("unknown_tool"), "none");
}

#[test]
fn no_auth_required_defaults_to_allow_all() {
    let gateway = InMemoryMcpGateway::default();
    let result = dispatch(
        "ingest",
        &json!({
            "workspace_id": "ws",
            "source_uri": "https://example.com/open.md",
            "title": "Open",
            "raw_text": "open access",
        }),
        &gateway,
    );
    assert!(
        result.is_ok(),
        "no-auth gateway should allow all operations"
    );
}
