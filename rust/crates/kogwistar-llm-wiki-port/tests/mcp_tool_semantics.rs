use serde_json::json;
use tempfile::TempDir;

use kogwistar_llm_wiki_port::curation_guideline::CurationGuidelineStore;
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

// --- curation_guideline tool (mirrors Python AgentCurationToolsMixin) -----

#[test]
fn curation_guideline_set_get_clear_roundtrip() {
    let dir = TempDir::new().expect("tempdir");
    let gateway =
        InMemoryMcpGateway::default().with_curation_store(CurationGuidelineStore::new(dir.path()));

    // get on an empty store reports absent (Python "present": false).
    let absent = dispatch(
        "curation_guideline",
        &json!({"workspace_id": "tool-ws"}),
        &gateway,
    )
    .expect("get absent");
    assert_eq!(absent["operation"], "get");
    assert_eq!(absent["present"], false);
    assert!(absent["guideline"].is_null());

    // set persists through the store and echoes the Python payload shape.
    let set = dispatch(
        "curation_guideline",
        &json!({
            "workspace_id": "tool-ws",
            "operation": "set",
            "guideline": "Prefer process concepts.",
        }),
        &gateway,
    )
    .expect("set");
    assert_eq!(set["operation"], "set");
    assert_eq!(set["present_before"], false);
    let payload = &set["guideline"];
    assert_eq!(payload["guideline"], "Prefer process concepts.");
    assert_eq!(payload["version"], 1);
    assert_eq!(payload["workspace_id"], "tool-ws");
    assert!(payload["guideline_digest"]
        .as_str()
        .expect("digest")
        .starts_with("sha256:"));
    assert!(payload["updated_at_ms"].as_i64().expect("updated_at_ms") > 0);

    // The written file lands in the Python layout and reads back through the
    // same store (cross-language file compatibility is frozen in the unit
    // tests and the Python cross-language test).
    let stored = CurationGuidelineStore::new(dir.path())
        .read("tool-ws")
        .expect("stored guideline");
    assert_eq!(
        stored.guideline_digest,
        payload["guideline_digest"].as_str().expect("digest")
    );

    // get now reports the stored guideline.
    let present = dispatch(
        "curation_guideline",
        &json!({"workspace_id": "tool-ws", "operation": "get"}),
        &gateway,
    )
    .expect("get present");
    assert_eq!(present["present"], true);
    assert_eq!(
        present["guideline"]["guideline"],
        "Prefer process concepts."
    );

    // clear removes it and reports present_before.
    let cleared = dispatch(
        "curation_guideline",
        &json!({"workspace_id": "tool-ws", "operation": "clear"}),
        &gateway,
    )
    .expect("clear");
    assert_eq!(cleared["operation"], "clear");
    assert_eq!(cleared["present_before"], true);
    assert!(cleared["guideline"].is_null());
    assert!(CurationGuidelineStore::new(dir.path())
        .read("tool-ws")
        .is_none());
}

#[test]
fn curation_guideline_requires_store_and_validates_input() {
    // Without a configured store the tool fails closed (Python parity).
    let bare = InMemoryMcpGateway::default();
    let error = dispatch(
        "curation_guideline",
        &json!({"workspace_id": "tool-ws", "operation": "set", "guideline": "text."}),
        &bare,
    )
    .expect_err("store required");
    assert!(error.to_string().contains("store"));

    let dir = TempDir::new().expect("tempdir");
    let gateway =
        InMemoryMcpGateway::default().with_curation_store(CurationGuidelineStore::new(dir.path()));

    let missing_workspace = dispatch("curation_guideline", &json!({"operation": "get"}), &gateway)
        .expect_err("workspace_id required");
    assert!(missing_workspace.to_string().contains("workspace_id"));

    let blank = dispatch(
        "curation_guideline",
        &json!({"workspace_id": "tool-ws", "operation": "set", "guideline": "   "}),
        &gateway,
    )
    .expect_err("blank guideline");
    assert!(blank.to_string().contains("blank"));
    assert!(CurationGuidelineStore::new(dir.path())
        .read("tool-ws")
        .is_none());

    let unknown = dispatch(
        "curation_guideline",
        &json!({"workspace_id": "tool-ws", "operation": "delete"}),
        &gateway,
    )
    .expect_err("unknown operation");
    assert!(unknown.to_string().contains("operation"));
}

#[test]
fn curation_guideline_response_payload_matches_python_shape() {
    let dir = TempDir::new().expect("tempdir");
    let gateway =
        InMemoryMcpGateway::default().with_curation_store(CurationGuidelineStore::new(dir.path()));
    let set = dispatch(
        "curation_guideline",
        &json!({
            "workspace_id": "tool-ws",
            "operation": "set",
            "guideline": "Shared text.",
            "extraction_guideline": "Favor entity mentions.",
            "salience": ["process"],
            "demote": ["vendor"],
            "version": 2,
        }),
        &gateway,
    )
    .expect("set scoped");
    let payload = &set["guideline"];
    // Python model_dump(mode="json") emits every key; nulls included.
    for key in [
        "version",
        "workspace_id",
        "guideline",
        "extraction_guideline",
        "curation_guideline",
        "orientation_hints",
        "guideline_digest",
        "updated_at_ms",
    ] {
        assert!(payload.get(key).is_some(), "missing key {key}");
    }
    assert_eq!(payload["version"], 2);
    assert_eq!(payload["extraction_guideline"], "Favor entity mentions.");
    assert!(payload["curation_guideline"].is_null());
    assert_eq!(payload["orientation_hints"]["salience"], json!(["process"]));
    assert_eq!(payload["orientation_hints"]["demote"], json!(["vendor"]));
    // Scoped sections join the digest payload (Python _normalized_digest_payload).
    assert!(set["present_before"] == false);
}
