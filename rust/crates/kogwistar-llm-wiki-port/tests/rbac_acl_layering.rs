use kogwistar_llm_wiki_port::cli_runtime::InMemoryCliRuntime;
use kogwistar_llm_wiki_port::configuration::identity::{identity_can, LlmWikiIdentity};
use kogwistar_llm_wiki_port::configuration::workspace::{
    parse_personal_namespace, GraphSpace, WorkspaceNamespaces,
};
use kogwistar_llm_wiki_port::mcp_runtime::InMemoryMcpGateway;
use kogwistar_llm_wiki_port::mcp_server::McpGateway;
use kogwistar_llm_wiki_port::namespace_acl::workspace_acl_metadata;
use kogwistar_llm_wiki_port::personal_write::{
    authorize_personal_write_target, personal_write_ids,
};
use kogwistar_llm_wiki_port::tool_policy::{
    authorize_tool, curated_only_lens_arguments, END_USER_ALLOWED_TOOLS,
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

fn role_identity(role: &str, scopes: &[&str]) -> LlmWikiIdentity {
    LlmWikiIdentity::new(
        "alice",
        scopes,
        role,
        "tenant-a",
        &["team-a"],
        json!({"sub": "alice", "role": role}),
        "kogwistar_jwt",
    )
}

#[test]
fn curator_and_admin_roles_mirror_python_identity() {
    // Mirrors Python `LlmWikiIdentity.can`: rw/admin/curator grant write.
    let curator = role_identity("curator", &["read"]);
    assert!(identity_can(&curator, "write"));
    assert!(identity_can(&curator, "read"));
    let admin = role_identity("admin", &["read"]);
    assert!(identity_can(&admin, "write"));
    let end_user = role_identity("end_user", &["read"]);
    assert!(!identity_can(&end_user, "write"));
    let unknown = role_identity("mystery", &["read"]);
    assert!(!identity_can(&unknown, "write"));
}

#[test]
fn end_user_tool_policy_mirror_python() {
    // Mirrors Python `agent/tool_policy.py::authorize_tool`.
    let end_user = identity("ws:team-a:personal:alice");
    for tool in END_USER_ALLOWED_TOOLS {
        assert!(authorize_tool(Some(&end_user), tool).is_ok());
    }
    for tool in [
        "source",
        "reingest",
        "maintain",
        "document_edit",
        "curation_guideline",
    ] {
        let error = authorize_tool(Some(&end_user), tool).unwrap_err();
        assert_eq!(error.status, 403);
        assert!(error.message.contains("end_user"));
    }
    let curator = role_identity("curator", &["read", "write"]);
    authorize_tool(Some(&curator), "document_edit").unwrap();
    assert!(authorize_tool(None, "document_edit").is_ok());
}

#[test]
fn curated_only_lens_arguments_mirror_python() {
    // Mirrors Python `agent/tool_policy.py::curated_only_lens_arguments`.
    let end_user = identity("ws:team-a:personal:alice");
    let arguments = json!({"workspace_id": "team-a", "graph_spaces": ["source", "base_kg"]});
    let pinned = curated_only_lens_arguments(Some(&end_user), "search", &arguments);
    assert_eq!(pinned["graph_spaces"], json!(["curated_kg"]));
    let untouched = curated_only_lens_arguments(Some(&end_user), "personal_write", &arguments);
    assert_eq!(untouched["graph_spaces"], json!(["source", "base_kg"]));
    let curator = role_identity("curator", &["read", "write"]);
    let unpinned = curated_only_lens_arguments(Some(&curator), "search", &arguments);
    assert_eq!(unpinned["graph_spaces"], json!(["source", "base_kg"]));
}

#[test]
fn workspace_acl_metadata_mirror_python() {
    // Mirrors Python `security/namespace_acl.py::workspace_acl_metadata`.
    let curated = workspace_acl_metadata("team-a", "curated_kg", "", false);
    assert_eq!(curated["visibility"], json!("group"));
    assert_eq!(
        curated["shared_with_groups"],
        json!(["workspace:team-a:readers", "workspace:team-a:editors"])
    );
    let source = workspace_acl_metadata("team-a", "source", "", false);
    assert_eq!(
        source["shared_with_groups"],
        json!(["workspace:team-a:editors"])
    );
    let unapproved = workspace_acl_metadata("team-a", "wisdom", "", false);
    assert_eq!(
        unapproved["shared_with_groups"],
        json!(["workspace:team-a:editors"])
    );
    let approved = workspace_acl_metadata("team-a", "wisdom", "", true);
    assert_eq!(
        approved["shared_with_groups"],
        json!(["workspace:team-a:readers", "workspace:team-a:editors"])
    );
    let personal = workspace_acl_metadata("team-a", "personal", "alice", false);
    assert_eq!(
        personal,
        json!({"visibility": "private", "owner_id": "alice"})
    );
}

#[test]
fn mcp_dispatch_denies_end_user_editor_tools_and_allows_personal_write() {
    // An end_user token that also carries a write scope claim must still be
    // blocked from editor tools by the tool policy (defense in depth).
    let scoped = LlmWikiIdentity::new(
        "alice",
        ["read", "write"],
        "end_user",
        "tenant-a",
        &["team-a"],
        json!({"sub": "alice", "role": "end_user"}),
        "kogwistar_jwt",
    )
    .with_personal_context(["personal:alice"], "ws:team-a:personal:alice");
    let gateway = InMemoryMcpGateway::new(InMemoryCliRuntime::default()).with_identity(scoped);
    let denied = gateway.call_mcp_tool("document_edit", &json!({"workspace_id": "team-a"}));
    let message = format!("{:?}", denied.unwrap_err());
    assert!(message.contains("end_user"), "unexpected denial: {message}");
    let allowed = gateway.call_mcp_tool(
        "personal_write",
        &json!({
            "workspace_id": "team-a",
            "content": "Remember my preferred deployment is Fly.io",
        }),
    );
    assert!(allowed.is_ok());
}
