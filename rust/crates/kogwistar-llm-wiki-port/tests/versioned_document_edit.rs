//! Frozen Rust parity batch for versioned  and history reads.
//! Mirrors .

use kogwistar_llm_wiki_port::document_edit::{
    compacted_into_edge_id, compute_document_edit_digest, parse_document_edit_request,
    DocumentEditProposal, DocumentEditResolver,
};
use kogwistar_llm_wiki_port::maintenance_patch_validation::validate_maintenance_patch;
use kogwistar_llm_wiki_port::mcp_runtime::{tool_scope, InMemoryMcpGateway};
use kogwistar_llm_wiki_port::mcp_server::{dispatch, tool_specs};
use kogwistar_llm_wiki_port::node_history::{
    build_knowledge_diff_payload, build_node_history_payload,
};
use serde_json::json;

const LEGACY_DIGEST: &str =
    "sha256:c4f8bdcbf83c74173190e566da08d0e2ae4f737d56ae58aff0a4e799262ec36f";
const REDIRECT_DIGEST: &str =
    "sha256:fb260a156d30edea1ee0247963345f82c5949a0699863db2efada25d7053c63b";
const TOMBSTONE_DIGEST: &str =
    "sha256:57c71d80191cfdb924088da08246eb26f362b0ddd5ff5cae1241821d6e686bbd";

fn digest(operation: &str, target: Option<&str>, replacement: Option<&str>) -> String {
    compute_document_edit_digest(
        "ws-1",
        operation,
        Some("doc-a"),
        &["n1".to_owned()],
        Some("c-1"),
        1,
        None,
        None,
        target,
        replacement,
        None,
    )
}

#[test]
fn legacy_digest_is_stable() {
    assert_eq!(digest("mark_same_document", None, None), LEGACY_DIGEST);
}

#[test]
fn lifecycle_digests_match_python() {
    assert_eq!(
        digest("redirect_node", Some("page-old"), Some("node-new")),
        REDIRECT_DIGEST
    );
    assert_eq!(
        digest("tombstone_node", Some("page-old"), None),
        TOMBSTONE_DIGEST
    );
}

#[test]
fn redirect_emits_lineage_first() {
    let resolver = DocumentEditResolver::load_default().expect("ontology loads");
    let request = parse_document_edit_request(
        &json!({
            "operation": "redirect_node",
            "target_node_id": "page-old",
            "replacement_node_id": "node-new",
            "reason": "superseded_by_summary",
        }),
        "ws-ver-edit",
    );
    let result = resolver.validate_edit(&request);
    assert!(result.valid, "{:?}", result.errors);
    assert_eq!(result.proposed_mutations.len(), 2);
    assert_eq!(
        compacted_into_edge_id("ws-ver-edit", "page-old", "node-new"),
        "ws:ws-ver-edit:edge:compacted_into:bc55037e-ff2a-50e0-99d7-c18e9654a4ce"
    );
    assert_eq!(
        result.proposed_mutations[0]["relation"],
        json!("compacted_into")
    );
    assert_eq!(
        result.proposed_mutations[1]["operation"],
        json!("redirect_node")
    );
}

#[test]
fn tombstone_and_validation_errors_match_python() {
    let resolver = DocumentEditResolver::load_default().expect("ontology loads");
    let mut request = parse_document_edit_request(
        &json!({
            "operation": "tombstone_node",
            "target_node_id": "page-old",
            "reason": "duplicate_without_replacement",
        }),
        "ws-ver-edit",
    );
    let valid = resolver.validate_edit(&request);
    assert!(valid.valid, "{:?}", valid.errors);
    assert_eq!(
        valid.proposed_mutations[0]["operation"],
        json!("tombstone_node")
    );

    request.operation = "redirect_node".to_owned();
    request.target_node_id = Some("page-old".to_owned());
    request.replacement_node_id = None;
    let invalid = resolver.validate_edit(&request);
    assert!(!invalid.valid);
    assert!(invalid
        .errors
        .contains(&"replacement_node_id_required_for_redirect".to_owned()));
}

#[test]
fn proposal_payload_round_trips_lifecycle_fields() {
    let proposal = DocumentEditProposal {
        workspace_id: "ws-ver-edit".to_owned(),
        operation: "redirect_node".to_owned(),
        document_id: Some("doc-versioned".to_owned()),
        page_node_ids: Vec::new(),
        source_cluster_id: None,
        valid: true,
        errors: Vec::new(),
        proposed_mutations: vec![json!({"operation": "redirect_node"})],
        digest: REDIRECT_DIGEST.to_owned(),
        updated_at_ms: 123,
        target_node_id: Some("page-old".to_owned()),
        replacement_node_id: Some("node-new".to_owned()),
        reason: Some("manual versioned edit".to_owned()),
    };
    let payload = proposal.to_payload();
    assert_eq!(payload["target_node_id"], json!("page-old"));
    assert_eq!(payload["replacement_node_id"], json!("node-new"));
    assert_eq!(payload["reason"], json!("manual versioned edit"));
}

