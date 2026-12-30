use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use kogwistar_llm_wiki_port::cli_runtime::InMemoryCliRuntime;
use kogwistar_llm_wiki_port::configuration::identity::LlmWikiIdentity;
use kogwistar_llm_wiki_port::mcp_runtime::{tool_scope, InMemoryMcpGateway};
use kogwistar_llm_wiki_port::mcp_server::{dispatch, tool_specs};

/// Every tool declared in the Python mcp_server.py must exist in the Rust
/// schema with a matching name, non-empty description, and an object
/// inputSchema with additionalProperties: false.
#[test]
fn all_23_tools_have_schema_description_and_object_input_schema() {
    let specs = tool_specs().expect("tool specs parse");
    assert_eq!(specs.len(), 23, "must match Python 23-tool surface");
    for spec in &specs {
        assert!(!spec.name.is_empty(), "tool name must not be empty");
        assert!(
            !spec.description.is_empty(),
            "tool {} must have a description",
            spec.name
        );
        assert!(
            spec.input_schema["type"] == json!("object"),
            "tool {} inputSchema.type must be 'object'",
            spec.name
        );
        assert!(
            spec.input_schema["additionalProperties"] == json!(false),
            "tool {} inputSchema must set additionalProperties: false",
            spec.name
        );
    }
}

/// Every tool has a non-"none" scope classification for auth enforcement.
#[test]
fn every_declared_tool_has_scope_classification() {
    let specs = tool_specs().expect("tool specs parse");
    for spec in &specs {
        let scope = tool_scope(&spec.name);
        assert_ne!(
            scope, "none",
            "tool {} must have a read or write scope",
            spec.name
        );
    }
    assert_eq!(
        tool_scope("nonexistent_tool"),
        "none",
        "unknown tools must not have a scope"
    );
}

/// Each supported tool dispatches without a Python runtime.
#[test]
fn every_supported_tool_dispatches_without_python() {
    // The curation_guideline tool requires a guideline store, so this
    // dispatch sweep runs against a temp-dir-backed store. The identity is
    // an editor-class role: end-user tool gating is verified separately in
    // tests/rbac_acl_layering.rs.
    let curation_dir = tempfile::TempDir::new().expect("tempdir");
    let gateway = InMemoryMcpGateway::new(InMemoryCliRuntime::default())
        .with_identity(
            LlmWikiIdentity::new(
                "alice",
                ["read", "write"],
                "rw",
                "tenant-a",
                &["ws"],
                json!({"sub": "alice", "role": "rw"}),
                "kogwistar_jwt",
            )
            .with_personal_context(["personal:alice"], "ws:ws:personal:alice"),
        )
        .with_curation_store(
            kogwistar_llm_wiki_port::curation_guideline::CurationGuidelineStore::new(
                curation_dir.path(),
            ),
        );
    gateway.register_multimodal_source_map(json!({
        "workspace_id": "ws", "source_namespace": "ws", "source_id": "source-1", "source_revision_id": "source-1@rev-1",
        "raw_text": "a rabbit in a lecture", "source_digest": format!("{:x}", Sha256::digest(b"a rabbit in a lecture"))
    })).unwrap();
    let specs = tool_specs().expect("tool specs parse");
    let mut interaction_id = None;

    for spec in &specs {
        let mut arguments = minimal_arguments(&spec.name);
        if spec.name == "confirm" {
            arguments["interaction_id"] = json!(interaction_id.as_deref().unwrap_or("missing"));
        }
        if spec.name == "curation_guideline" {
            arguments["operation"] = json!("get");
        }
        let result = dispatch(&spec.name, &arguments, &gateway);
        let value = match result {
            Ok(value) => value,
            Err(error) => panic!(
                "tool {} must dispatch without Python, got error: {error}",
                spec.name
            ),
        };
        if spec.name == "propose" {
            interaction_id = value["interaction_id"].as_str().map(str::to_owned);
        }
    }
}

/// Every unsupported tool fails explicitly with a clear error.
#[test]
fn unsupported_tool_fails_explicitly() {
    let gateway = InMemoryMcpGateway::new(InMemoryCliRuntime::default());
    let result = dispatch("definitely_not_a_tool", &json!({}), &gateway);
    assert!(result.is_err(), "unknown tool must fail");
    let error = result.unwrap_err().to_string();
    assert!(
        error.contains("unknown tool"),
        "error must be explicit, got: {error}"
    );
}

