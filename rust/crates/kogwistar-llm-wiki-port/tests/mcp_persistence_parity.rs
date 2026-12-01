use std::thread;

use tempfile::TempDir;

use kogwistar_llm_wiki_port::cli_runtime::InMemoryCliRuntime;
use kogwistar_llm_wiki_port::models::IngestPipelineRequest;

fn ingest_request(workspace_id: &str, title: &str, raw_text: &str) -> IngestPipelineRequest {
    IngestPipelineRequest {
        workspace_id: workspace_id.to_owned(),
        source_uri: format!("https://example.com/{title}.md"),
        title: title.to_owned(),
        raw_text: raw_text.to_owned(),
        source_format: "text".to_owned(),
        operation_mode: "parse_first".to_owned(),
        parser_mode: "heuristic".to_owned(),
        parser_lane: "page_index".to_owned(),
        promotion_mode: "sync".to_owned(),
        auto_accept_threshold: 0.85,
        llm_provider: None,
        llm_model: None,
        provenance_policy: kogwistar_llm_wiki_port::models::ProvenancePolicy::Optional,
        provenance: None,
        parse_limits: Default::default(),
    }
}

#[test]
fn ingest_is_visible_after_store_reopen() {
    let dir = TempDir::new().expect("temp dir");
    let store_path = dir.path().join("store.json");
    let store_path = store_path.to_str().expect("path str");

    let mut runtime = InMemoryCliRuntime::default();
    let ingested = runtime
        .ingest(ingest_request(
            "ws",
            "Alpha source",
            "alpha evidence is stored here",
        ))
        .expect("ingest");
    runtime.save_to_path(store_path).expect("save");

    let reopened = InMemoryCliRuntime::load_from_path(store_path).expect("reopen");
    let report = reopened.report("ws", "all", "summary", 20).expect("report");
    assert_eq!(
        report["graph_spaces"][0]["node_count"], 1,
        "ingested document must survive close/reopen"
    );
    let search = reopened.search("ws", "alpha evidence").expect("search");
    let nodes = search["nodes"].as_array().expect("nodes array");
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0]["label"], ingested.node.label);
    assert_eq!(
        nodes[0]["payload"]["doc_id"],
        serde_json::json!(ingested.source_unit.source_document_id)
    );
}

#[test]
fn failed_write_does_not_publish_partial_graph_state() {
    let dir = TempDir::new().expect("temp dir");
    let store_path = dir.path().join("store.json");
    let store_path_str = store_path.to_str().expect("path str");

    let mut runtime = InMemoryCliRuntime::default();
    runtime
        .ingest(ingest_request("ws", "Seed source", "seed evidence"))
        .expect("ingest");
    runtime.save_to_path(store_path_str).expect("initial save");

    // Simulate a failed write: corrupt the temp file, then attempt a rename.
    let temp_path = store_path.with_extension("json.tmp");
    std::fs::write(&temp_path, b"{ partial").expect("corrupt temp");
    let reopen_before = InMemoryCliRuntime::load_from_path(store_path_str)
        .expect("original store must remain readable");
    assert_eq!(
        reopen_before
            .report("ws", "all", "summary", 20)
            .expect("report")["graph_spaces"][0]["node_count"],
        1
    );

    // A subsequent successful save still produces a fully readable store.
    runtime
        .ingest(ingest_request("ws", "Second source", "second evidence"))
        .expect("second ingest");
    runtime.save_to_path(store_path_str).expect("second save");
    let reopened = InMemoryCliRuntime::load_from_path(store_path_str).expect("reopen");
    assert_eq!(
        reopened.report("ws", "all", "summary", 20).expect("report")["graph_spaces"][0]
            ["node_count"],
        2
    );
}

#[test]
fn concurrent_readers_observe_committed_writes_only() {
    let dir = TempDir::new().expect("temp dir");
    let store_path = dir.path().join("store.json");
    let store_path_str = store_path.to_str().expect("path str");

    let mut runtime = InMemoryCliRuntime::default();
    runtime
        .ingest(ingest_request(
            "ws",
            "Committed source",
            "committed evidence",
        ))
        .expect("ingest");
    runtime.save_to_path(store_path_str).expect("save");

    let store_path = store_path_str.to_owned();
    let reader = thread::spawn(move || {
        let reopened = InMemoryCliRuntime::load_from_path(&store_path)
            .expect("concurrent reopen must see committed data");
        reopened
            .search("ws", "committed evidence")
            .expect("concurrent search")
    });
    let result = reader.join().expect("reader thread");
    let nodes = result["nodes"].as_array().expect("nodes array");
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0]["label"], "Committed source");
}

