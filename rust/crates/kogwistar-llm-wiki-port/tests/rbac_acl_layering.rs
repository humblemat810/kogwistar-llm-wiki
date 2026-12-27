use kogwistar_llm_wiki_port::cli_runtime::InMemoryCliRuntime;
use kogwistar_llm_wiki_port::configuration::identity::LlmWikiIdentity;
use kogwistar_llm_wiki_port::configuration::workspace::{
    parse_personal_namespace, GraphSpace, WorkspaceNamespaces,
};
use kogwistar_llm_wiki_port::mcp_runtime::InMemoryMcpGateway;
use kogwistar_llm_wiki_port::mcp_server::McpGateway;
use kogwistar_llm_wiki_port::personal_write::{
    authorize_personal_write_target, personal_write_ids,
};
use serde_json::json;

fn identity(storage_ns: &str) -> LlmWikiIdentity {
    LlmWikiIdentity::new(
        "alice",
        ["read"],
        "end_user",
        "tenant-a",
        &["team-a"],
        json!({"sub": "alice", "role": "end_user"}),
        "kogwistar_jwt",
    )
    .with_personal_context(["personal:alice"], storage_ns)
}

#[test]
fn graph_space_and_personal_namespace_mirror_python() {
    assert_eq!(GraphSpace::Personal.as_str(), "personal");
    assert_eq!(
        GraphSpace::Personal.as_str().parse::<GraphSpace>().unwrap(),
        GraphSpace::Personal
    );
    let namespaces = WorkspaceNamespaces {
        workspace_id: "team-a".to_owned(),
    };
    assert_eq!(
        namespaces.personal_space("alice"),
        "ws:team-a:personal:alice"
    );
    assert_eq!(
        parse_personal_namespace("ws:team-a:personal:alice").unwrap(),
        ("team-a".to_owned(), "alice".to_owned())
    );
    assert!(parse_personal_namespace("ws:team-a:g:personal").is_none());
}

#[test]
fn personal_write_authorization_resolves_storage_ns() {
    let authorized = identity("ws:team-a:personal:alice");
    assert_eq!(
        authorize_personal_write_target(&authorized, "team-a").unwrap(),
        "ws:team-a:personal:alice"
    );

    let missing = identity("");
    assert_eq!(
        authorize_personal_write_target(&missing, "team-a")
            .unwrap_err()
            .message,
        "personal_write requires a storage_ns claim"
    );

    let mismatched = identity("ws:team-b:personal:alice");
    assert_eq!(
        authorize_personal_write_target(&mismatched, "team-a")
            .unwrap_err()
            .message,
        "personal_write namespace mismatch for workspace 'team-a'"
    );
}

#[test]
fn mcp_personal_write_is_deterministic_and_idempotent() {
    let gateway = InMemoryMcpGateway::new(InMemoryCliRuntime::default())
        .with_identity(identity("ws:team-a:personal:alice"));
    let arguments = json!({
        "workspace_id": "team-a",
        "content": "Remember my preferred deployment is Fly.io",
        "title": "Deployment preference",
    });

    let first = gateway.call_mcp_tool("personal_write", &arguments).unwrap();
    let ids = personal_write_ids(
        "team-a",
        "alice",
        "Remember my preferred deployment is Fly.io",
    );
    assert_eq!(first["written"], true);
    assert_eq!(first["already_present"], false);
    assert_eq!(first["node_id"], ids.node_id.to_string());
    assert_eq!(first["namespace"], "ws:team-a:personal:alice");

    let second = gateway.call_mcp_tool("personal_write", &arguments).unwrap();
    assert_eq!(second["node_id"], first["node_id"]);
    assert_eq!(second["already_present"], true);
}