/// Read tools return structured data; write tools mutate the store.
#[test]
fn read_tools_return_data_and_write_tools_mutate() {
    let gateway = InMemoryMcpGateway::new(InMemoryCliRuntime::default());
    gateway.register_multimodal_source_map(json!({"workspace_id": "parity-ws", "source_namespace": "parity-ws", "source_id": "source-1", "source_revision_id": "source-1@rev-1"})).unwrap();

    // Write: ingest
    let ingest = dispatch(
        "ingest",
        &json!({
            "workspace_id": "parity-ws",
            "source_uri": "https://example.com/parity.md",
            "title": "Parity source",
            "raw_text": "parity evidence for tool contract",
        }),
        &gateway,
    )
    .expect("ingest");
    assert!(
        ingest["source_document_id"].is_string(),
        "ingest must return source_document_id"
    );

    // Read: search returns the ingested node
    let search = dispatch(
        "search",
        &json!({
            "workspace_id": "parity-ws",
            "query_text": "parity evidence",
        }),
        &gateway,
    )
    .expect("search");
    let nodes = search["nodes"].as_array().expect("nodes array");
    assert!(!nodes.is_empty(), "search must find the ingested node");
    assert_eq!(nodes[0]["label"], "Parity source");

    // Read: status shows node count
    let status =
        dispatch("status", &json!({"workspace_id": "parity-ws"}), &gateway).expect("status");
    assert_eq!(status["graph_spaces"][0]["node_count"], 1);

    // Write: memory_capture
    let capture = dispatch(
        "memory_capture",
        &json!({
            "workspace_id": "parity-ws",
            "record": {
                "workspace_id": "parity-ws", "session_id": "s1",
                "kind": "decision", "statement": "parity finding",
                "confidence": "verified", "rationale": "parity rationale",
                "evidence": [{"kind": "source_span", "evidence_id": "e1"}],
            },
        }),
        &gateway,
    );
    assert!(
        capture.is_ok(),
        "memory_capture must dispatch, got: {:?}",
        capture.err()
    );

    // Read: multimodal_status
    let mm_status = dispatch(
        "multimodal_status",
        &json!({
            "workspace_id": "parity-ws",
        }),
        &gateway,
    )
    .expect("multimodal_status");
    assert!(
        mm_status["pending_units"].is_u64(),
        "multimodal_status must report pending_units"
    );
}

/// Provide minimal valid arguments for each tool so dispatch succeeds.
fn minimal_arguments(tool: &str) -> Value {
    match tool {
        "query" => json!({"workspace_id": "ws", "query_text": "test"}),
        "search" => json!({"workspace_id": "ws", "query_text": "test"}),
        "ingest" => json!({"workspace_id": "ws", "source_uri": "https://example.com/t.md"}),
        "source" => json!({"workspace_id": "ws"}),
        "reingest" => json!({"workspace_id": "ws", "source_uri": "https://example.com/t.md"}),
        "maintain" => json!({"workspace_id": "ws", "topic": "test"}),
        "status" => json!({"workspace_id": "ws"}),
        "hypergraph_search" => json!({"workspace_id": "ws", "query_text": "test"}),
        "history" => json!({"workspace_id": "ws"}),
        "memory_recall" => json!({"workspace_id": "ws", "query_text": "test"}),
        "memory_capture" => json!({"workspace_id": "ws", "record": {
            "workspace_id": "ws", "session_id": "s1", "kind": "decision",
            "statement": "parity test", "confidence": "verified",
            "rationale": "parity rationale", "evidence": [{"kind": "source_span", "evidence_id": "e1"}],
        }}),
        "memory_review" => json!({"workspace_id": "ws"}),
        "multimodal_capture" => {
            json!({"workspace_id": "ws", "units": [{"view_id": "view-1", "workspace_id": "ws", "source_id": "source-1", "source_revision_id": "source-1@rev-1", "source_namespace": "ws", "modality": "text", "locator": {"start_char": 0, "end_char": 21}, "text": "a rabbit in a lecture"}]})
        }
        "multimodal_index" => json!({"workspace_id": "ws"}),
        "multimodal_search" => json!({"workspace_id": "ws", "query_text": "test"}),
        "multimodal_status" => json!({"workspace_id": "ws"}),
        "propose" => json!({"workspace_id": "ws", "request": {}, "proposal": {}}),
        "confirm" => json!({"workspace_id": "ws", "interaction_id": "i1", "confirmed": true}),
        "curation_guideline" => json!({"workspace_id": "ws"}),
        "node_history" => json!({"workspace_id": "ws", "node_id": "node-not-found"}),
        "knowledge_diff" => json!({"workspace_id": "ws"}),
        "document_edit" => json!({"workspace_id": "ws", "operation": "get"}),
        "personal_write" => json!({"workspace_id": "ws", "content": "Personal test note"}),
        _ => json!({}),
    }
}
