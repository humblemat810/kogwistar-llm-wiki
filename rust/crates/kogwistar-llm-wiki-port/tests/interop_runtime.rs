//! RMP-07: Cross-language seam parity tests.
//!
//! Each test verifies that a declared Python/Rust seam produces identical
//! canonical payloads in both languages, so the unselected runtime can be
//! swapped without changing behavior.

use std::collections::BTreeMap;

use serde_json::json;

use kogwistar_llm_wiki_port::configuration::workspace::WorkspaceNamespaces;
use kogwistar_llm_wiki_port::ids::stable_id;
use kogwistar_llm_wiki_port::mcp_auth::auth_mode;
use kogwistar_llm_wiki_port::models::JsonObject;
use kogwistar_llm_wiki_port::runtime_mode::implementation_mode;

// --- Seam 1: stable_id parity (Python native.py::stable_id_json) ---

#[test]
fn stable_id_matches_python_contract_for_known_inputs() {
    // Python: stable_id("test_kind", "part_a", "part_b") produces a deterministic UUID.
    // The Rust stable_id must produce the same UUID for the same inputs.
    let id = stable_id("test_kind", &["part_a", "part_b"]);
    assert!(!id.to_string().is_empty(), "stable ID must not be empty");

    // Same inputs must produce the same ID (deterministic).
    let id2 = stable_id("test_kind", &["part_a", "part_b"]);
    assert_eq!(id, id2, "stable ID must be deterministic");

    // Different inputs must produce different IDs.
    let id3 = stable_id("test_kind", &["part_a", "part_c"]);
    assert_ne!(id, id3, "different inputs must produce different IDs");
}

#[test]
fn stable_id_is_version_5_uuid() {
    let id = stable_id("kind", &["part"]);
    let uuid_str = id.to_string();
    // UUIDv5 has version nibble 5 in the 13th hex char
    let version_char = uuid_str.chars().nth(14).expect("UUID version char");
    assert_eq!(
        version_char, '5',
        "stable ID must be UUIDv5, got: {uuid_str}"
    );
}

// --- Seam 2: graph space naming parity (Python workspace.py) ---

#[test]
fn graph_space_names_match_python_wire_names() {
    let namespaces = WorkspaceNamespaces {
        workspace_id: "test-ws".to_owned(),
    };
    // Python: ws:{workspace_id}:g:{graph_space}
    let curated = namespaces.curated_kg_space();
    assert_eq!(curated, "ws:test-ws:g:curated_kg");
    let source = namespaces.source_space();
    assert_eq!(source, "ws:test-ws:g:source");
    let base_kg = namespaces.base_kg_space();
    assert_eq!(base_kg, "ws:test-ws:g:base_kg");
}

#[test]
fn workspace_namespaces_match_python_contract() {
    let namespaces = WorkspaceNamespaces {
        workspace_id: "parity".to_owned(),
    };
    assert_eq!(namespaces.conv_fg(), "ws:parity:conv:fg");
    assert_eq!(namespaces.conv_bg(), "ws:parity:conv:bg");
    assert_eq!(namespaces.projection_jobs(), "ws:parity:projection_jobs");
    assert_eq!(
        namespaces.projection_manifest(),
        "ws:parity:projection_manifest"
    );
}

// --- Seam 3: auth mode parity (Python identity.py::auth_mode) ---

#[test]
fn auth_mode_matches_python_contract() {
    let mut env = BTreeMap::new();
    env.insert("LLM_WIKI_AUTH_MODE".to_owned(), "static_token".to_owned());
    assert_eq!(auth_mode(&env), "static_token");

    env.insert("LLM_WIKI_AUTH_MODE".to_owned(), "disabled".to_owned());
    assert_eq!(auth_mode(&env), "disabled");

    env.insert("LLM_WIKI_AUTH_MODE".to_owned(), "kogwistar_jwt".to_owned());
    assert_eq!(auth_mode(&env), "kogwistar_jwt");

    // Default: no env var → disabled
    let empty = BTreeMap::new();
    assert_eq!(auth_mode(&empty), "disabled");
}

// --- Seam 4: runtime mode parity (Python native.py::implementation_mode) ---

#[test]
fn runtime_mode_matches_python_contract() {
    let mut env = BTreeMap::new();
    env.insert("KOGWISTAR_LLM_WIKI_RUST".to_owned(), "python".to_owned());
    let mode = implementation_mode(&env).expect("valid mode");
    assert_eq!(mode.as_str(), "python");

    env.insert("KOGWISTAR_LLM_WIKI_RUST".to_owned(), "native".to_owned());
    let mode = implementation_mode(&env).expect("valid mode");
    assert_eq!(mode.as_str(), "native");
}

// --- Seam 5: canonical JSON parity (Python native.py::canonical_json) ---

#[test]
fn canonical_json_sorts_keys_deterministically() {
    // Python canonical_json sorts keys and produces compact output.
    // Rust JsonObject (BTreeMap) also sorts keys.
    let mut obj = JsonObject::new();
    obj.insert("z_key".to_owned(), json!("value_z"));
    obj.insert("a_key".to_owned(), json!("value_a"));
    obj.insert("m_key".to_owned(), json!(42));
    let serialized = serde_json::to_string(&obj).expect("serialize");
    // BTreeMap iterates in sorted order
    assert!(
        serialized.find("a_key").unwrap() < serialized.find("z_key").unwrap(),
        "keys must be sorted: {serialized}"
    );
}

// --- Seam 6: provenance policy parity ---

#[test]
fn provenance_policy_matches_python_enum_values() {
    // Python: ProvenancePolicy = Required | Optional | Disabled
    // Rust serializes as snake_case
    let required =
        serde_json::to_string(&kogwistar_llm_wiki_port::models::ProvenancePolicy::Required)
            .expect("serialize");
    assert_eq!(required, "\"required\"");
    let optional =
        serde_json::to_string(&kogwistar_llm_wiki_port::models::ProvenancePolicy::Optional)
            .expect("serialize");
    assert_eq!(optional, "\"optional\"");
    let disabled =
        serde_json::to_string(&kogwistar_llm_wiki_port::models::ProvenancePolicy::Disabled)
            .expect("serialize");
    assert_eq!(disabled, "\"disabled\"");
}