#[test]
fn redirect_validation_rejects_missing_active_target() {
    let patch = json!({
        "intent": "correction",
        "operations": [{
            "operation_id": "op-1",
            "kind": "REDIRECT_NODE",
            "target_id": "ghost",
            "node_id": "node-new",
            "reason": "superseded_by_summary",
            "provenance": {
                "source_document_id": "doc-1",
                "source_span_ids": [],
                "source_pointers": [],
                "maintenance_run_id": "run-1",
                "confidence": 1.0
            }
        }]
    });
    let report = validate_maintenance_patch(&patch, &["node-new".to_owned()], &[], None);
    assert!(!report.valid);
    assert!(report
        .issues
        .iter()
        .any(|issue| issue.code == "missing_redirect_target"));
}

#[test]
fn node_history_payload_matches_python() {
    let events = vec![
        json!({
            "namespace": "ws:ws-ver-edit:source", "seq": 1, "entity_kind": "node",
            "entity_id": "page-old", "op": "ADD", "created_at_ms": 100, "payload": {}
        }),
        json!({
            "namespace": "ws:ws-ver-edit:source", "seq": 2, "entity_kind": "node",
            "entity_id": "page-old", "op": "REPLACE", "created_at_ms": 200,
            "payload": {
                "reason": "superseded_by_summary", "deleted_by": "tester",
                "lifecycle_patch": {"redirect_to_id": "node-new"}
            }
        }),
    ];
    let payload = build_node_history_payload(
        "page-old",
        &events,
        Some(150),
        Some(&json!({"id": "page-old"})),
    );
    assert_eq!(payload["versions"].as_array().map(Vec::len), Some(1));
    assert_eq!(payload["redirect_chain"].as_array().map(Vec::len), Some(0));
    assert_eq!(payload["tombstoned"], json!(false));
    assert_eq!(payload["as_of_ms"], json!(150));
}

#[test]
fn knowledge_diff_payload_matches_python() {
    let events = vec![
        json!({"entity_id": "n-add", "namespace": "source", "op": "ADD", "created_at_ms": 100}),
        json!({"entity_id": "n-super", "namespace": "source", "op": "REPLACE", "created_at_ms": 150}),
        json!({"entity_id": "n-dead", "namespace": "source", "op": "TOMBSTONE", "created_at_ms": 200}),
        json!({"entity_id": "n-boundary", "namespace": "source", "op": "ADD", "created_at_ms": 250}),
        json!({"entity_id": "n-after", "namespace": "source", "op": "ADD", "created_at_ms": 300}),
    ];
    let payload = build_knowledge_diff_payload(&events, Some(100), Some(250));
    assert_eq!(
        payload["counts"],
        json!({"added": 2, "superseded": 1, "tombstoned": 1})
    );
    assert_eq!(payload["since_ms"], json!(100));
    assert_eq!(payload["until_ms"], json!(250));
}

#[test]
fn tool_surface_and_new_read_tools_are_gated() {
    let specs = tool_specs().expect("specs parse");
    assert_eq!(specs.len(), 23, "must match Python 23-tool surface");
    assert_eq!(tool_scope("node_history"), "read");
    assert_eq!(tool_scope("knowledge_diff"), "read");

    let spec = specs
        .iter()
        .find(|spec| spec.name == "document_edit")
        .expect("document_edit spec");
    for field in ["target_node_id", "replacement_node_id", "reason"] {
        assert!(spec.input_schema["properties"].get(field).is_some());
    }
}

#[test]
fn lifecycle_document_edit_dispatches_without_python() {
    let gateway = InMemoryMcpGateway::default()
        .with_document_edit_store(
            kogwistar_llm_wiki_port::document_edit::DocumentEditStore::new(std::env::temp_dir()),
        )
        .with_document_edit_resolver(DocumentEditResolver::load_default().expect("ontology"));
    let result = dispatch(
        "document_edit",
        &json!({
            "workspace_id": "ws-ver-edit",
            "operation": "redirect_node",
            "target_node_id": "page-old",
            "replacement_node_id": "node-new",
            "reason": "superseded_by_summary",
            "apply": false
        }),
        &gateway,
    )
    .expect("dispatch");
    assert_eq!(result["valid"], json!(true));
    assert_eq!(
        result["proposed_mutations"].as_array().map(Vec::len),
        Some(2)
    );
}
