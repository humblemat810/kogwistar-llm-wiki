//! Frozen tests for cross-namespace document_edit (ADR D1/D2/D5).
//! Mirrors `tests/unit/test_cross_namespace_document_edit.py` and
//! `tests/unit/test_document_edit_hyperedge.py` at the pure-function level
//! (no Rust graph engine exists in the port).

use std::collections::BTreeMap;

use kogwistar_llm_wiki_port::document_edit::{
    compose_packages, DocumentEditRequest, DocumentEditResolver, OntologyEndpointResolution,
    OntologyPackage,
};
use serde_json::Value;

fn bundled() -> OntologyPackage {
    DocumentEditResolver::load_default()
        .expect("bundled digest verifies")
        .package()
        .clone()
}

fn request(operation: &str, page_node_ids: Vec<String>) -> DocumentEditRequest {
    DocumentEditRequest {
        workspace_id: "ws-cross-namespace".to_owned(),
        operation: operation.to_owned(),
        document_id: Some("doc-cross-namespace".to_owned()),
        page_node_ids,
        source_cluster_id: Some("cluster:cross-namespace".to_owned()),
        page_number_map: BTreeMap::new(),
        ..Default::default()
    }
}

#[test]
fn endpoint_resolution_unions_namespaces() {
    let resolver = DocumentEditResolver::load_default().expect("load");
    let package = resolver.package().clone();
    let resolution = package
        .endpoint_resolution
        .as_ref()
        .expect("bundled package declares endpoint_resolution");
    assert_eq!(
        resolution.namespaces,
        vec![
            "source".to_owned(),
            "base_kg".to_owned(),
            "curated_kg".to_owned()
        ]
    );
    assert_eq!(resolution.write_namespace, "curated_kg");
}

#[test]
fn endpoint_resolution_rbac_filter() {
    let resolution = OntologyEndpointResolution {
        namespaces: vec!["source".to_owned(), "base_kg".to_owned()],
        write_namespace: "curated_kg".to_owned(),
    };
    let authorized: Vec<&str> = vec!["source"];
    let allowed: Vec<&str> = resolution
        .namespaces
        .iter()
        .map(String::as_str)
        .filter(|name| authorized.contains(name))
        .collect();
    assert_eq!(allowed, vec!["source"]);
    assert!(!allowed.contains(&"base_kg"));
}

#[test]
fn group_pages_builds_multi_source_edge() {
    let resolver = DocumentEditResolver::load_default().expect("load");
    let mut page_map = BTreeMap::new();
    page_map.insert("page-a".to_owned(), 1i64);
    page_map.insert("page-b".to_owned(), 2i64);
    page_map.insert("page-c".to_owned(), 3i64);
    let mut req = request(
        "group_pages",
        vec![
            "page-a".to_owned(),
            "page-b".to_owned(),
            "page-c".to_owned(),
        ],
    );
    req.page_number_map = page_map;
    let result = resolver.validate_edit(&req);
    assert!(result.valid, "{:?}", result.errors);

    let group_nodes: Vec<&Value> = result
        .proposed_mutations
        .iter()
        .filter(|mutation| {
            mutation.get("operation").and_then(Value::as_str) == Some("add_node")
                && mutation.get("node_class").and_then(Value::as_str) == Some("document_group")
        })
        .collect();
    assert_eq!(group_nodes.len(), 1);
    let group_id = group_nodes[0]["node"]["node_id"]
        .as_str()
        .expect("group id");

    let membership: Vec<&Value> = result
        .proposed_mutations
        .iter()
        .filter(|mutation| {
            mutation.get("operation").and_then(Value::as_str) == Some("add_edge")
                && mutation.get("relation").and_then(Value::as_str) == Some("member_of_document")
        })
        .collect();
    assert_eq!(membership.len(), 1);
    let source_ids: Vec<&str> = membership[0]["source_ids"]
        .as_array()
        .expect("source_ids array")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(source_ids, vec!["page-a", "page-b", "page-c"]);
    assert_eq!(membership[0]["target_id"].as_str(), Some(group_id));
    assert_eq!(membership[0]["hyperedge"].as_bool(), Some(true));

    let next_page: Vec<(&str, &str)> = result
        .proposed_mutations
        .iter()
        .filter(|mutation| {
            mutation.get("operation").and_then(Value::as_str) == Some("add_edge")
                && mutation.get("relation").and_then(Value::as_str) == Some("next_page")
        })
        .map(|mutation| {
            (
                mutation["source_id"].as_str().unwrap_or_default(),
                mutation["target_id"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(next_page, vec![("page-a", "page-b"), ("page-b", "page-c")]);
}

#[test]
fn cardinality_violation_fails_closed() {
    let mut package = bundled();
    for shape in &mut package.edge_shapes {
        if shape.relation == "member_of_document" {
            shape.max_source_endpoints = 1;
            shape.max_target_endpoints = 1;
        }
    }
    package.endpoint_resolution = None;
    let resolver = DocumentEditResolver::from_package(package);
    let req = request(
        "group_pages",
        vec!["page-a".to_owned(), "page-b".to_owned()],
    );
    let result = resolver.validate_edit(&req);
    assert!(!result.valid);
    assert!(result
        .errors
        .contains(&"edge_cardinality_violation:member_of_document:source".to_owned()));
}

#[test]
fn ontology_json_parses_new_fields_with_defaults() {
    let package = bundled();
    let shape = package
        .edge_shapes
        .iter()
        .find(|shape| shape.relation == "member_of_document")
        .expect("member_of_document shape");
    assert_eq!(shape.max_source_endpoints, 0);
    assert_eq!(shape.max_target_endpoints, 1);
    assert!(package.endpoint_resolution.is_some());
}

#[test]
fn compose_conflict_codes_match_python() {
    let bundled = bundled();
    let mut conflicting = bundled.clone();
    conflicting.name = "other".to_owned();
    conflicting.endpoint_resolution = Some(OntologyEndpointResolution {
        namespaces: vec!["base_kg".to_owned()],
        write_namespace: "base_kg".to_owned(),
    });
    let error = compose_packages(&[bundled.clone(), conflicting])
        .expect_err("endpoint_resolution conflict");
    assert_eq!(
        error.to_string(),
        "ontology_composition_conflict:endpoint_resolution"
    );

    let mut cardinality = bundled.clone();
    cardinality.name = "cardinality".to_owned();
    for shape in &mut cardinality.edge_shapes {
        if shape.relation == "next_page" {
            shape.max_source_endpoints = 5;
        }
    }
    let error =
        compose_packages(&[bundled.clone(), cardinality]).expect_err("cardinality conflict");
    assert_eq!(error.to_string(), "edge_cardinality_conflict:next_page");

    let mut role = bundled.clone();
    role.name = "role".to_owned();
    for shape in &mut role.edge_shapes {
        if shape.relation == "next_page" {
            shape.allowed_source_roles = vec!["topic_node".to_owned()];
        }
    }
    let error = compose_packages(&[bundled, role]).expect_err("role conflict");
    assert_eq!(
        error.to_string(),
        "ontology_composition_conflict:edge_shape:next_page"
    );
}