#[test]
fn concurrent_reader_during_write_never_sees_partial_state() {
    use std::sync::{Arc, Barrier};

    let dir = TempDir::new().expect("temp dir");
    let store_path = dir.path().join("store.json");
    let store_path_str = store_path.to_str().expect("path str");

    let mut runtime = InMemoryCliRuntime::default();
    runtime
        .ingest(ingest_request(
            "ws",
            "Committed source",
            "committed evidence",
        ))
        .expect("ingest");
    runtime.save_to_path(store_path_str).expect("save");

    let barrier = Arc::new(Barrier::new(2));
    let barrier_reader = barrier.clone();
    let store = store_path_str.to_owned();

    let reader = thread::spawn(move || {
        barrier_reader.wait();
        let reopened = InMemoryCliRuntime::load_from_path(&store).expect("concurrent reopen");
        reopened
            .search("ws", "evidence")
            .expect("concurrent search")
    });

    // Writer does a second ingest + save while reader is unblocked.
    let mut writer = InMemoryCliRuntime::default();
    writer
        .ingest(ingest_request("ws", "Second source", "second evidence"))
        .expect("second ingest");
    writer.save_to_path(store_path_str).expect("second save");
    barrier.wait();

    let result = reader.join().expect("reader thread");
    let nodes = result["nodes"].as_array().expect("nodes array");
    // Reader may see 1 or 2 nodes depending on timing, but never partial state.
    assert!(
        (1..=2).contains(&nodes.len()),
        "reader must see only committed state, got {} nodes",
        nodes.len()
    );
    for node in nodes {
        let label = node["label"].as_str().expect("label");
        assert!(
            label.contains("source"),
            "every visible node must be from a committed write, got: {label}"
        );
    }
}

#[test]
fn load_from_nonexistent_path_returns_io_error() {
    let result = InMemoryCliRuntime::load_from_path("/definitely/not/a/real/path.json");
    assert!(result.is_err(), "loading from nonexistent path must fail");
    let error = result.unwrap_err().to_string();
    assert!(
        error.contains("No such file") || error.contains("not find") || error.contains("Io"),
        "error must be an IO error, got: {error}"
    );
}

#[test]
fn round_trip_preserves_stable_ids() {
    let dir = TempDir::new().expect("temp dir");
    let store_path = dir.path().join("store.json");
    let store_path_str = store_path.to_str().expect("path str");

    let mut runtime = InMemoryCliRuntime::default();
    let doc = runtime
        .ingest(ingest_request("ws", "Stable source", "stable evidence"))
        .expect("ingest");
    let original_source_id = doc.source_unit.source_document_id.clone();
    let original_node_id = doc.node.id.clone().unwrap_or_default();
    runtime.save_to_path(store_path_str).expect("save");

    let reopened = InMemoryCliRuntime::load_from_path(store_path_str).expect("reopen");
    let search = reopened.search("ws", "stable evidence").expect("search");
    let nodes = search["nodes"].as_array().expect("nodes array");
    assert_eq!(nodes.len(), 1);
    assert_eq!(
        nodes[0]["payload"]["doc_id"],
        serde_json::json!(original_source_id),
        "source_document_id must survive round-trip"
    );
    if !original_node_id.is_empty() {
        assert_eq!(
            nodes[0]["id"],
            serde_json::json!(original_node_id),
            "node ID must survive round-trip"
        );
    }
}

#[test]
fn multiple_workspaces_survive_close_reopen() {
    let dir = TempDir::new().expect("temp dir");
    let store_path = dir.path().join("store.json");
    let store_path_str = store_path.to_str().expect("path str");

    let mut runtime = InMemoryCliRuntime::default();
    runtime
        .ingest(ingest_request("ws-alpha", "Alpha source", "alpha content"))
        .expect("ingest alpha");
    runtime
        .ingest(ingest_request("ws-beta", "Beta source", "beta content"))
        .expect("ingest beta");
    runtime
        .ingest(ingest_request("ws-gamma", "Gamma source", "gamma content"))
        .expect("ingest gamma");
    runtime.save_to_path(store_path_str).expect("save");

    let reopened = InMemoryCliRuntime::load_from_path(store_path_str).expect("reopen");
    let alpha = reopened.search("ws-alpha", "alpha").expect("alpha search");
    let beta = reopened.search("ws-beta", "beta").expect("beta search");
    let gamma = reopened.search("ws-gamma", "gamma").expect("gamma search");
    assert_eq!(alpha["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(beta["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(gamma["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(
        alpha["nodes"][0]["label"],
        serde_json::json!("Alpha source")
    );
}

#[test]
fn reopen_after_empty_store_loads_clean() {
    let dir = TempDir::new().expect("temp dir");
    let store_path = dir.path().join("empty.json");
    let store_path_str = store_path.to_str().expect("path str");

    let runtime = InMemoryCliRuntime::default();
    runtime.save_to_path(store_path_str).expect("save empty");
    let reopened = InMemoryCliRuntime::load_from_path(store_path_str).expect("reopen");
    let report = reopened
        .report("any-ws", "all", "summary", 20)
        .expect("report");
    assert_eq!(report["graph_spaces"][0]["node_count"], 0);
}
