use std::fs;

use serde_json::json;
use tempfile::TempDir;

use kogwistar_llm_wiki_port::mcp_runtime::InMemoryMcpGateway;
use kogwistar_llm_wiki_port::mcp_server::dispatch;

#[test]
fn mcp_ingest_survives_gateway_restart() {
    let directory = TempDir::new().expect("temp dir");
    let store_path = directory.path().join("llm-wiki-store.json");

    let gateway = InMemoryMcpGateway::persistent(&store_path).expect("persistent gateway");
    let ingest = dispatch(
        "ingest",
        &json!({
            "workspace_id": "durable-ws",
            "source_uri": "https://example.com/durable.md",
            "title": "Durable source",
            "raw_text": "durable MCP evidence",
        }),
        &gateway,
    )
    .expect("ingest");
    assert_eq!(ingest["status"], "ingested");
    assert!(fs::metadata(&store_path).expect("store metadata").len() > 0);
    drop(gateway);

    let reopened = InMemoryMcpGateway::persistent(&store_path).expect("reopen gateway");
    let search = dispatch(
        "search",
        &json!({
            "workspace_id": "durable-ws",
            "query_text": "durable MCP evidence",
        }),
        &reopened,
    )
    .expect("search");
    assert_eq!(search["count"], 1);
    assert_eq!(search["nodes"][0]["label"], "Durable source");
}

#[test]
fn mcp_source_finds_persisted_document() {
    let directory = TempDir::new().expect("temp dir");
    let store_path = directory.path().join("llm-wiki-store.json");
    let gateway = InMemoryMcpGateway::persistent(&store_path).expect("persistent gateway");
    let ingest = dispatch(
        "ingest",
        &json!({
            "workspace_id": "source-ws",
            "source_uri": "https://example.com/source.md",
            "title": "Source lookup",
            "raw_text": "source lookup evidence",
        }),
        &gateway,
    )
    .expect("ingest");
    let source_document_id = ingest["source_document_id"].as_str().expect("source id");

    let source = dispatch(
        "source",
        &json!({
            "workspace_id": "source-ws",
            "source_document_id": source_document_id,
        }),
        &gateway,
    )
    .expect("source");
    assert_eq!(source["found"], true);
    assert_eq!(source["source_document_id"], source_document_id);
    assert_eq!(source["source_uri"], "https://example.com/source.md");
}
