use serde_json::json;
use tempfile::TempDir;

use kogwistar_llm_wiki_port::mcp_runtime::InMemoryMcpGateway;
use kogwistar_llm_wiki_port::mcp_server::dispatch;

fn ingest(gateway: &InMemoryMcpGateway, title: &str, text: &str) -> serde_json::Value {
    dispatch(
        "ingest",
        &json!({
            "workspace_id": "tool-ws",
            "source_uri": "https://example.com/tool.md",
            "title": title,
            "raw_text": text,
        }),
        gateway,
    )
    .expect("ingest")
}

#[test]
fn source_and_reingest_reflect_current_document() {
    let gateway = InMemoryMcpGateway::default();
    let first = ingest(&gateway, "First title", "first evidence");
    let source_document_id = first["source_document_id"].as_str().expect("source id");

    let source = dispatch(
        "source",
        &json!({
            "workspace_id": "tool-ws",
            "source_document_id": source_document_id,
        }),
        &gateway,
    )
    .expect("source");
    assert_eq!(source["found"], true);
    assert_eq!(source["title"], "First title");

    let reingest = dispatch(
        "reingest",
        &json!({
            "workspace_id": "tool-ws",
            "source_uri": "https://example.com/tool.md",
            "title": "Second title",
            "raw_text": "second evidence",
        }),
        &gateway,
    )
    .expect("reingest");
    assert_eq!(reingest["status"], "reingested");
    assert_eq!(reingest["source_document_id"], source_document_id);

    let search = dispatch(
        "search",
        &json!({"workspace_id": "tool-ws", "query_text": "second evidence"}),
        &gateway,
    )
    .expect("search");
    assert_eq!(search["count"], 1);
    assert_eq!(search["nodes"][0]["label"], "Second title");
}

#[test]
fn maintain_history_and_hypergraph_search_return_real_state() {
    let gateway = InMemoryMcpGateway::default();
    ingest(&gateway, "Graph source", "graph evidence");

    let maintained = dispatch(
        "maintain",
        &json!({
            "workspace_id": "tool-ws",
            "topic": "topic-a",
            "objective": "connect evidence",
        }),
        &gateway,
    )
    .expect("maintain");
    assert_eq!(maintained["status"], "queued");
    assert!(!maintained["job_ids"]
        .as_array()
        .expect("job ids")
        .is_empty());

    let history =
        dispatch("history", &json!({"workspace_id": "tool-ws"}), &gateway).expect("history");
    assert!(history["count"].as_u64().expect("count") >= 1);

    let hypergraph = dispatch(
        "hypergraph_search",
        &json!({"workspace_id": "tool-ws", "query_text": "graph evidence"}),
        &gateway,
    )
    .expect("hypergraph search");
    assert_eq!(hypergraph["count"], 1);
}

#[test]
fn propose_and_confirm_persist_an_interaction() {
    let gateway = InMemoryMcpGateway::default();
    let proposed = dispatch(
        "propose",
        &json!({
            "workspace_id": "tool-ws",
            "request": {"question": "connect evidence"},
            "proposal": {"relationship": "supports"},
        }),
        &gateway,
    )
    .expect("propose");
    assert_eq!(proposed["status"], "proposed");
    let interaction_id = proposed["interaction_id"].as_str().expect("interaction id");

    let confirmed = dispatch(
        "confirm",
        &json!({
            "workspace_id": "tool-ws",
            "interaction_id": interaction_id,
            "confirmed": true,
        }),
        &gateway,
    )
    .expect("confirm");
    assert_eq!(confirmed["status"], "confirmed");
    assert_eq!(confirmed["interaction_id"], interaction_id);
}

#[test]
fn maintenance_and_interactions_survive_gateway_restart() {
    let directory = TempDir::new().expect("temp dir");
    let path = directory.path().join("state.json");
    let gateway = InMemoryMcpGateway::persistent(&path).expect("gateway");
    let maintained = dispatch(
        "maintain",
        &json!({"workspace_id": "tool-ws", "topic": "durable-topic"}),
        &gateway,
    )
    .expect("maintain");
    assert!(!maintained["job_ids"]
        .as_array()
        .expect("job ids")
        .is_empty());
    drop(gateway);

    let reopened = InMemoryMcpGateway::persistent(&path).expect("reopen");
    let history =
        dispatch("history", &json!({"workspace_id": "tool-ws"}), &reopened).expect("history");
    assert!(history["count"].as_u64().expect("count") >= 1);
}

#[test]
fn local_source_uri_is_rejected_like_python() {
    let gateway = InMemoryMcpGateway::default();
    let result = dispatch(
        "ingest",
        &json!({
            "workspace_id": "tool-ws",
            "source_uri": "file:///local.md",
            "raw_text": "must be rejected",
        }),
        &gateway,
    );
    let error = result.expect_err("file URI must fail");
    assert!(error.to_string().contains("local filesystem"));
}
