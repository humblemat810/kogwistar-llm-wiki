//! Rust port of the workspace-scoped ontology-driven document_edit contract.
//! Mirrors Python `src/kogwistar_llm_wiki/ontology/resolver.py` and
//! `src/kogwistar_llm_wiki/agent/document_edit_tools.py`.
//!
//! Curated topology edits (`assert_topic_link`, `assert_contradiction`,
//! `assert_supports`) resolve cited spans through the borrowed kg-doc-parser
//! pipeline: caller-supplied offsets are authoritative when the source slice
//! agrees, otherwise an exact-then-fuzzy search relocates the span and the
//! excerpt is rehydrated from the authoritative slice. Offsets follow core
//! `kogwistar.engine_core.span_models.Span` semantics (exclusive `end_char`,
//! `-1` marks end-of-source, offsets are code-point indexes); fuzzy search
//! mirrors the core `kogwistar.fuzzy_offsets` scan (scan band, width deltas,
//! step, threshold ladder, sort/dedupe).
//!
//! Documented divergence: the Python side scores fuzzy candidates with
//! rapidfuzz `partial_ratio` (`default_offset_repair_scorer`); this port uses
//! normalized Levenshtein similarity on the same 0-100 scale and the same
//! `offset_repair_threshold` ladder, so repair gating and fail-closed
//! behaviour match while exact scores may differ near the threshold.
//!
//! The ontology package is embedded at compile time from the Python-owned
//! JSON (mirroring Python `_ONTOLOGY_PATH`), the content digest is
//! byte-identical to Python `OntologyPackage.verify_digest` (which hashes
//! `json.dumps(payload, sort_keys=True)` with default separators), and the
//! proposal digest is byte-identical to Python `compute_document_edit_digest`
//! (compact separators, sorted keys, no ASCII escaping).

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::ids::stable_id;

/// Embedded copy of the Python-owned ontology package (mirrors Python
/// `_ONTOLOGY_PATH = Path(__file__).with_name("page_document_assembler.json")`).
pub const ONTOLOGY_PACKAGE_JSON: &str =
    include_str!("../../../../src/kogwistar_llm_wiki/ontology/page_document_assembler.json");

/// End-of-source sentinel for `end_char` (mirrors Python
/// `END_OF_SOURCE_SENTINEL`; core `Span` validators convert `-1` against the
/// excerpt length).
pub const END_OF_SOURCE_SENTINEL: i64 = -1;

/// Declares an allowed node class shape in the assembler ontology (mirrors
/// Python `OntologyClassDescriptor`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OntologyClassDescriptor {
    pub name: String,
    pub description: String,
    pub required_fields: Vec<String>,
    pub optional_fields: Vec<String>,
}

impl OntologyClassDescriptor {
    /// Mirror Python `OntologyClassDescriptor.validate_node`.
    pub fn validate_node(&self, node: &Map<String, Value>) -> Vec<String> {
        let mut errors = Vec::new();
        for field_name in &self.required_fields {
            if !node.contains_key(field_name) {
                errors.push(format!("missing required field: {field_name}"));
            }
        }
        errors
    }
}

/// Declares an allowed edge relation shape (mirrors Python
/// `OntologyRelationDescriptor`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OntologyRelationDescriptor {
    pub name: String,
    pub description: String,
    pub source_role: String,
    pub target_role: String,
}

/// Declares valid endpoint role combinations for an edge type (mirrors Python
/// `OntologyEdgeShapeDescriptor`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OntologyEdgeShapeDescriptor {
    pub relation: String,
    pub allowed_source_roles: Vec<String>,
    pub allowed_target_roles: Vec<String>,
    /// Cardinality bounds per side; 1 (default when absent from JSON) means
    /// binary-only, 0 means unbounded, N means at most N endpoints (ADR D5).
    pub max_source_endpoints: u32,
    pub max_target_endpoints: u32,
}

/// Declares which graph spaces document_edit endpoints resolve in (mirrors
/// Python `OntologyEndpointResolution`; ADR D5).
///
/// PYTHON_PARITY_NOTE_V1: the namespace contract mirrors Python
/// `agent.document_edit_apply.apply_document_edit`, which forwards the
/// resolved `endpoint_namespaces` to `maintenance.maintenance_patch_apply.
/// apply_maintenance_patch_for_scope` for read-only endpoint visibility
/// proof (the write namespace stays `curated_kg`). Graph application itself
/// is Python-side only: the Rust `document_edit` MCP tool validates and
/// persists the proposal (`store.write`), while the applier port does not
/// exist in Rust yet. This struct therefore pins the validation/proposal
/// half of the contract; keep both halves digest-compatible.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OntologyEndpointResolution {
    pub namespaces: Vec<String>,
    pub write_namespace: String,
}

impl Default for OntologyEndpointResolution {
    fn default() -> Self {
        Self {
            namespaces: vec![
                "source".to_owned(),
                "base_kg".to_owned(),
                "curated_kg".to_owned(),
            ],
            write_namespace: "curated_kg".to_owned(),
        }
    }
}

/// Self-verifying ontology package mirroring Python `OntologyPackage`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OntologyPackage {
    pub version: i64,
    pub name: String,
    pub description: String,
    pub classes: Vec<OntologyClassDescriptor>,
    pub relations: Vec<OntologyRelationDescriptor>,
    pub edge_shapes: Vec<OntologyEdgeShapeDescriptor>,
    pub content_digest: String,
    pub endpoint_resolution: Option<OntologyEndpointResolution>,
}

impl OntologyPackage {
    /// Mirror Python `OntologyPackage.verify_digest`: hash the normalized
    /// payload rendered with Python `json.dumps(payload, sort_keys=True)`
    /// default separators (`", "` / `": "`) and ASCII escaping, then compare
    /// against ``content_digest``.
    pub fn verify_digest(&self) -> bool {
        let expected = hex::encode(Sha256::digest(self.python_digest_payload().as_bytes()));
        expected == self.content_digest
    }

    fn python_digest_payload(&self) -> String {
        let classes: Vec<String> = self
            .classes
            .iter()
            .map(|c| {
                format!(
                    "{{\"name\": {}, \"required_fields\": {}}}",
                    python_json_string(&c.name),
                    python_json_string_list(&c.required_fields)
                )
            })
            .collect();
        let relations: Vec<String> = self
            .relations
            .iter()
            .map(|r| {
                format!(
                    "{{\"name\": {}, \"source_role\": {}, \"target_role\": {}}}",
                    python_json_string(&r.name),
                    python_json_string(&r.source_role),
                    python_json_string(&r.target_role)
                )
            })
            .collect();
        let edge_shapes: Vec<String> = self
            .edge_shapes
            .iter()
            .map(|e| {
                // Sorted-key conditional fields: max_source_endpoints enters
                // the payload only when != 1 (mirrors Python
                // `_normalized_package_payload` ADR D5).
                let mut parts = vec![
                    format!(
                        "\"allowed_source_roles\": {}",
                        python_json_string_list(&e.allowed_source_roles)
                    ),
                    format!(
                        "\"allowed_target_roles\": {}",
                        python_json_string_list(&e.allowed_target_roles)
                    ),
                ];
                if e.max_source_endpoints != 1 {
                    parts.push(format!(
                        "\"max_source_endpoints\": {}",
                        e.max_source_endpoints
                    ));
                }
                if e.max_target_endpoints != 1 {
                    parts.push(format!(
                        "\"max_target_endpoints\": {}",
                        e.max_target_endpoints
                    ));
                }
                parts.push(format!("\"relation\": {}", python_json_string(&e.relation)));
                format!("{{{}}}", parts.join(", "))
            })
            .collect();
        // Sorted-key rendering: endpoint_resolution sorts between
        // edge_shapes and name (mirrors Python json.dumps(sort_keys=True)).
        let endpoint_resolution = match &self.endpoint_resolution {
            None => String::new(),
            Some(resolution) => format!(
                ", \"endpoint_resolution\": {{\"namespaces\": {}, \"write_namespace\": {}}}",
                python_json_string_list(&resolution.namespaces),
                python_json_string(&resolution.write_namespace)
            ),
        };
        format!(
            "{{\"classes\": [{}], \"edge_shapes\": [{}]{}, \"name\": {}, \"relations\": [{}], \"version\": {}}}",
            classes.join(", "),
            edge_shapes.join(", "),
            endpoint_resolution,
            python_json_string(&self.name),
            relations.join(", "),
            self.version,
        )
    }
}

/// Render a Rust string the way Python ``json.dumps(..., ensure_ascii=True)``
/// renders it: mandatory escapes plus ``\uXXXX`` (or surrogate pairs above
/// the BMP) for every non-ASCII code point.
fn python_json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        let code = ch as u32;
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            _c if !(0x20..0x7F).contains(&code) => {
                if code > 0xFFFF {
                    let plane = code - 0x10000;
                    out.push_str(&format!(
                        "\\u{:04x}\\u{:04x}",
                        0xD800 + (plane >> 10),
                        0xDC00 + (plane & 0x3FF)
                    ));
                } else {
                    out.push_str(&format!("\\u{:04x}", code));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Render a list of strings the way Python ``json.dumps`` renders a list with
/// default separators (``", "`` between items).
fn python_json_string_list(values: &[String]) -> String {
    let items: Vec<String> = values.iter().map(|v| python_json_string(v)).collect();
    format!("[{}]", items.join(", "))
}

#[derive(Deserialize)]
struct RawOntologyPackage {
    #[serde(default = "default_version")]
    version: i64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    classes: Vec<RawClass>,
    #[serde(default)]
    relations: Vec<RawRelation>,
    #[serde(default)]
    edge_shapes: Vec<RawEdgeShape>,
    #[serde(default)]
    content_digest: String,
    #[serde(default)]
    endpoint_resolution: Option<RawEndpointResolution>,
}

#[derive(Deserialize)]
struct RawEndpointResolution {
    #[serde(default = "default_endpoint_namespaces")]
    namespaces: Vec<String>,
    #[serde(default = "default_write_namespace")]
    write_namespace: String,
}

fn default_endpoint_namespaces() -> Vec<String> {
    vec![
        "source".to_owned(),
        "base_kg".to_owned(),
        "curated_kg".to_owned(),
    ]
}

fn default_write_namespace() -> String {
    "curated_kg".to_owned()
}

fn default_version() -> i64 {
    1
}

#[derive(Deserialize)]
struct RawClass {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    required_fields: Vec<String>,
    #[serde(default)]
    optional_fields: Vec<String>,
}

#[derive(Deserialize)]
struct RawRelation {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    source_role: String,
    #[serde(default)]
    target_role: String,
}

#[derive(Deserialize)]
struct RawEdgeShape {
    relation: String,
    #[serde(default)]
    allowed_source_roles: Vec<String>,
    #[serde(default)]
    allowed_target_roles: Vec<String>,
    #[serde(default = "default_max_endpoints")]
    max_source_endpoints: u32,
    #[serde(default = "default_max_endpoints")]
    max_target_endpoints: u32,
}

fn default_max_endpoints() -> u32 {
    1
}

/// A caller-supplied span citation for curated topology edits (mirrors Python
/// `CitedSpan`). Offsets are code-point indexes with exclusive `end_char`,
/// following core `Span`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CitedSpan {
    pub doc_id: Option<String>,
    pub excerpt: String,
    pub start_char: Option<i64>,
    pub end_char: Option<i64>,
    pub source_cluster_id: Option<String>,
}

/// A span resolved against the authoritative source text (mirrors Python
/// `ResolvedSpan`). ``pointer_scope`` follows the kg-doc-parser ``SemanticNode``
/// split: curated citations are always ``aggregate`` (structural evidence the
/// node cites, never content it owns).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedSpan {
    pub node_id: String,
    pub doc_id: String,
    pub start_char: i64,
    pub end_char: i64,
    pub excerpt: String,
    pub source_cluster_id: Option<String>,
    pub pointer_scope: String,
    pub repair_method: String,
}

impl ResolvedSpan {
    /// Mirror Python `ResolvedSpan.to_payload`: the span payload carried by an
    /// add_edge mutation.
    pub fn to_payload(&self) -> Value {
        json!({
            "doc_id": self.doc_id,
            "start_char": self.start_char,
            "end_char": self.end_char,
            "excerpt": self.excerpt,
            "source_cluster_id": self.source_cluster_id,
            "pointer_scope": self.pointer_scope,
            "repair_method": self.repair_method,
        })
    }
}

/// Outcome of validating a document_edit proposal (mirrors Python
/// `EditValidationResult`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EditValidationResult {
    pub valid: bool,
    pub errors: Vec<String>,
    pub proposed_mutations: Vec<Value>,
    pub source_cluster_id: Option<String>,
}

/// The validated arguments of one ``document_edit`` call (mirrors the Python
/// ``OntologyResolver.validate_edit`` keyword contract).
#[derive(Clone, Debug, Default)]
pub struct DocumentEditRequest {
    pub workspace_id: String,
    pub operation: String,
    pub document_id: Option<String>,
    pub page_node_ids: Vec<String>,
    pub source_cluster_id: Option<String>,
    pub page_number_map: BTreeMap<String, i64>,
    pub cited_spans: BTreeMap<String, CitedSpan>,
    pub source_texts: BTreeMap<String, String>,
    pub origin_starts: BTreeMap<String, i64>,
    pub topic_node_id: Option<String>,
    pub topic: Option<String>,
    pub claim_node_id: Option<String>,
    pub claim_type: Option<String>,
    pub description: Option<String>,
    pub confidence: Option<f64>,
    pub evidence_node_ids: Vec<String>,
    pub target_node_id: Option<String>,
    pub replacement_node_id: Option<String>,
    pub reason: Option<String>,
}

/// Mirror Python `_document_group_id`: derive an append-only logical group ID.
fn document_group_id(
    workspace_id: &str,
    source_cluster_id: Option<&str>,
    document_id: &str,
    page_node_ids: &[String],
) -> String {
    let key = match source_cluster_id {
        Some(cluster) => stable_id("document_group", &[workspace_id, cluster]),
        None => {
            let mut parts = vec![workspace_id, document_id];
            parts.extend(page_node_ids.iter().map(String::as_str));
            stable_id("document_group", &parts)
        }
    };
    format!("ws:{workspace_id}:node:document_group:{key}")
}

/// Mirror Python `_document_group_edge_id` for stable membership edges.
fn document_group_edge_id(workspace_id: &str, group_id: &str, page_node_id: &str) -> String {
    let key = stable_id(
        "document_group_member",
        &[workspace_id, group_id, page_node_id],
    );
    format!("ws:{workspace_id}:edge:member_of_document:{key}")
}

/// Mirror Python `_next_page_edge_id` for stable ordered-page edges.
fn next_page_edge_id(workspace_id: &str, source_node_id: &str, target_node_id: &str) -> String {
    let key = stable_id(
        "next_page_edge",
        &[workspace_id, source_node_id, target_node_id],
    );
    format!("ws:{workspace_id}:edge:next_page:{key}")
}

/// Mirror Python compacted-into edge ID helper for redirect lineage.
pub fn compacted_into_edge_id(
    workspace_id: &str,
    source_node_id: &str,
    target_node_id: &str,
) -> String {
    let key = stable_id(
        "compaction_lineage",
        &[workspace_id, source_node_id, target_node_id],
    );
    format!("ws:{workspace_id}:edge:compacted_into:{key}")
}

/// Resolves and validates workspace ontology for document edits (mirrors
/// Python `OntologyResolver`).
#[derive(Clone, Debug)]
pub struct DocumentEditResolver {
    package: OntologyPackage,
}

impl DocumentEditResolver {
    /// Read-only access to the loaded package (mirrors Python
    /// `OntologyResolver.package`).
    #[must_use]
    pub fn package(&self) -> &OntologyPackage {
        &self.package
    }

    /// Construct a resolver from an already-validated package (test seam).
    #[must_use]
    pub fn from_package(package: OntologyPackage) -> Self {
        Self { package }
    }

    /// Load the embedded page-document-assembler ontology (mirrors Python
    /// `OntologyResolver.load_from_file` with its default path). Returns
    /// ``None`` when the package digest does not verify (Python raises
    /// ``ValueError("ontology package digest mismatch")``).
    pub fn load_default() -> Option<Self> {
        Self::from_json_str(ONTOLOGY_PACKAGE_JSON)
    }

    /// Parse and digest-verify an ontology package document (mirrors Python
    /// `_parse_ontology_package` plus the ``load_from_file`` digest gate).
    pub fn from_json_str(raw: &str) -> Option<Self> {
        let package = package_from_json_str(raw, "<inline>").ok()?;
        Some(Self { package })
    }

    /// Build a resolver from the selection priority chain (mirrors Python
    /// `config.load_ontology_resolver`): explicit path > per-workspace
    /// config `<data_dir>/ontology/<workspace_id>.json` >
    /// `LLM_WIKI_ONTOLOGY_PATHS` env var (path separator separated; multiple
    /// entries compose) > embedded bundled default.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load_with_selection(
        workspace_id: Option<&str>,
        data_dir: Option<&Path>,
        explicit_path: Option<&Path>,
    ) -> Result<Self, OntologyLoadError> {
        match resolve_selection_paths(workspace_id, data_dir, explicit_path)? {
            None => Self::load_default().ok_or(OntologyLoadError::EmbeddedUnavailable),
            Some(paths) => {
                let mut packages = Vec::with_capacity(paths.len());
                for path in &paths {
                    packages.push(load_package_file(path)?);
                }
                Ok(Self {
                    package: compose_packages(&packages)?,
                })
            }
        }
    }

    /// wasm32 has no filesystem or environment, so selection inputs are
    /// ignored and the embedded bundled default is used (mirrors the Python
    /// bundled-default fallback branch of `config.load_ontology_resolver`).
    #[cfg(target_arch = "wasm32")]
    pub fn load_with_selection(
        workspace_id: Option<&str>,
        data_dir: Option<&Path>,
        explicit_path: Option<&Path>,
    ) -> Result<Self, OntologyLoadError> {
        let _ = (workspace_id, data_dir, explicit_path);
        Self::load_default().ok_or(OntologyLoadError::EmbeddedUnavailable)
    }

    /// Mirror Python `OntologyResolver.validate_edit`.
    pub fn validate_edit(&self, request: &DocumentEditRequest) -> EditValidationResult {
        let mut errors: Vec<String> = Vec::new();
        let mut mutations: Vec<Value> = Vec::new();

        let topology_operations = [
            "assert_topic_link",
            "assert_contradiction",
            "assert_supports",
        ];
        let lifecycle_operations = ["redirect_node", "tombstone_node"];
        let known_operations = [
            "mark_same_document",
            "link_next_page",
            "group_pages",
            "split_document",
            "recluster",
            "redirect_node",
            "tombstone_node",
        ];
        if !known_operations.contains(&request.operation.as_str())
            && !topology_operations.contains(&request.operation.as_str())
        {
            errors.push(format!("unknown_operation:{}", request.operation));
            return EditValidationResult {
                valid: false,
                errors,
                proposed_mutations: mutations,
                source_cluster_id: None,
            };
        }

        let is_topology = topology_operations.contains(&request.operation.as_str());
        if !is_topology
            && !lifecycle_operations.contains(&request.operation.as_str())
            && request.page_node_ids.is_empty()
        {
            errors.push("empty_page_node_ids".to_owned());
            return EditValidationResult {
                valid: false,
                errors,
                proposed_mutations: mutations,
                source_cluster_id: None,
            };
        }

        match request.operation.as_str() {
            "mark_same_document" | "recluster" => {
                let required_code = if request.operation == "mark_same_document" {
                    "source_cluster_id_required_for_same_document"
                } else {
                    "source_cluster_id_required_for_recluster"
                };
                if request.source_cluster_id.is_none() {
                    errors.push(required_code.to_owned());
                }
                if request.document_id.is_none() {
                    errors.push("document_id_required_for_apply".to_owned());
                }
                if errors.is_empty() {
                    mutations.extend(Self::document_group_mutations(
                        &request.workspace_id,
                        request.document_id.as_deref().unwrap_or_default(),
                        &request.page_node_ids,
                        request.source_cluster_id.as_deref(),
                    ));
                }
            }
            "link_next_page" => {
                if request.page_node_ids.len() < 2 {
                    errors.push("next_page_requires_at_least_two_nodes".to_owned());
                } else {
                    // Mirror Python: stable sort by page number (missing keys
                    // default to 0), then chain adjacent pages.
                    let mut ordered = request.page_node_ids.clone();
                    ordered.sort_by_key(|node_id| {
                        request.page_number_map.get(node_id).copied().unwrap_or(0)
                    });
                    for pair in ordered.windows(2) {
                        mutations.push(json!({
                            "operation": "add_edge",
                            "relation": "next_page",
                            "source_id": pair[0],
                            "target_id": pair[1],
                            "source_role": "src",
                            "target_role": "tgt",
                            "edge_id": next_page_edge_id(&request.workspace_id, &pair[0], &pair[1]),
                        }));
                    }
                }
            }
            "group_pages" => match &request.document_id {
                None => errors.push("document_id_required_for_group_pages".to_owned()),
                Some(document) => {
                    if let Some(cardinality_error) = self.edge_cardinality_error(
                        "member_of_document",
                        request.page_node_ids.len(),
                        1,
                    ) {
                        errors.push(cardinality_error);
                    } else {
                        let cluster = request
                            .source_cluster_id
                            .as_deref()
                            .filter(|value| !value.is_empty())
                            .or(request.document_id.as_deref());
                        mutations.extend(Self::document_group_hyperedge_mutations(
                            &request.workspace_id,
                            document,
                            &request.page_node_ids,
                            cluster,
                            &request.page_number_map,
                        ));
                    }
                }
            },
            "split_document" => match &request.document_id {
                None => errors.push("document_id_required_for_split".to_owned()),
                Some(document) => mutations.extend(Self::document_group_mutations(
                    &request.workspace_id,
                    document,
                    &request.page_node_ids,
                    request.source_cluster_id.as_deref(),
                )),
            },
            "redirect_node" => {
                let target = request.target_node_id.as_deref().unwrap_or_default();
                let replacement = request.replacement_node_id.as_deref().unwrap_or_default();
                if target.is_empty() {
                    errors.push("target_node_id_required_for_redirect".to_owned());
                }
                if replacement.is_empty() {
                    errors.push("replacement_node_id_required_for_redirect".to_owned());
                }
                if !target.is_empty() && target == replacement {
                    errors.push("replacement_node_id_must_differ".to_owned());
                }
                if errors.is_empty() {
                    mutations.push(json!({
                        "operation": "add_edge",
                        "relation": "compacted_into",
                        "source_id": target,
                        "target_id": replacement,
                        "source_role": "src",
                        "target_role": "tgt",
                        "edge_id": compacted_into_edge_id(&request.workspace_id, target, replacement),
                    }));
                    mutations.push(json!({
                        "operation": "redirect_node",
                        "target_node_id": target,
                        "replacement_node_id": replacement,
                        "reason": request.reason,
                    }));
                }
            }
            "tombstone_node" => {
                let target = request.target_node_id.as_deref().unwrap_or_default();
                if target.is_empty() {
                    errors.push("target_node_id_required_for_tombstone".to_owned());
                } else {
                    mutations.push(json!({
                        "operation": "tombstone_node",
                        "target_node_id": target,
                        "reason": request.reason,
                    }));
                }
            }
            _ => {
                let (topology_errors, topology_mutations) = self.validate_topology_edit(request);
                errors.extend(topology_errors);
                mutations.extend(topology_mutations);
            }
        }

        if !errors.is_empty() {
            return EditValidationResult {
                valid: false,
                errors,
                proposed_mutations: mutations,
                source_cluster_id: None,
            };
        }
        EditValidationResult {
            valid: true,
            errors,
            proposed_mutations: mutations,
            source_cluster_id: request.source_cluster_id.clone(),
        }
    }

    fn document_group_mutations(
        workspace_id: &str,
        document_id: &str,
        page_node_ids: &[String],
        source_cluster_id: Option<&str>,
    ) -> Vec<Value> {
        let group_id =
            document_group_id(workspace_id, source_cluster_id, document_id, page_node_ids);
        let mut mutations = vec![json!({
            "operation": "add_node",
            "node_class": "document_group",
            "node": {
                "node_id": group_id,
                "document_id": document_id,
                "source_cluster_id": source_cluster_id,
                "page_count": page_node_ids.len(),
                "workspace_id": workspace_id,
            },
        })];
        for page_node_id in page_node_ids {
            mutations.push(json!({
                "operation": "add_edge",
                "relation": "member_of_document",
                "source_id": page_node_id,
                "target_id": group_id,
                "source_role": "src",
                "target_role": "tgt",
                "edge_id": document_group_edge_id(workspace_id, &group_id, page_node_id),
            }));
        }
        mutations.push(json!({
            "operation": "document_group",
            "document_id": document_id,
            "group_id": group_id,
            "page_node_ids": page_node_ids,
            "source_cluster_id": source_cluster_id,
        }));
        mutations
    }

    /// Mirror Python `OntologyResolver._edge_cardinality_error`.
    fn edge_cardinality_error(
        &self,
        relation: &str,
        source_count: usize,
        target_count: usize,
    ) -> Option<String> {
        let shape = self
            .package
            .edge_shapes
            .iter()
            .find(|shape| shape.relation == relation)?;
        for (count, bound, side) in [
            (source_count, shape.max_source_endpoints, "source"),
            (target_count, shape.max_target_endpoints, "target"),
        ] {
            if bound > 0 && count > bound as usize {
                return Some(format!("edge_cardinality_violation:{relation}:{side}"));
            }
        }
        None
    }

    /// Mirror Python `_document_group_hyperedge_mutations`: one N-ary
    /// `member_of_document` edge plus optional ordered `next_page` edges.
    fn document_group_hyperedge_mutations(
        workspace_id: &str,
        document_id: &str,
        page_node_ids: &[String],
        source_cluster_id: Option<&str>,
        page_number_map: &BTreeMap<String, i64>,
    ) -> Vec<Value> {
        let group_id =
            document_group_id(workspace_id, source_cluster_id, document_id, page_node_ids);
        let mut mutations = vec![json!({
            "operation": "add_node",
            "node_class": "document_group",
            "node": {
                "node_id": group_id,
                "document_id": document_id,
                "source_cluster_id": source_cluster_id,
                "page_count": page_node_ids.len(),
                "workspace_id": workspace_id,
            },
        })];
        mutations.push(json!({
            "operation": "add_edge",
            "relation": "member_of_document",
            "source_ids": page_node_ids,
            "target_id": group_id,
            "source_role": "src",
            "target_role": "tgt",
            "hyperedge": true,
        }));
        if !page_number_map.is_empty() {
            let mut ordered = page_node_ids.to_vec();
            ordered.sort_by_key(|node_id| page_number_map.get(node_id).copied().unwrap_or(0));
            for pair in ordered.windows(2) {
                mutations.push(json!({
                    "operation": "add_edge",
                    "relation": "next_page",
                    "source_id": pair[0],
                    "target_id": pair[1],
                    "source_role": "src",
                    "target_role": "tgt",
                    "edge_id": next_page_edge_id(workspace_id, &pair[0], &pair[1]),
                }));
            }
        }
        mutations.push(json!({
            "operation": "document_group",
            "document_id": document_id,
            "group_id": group_id,
            "page_node_ids": page_node_ids,
            "source_cluster_id": source_cluster_id,
        }));
        mutations
    }

    /// Mirror Python `OntologyResolver._validate_topology_edit`.
    fn validate_topology_edit(&self, request: &DocumentEditRequest) -> (Vec<String>, Vec<Value>) {
        let mut errors: Vec<String> = Vec::new();
        let mut mutations: Vec<Value> = Vec::new();

        if request.cited_spans.is_empty() {
            errors.push("cited_spans_required".to_owned());
        }

        let relation = match request.operation.as_str() {
            "assert_topic_link" => "cites_span",
            "assert_contradiction" => "contradicts",
            "assert_supports" => "supports",
            _ => unreachable!("caller filters topology operations"),
        };
        let is_topic = request.operation == "assert_topic_link";

        if is_topic {
            if request.topic_node_id.as_deref().unwrap_or("").is_empty() {
                errors.push("topic_node_id_required_for_topic_link".to_owned());
            }
            if request.topic.as_deref().unwrap_or("").is_empty() {
                errors.push("topic_required_for_topic_link".to_owned());
            }
            if request.source_cluster_id.is_none() {
                errors.push("source_cluster_id_required_for_topic_link".to_owned());
            }
        } else {
            if request.claim_node_id.as_deref().unwrap_or("").is_empty() {
                errors.push(format!("claim_node_id_required_for_{}", request.operation));
            }
            if request.source_cluster_id.is_none() {
                errors.push("source_cluster_id_required_for_claim".to_owned());
            }
            if request.operation == "assert_contradiction" && request.cited_spans.len() < 2 {
                errors.push("contradiction_requires_at_least_two_targets".to_owned());
            }
            if request.operation == "assert_supports" && request.cited_spans.is_empty() {
                errors.push("supports_requires_at_least_one_target".to_owned());
            }
        }

        if !errors.is_empty() {
            return (errors, mutations);
        }

        let (class_name, source_role, node) = if is_topic {
            let mut topic_node = json!({
                "node_id": request.topic_node_id,
                "topic": request.topic,
                "source_cluster_id": request.source_cluster_id,
                "workspace_id": request.workspace_id,
            });
            if let Some(description) = &request.description {
                topic_node
                    .as_object_mut()
                    .expect("json object")
                    .insert("description".to_owned(), json!(description));
            }
            ("topic_node", "topic_node", topic_node)
        } else {
            let claim_type = request
                .claim_type
                .clone()
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| {
                    if request.operation == "assert_contradiction" {
                        "contradiction".to_owned()
                    } else {
                        "support".to_owned()
                    }
                });
            let mut claim_node = json!({
                "node_id": request.claim_node_id,
                "claim_type": claim_type,
                "source_cluster_id": request.source_cluster_id,
                "workspace_id": request.workspace_id,
            });
            if let Some(description) = &request.description {
                claim_node
                    .as_object_mut()
                    .expect("json object")
                    .insert("description".to_owned(), json!(description));
            }
            if let Some(confidence) = request.confidence {
                claim_node
                    .as_object_mut()
                    .expect("json object")
                    .insert("confidence".to_owned(), json!(confidence));
            }
            if !request.evidence_node_ids.is_empty() {
                claim_node.as_object_mut().expect("json object").insert(
                    "evidence_node_ids".to_owned(),
                    json!(request.evidence_node_ids),
                );
            }
            ("analytic_claim", "analytic_claim", claim_node)
        };

        let node_map = match node.as_object() {
            Some(map) => map.clone(),
            None => {
                errors.push(format!("{class_name} node payload must be an object"));
                return (errors, mutations);
            }
        };
        if let Some(class_descriptor) = self.package.classes.iter().find(|c| c.name == class_name) {
            for class_error in class_descriptor.validate_node(&node_map) {
                errors.push(format!("{class_name} {class_error}"));
            }
        }
        if !errors.is_empty() {
            return (errors, mutations);
        }

        mutations.push(json!({
            "operation": "add_node",
            "node_class": class_name,
            "node": node,
        }));

        for (node_id, citation) in &request.cited_spans {
            let content = match request.source_texts.get(node_id) {
                Some(text) => text,
                None => {
                    errors.push(format!("span_source_text_missing:{node_id}"));
                    continue;
                }
            };
            let origin_start = request.origin_starts.get(node_id).copied().unwrap_or(0);
            match resolve_cited_span(
                node_id,
                citation,
                content,
                request.document_id.as_deref(),
                origin_start,
            ) {
                Ok(resolved) => {
                    if let Some(shape_error) = self.check_edge_shape(relation, source_role, "src") {
                        errors.push(shape_error);
                        continue;
                    }
                    if let Some(node_mutation) = mutations
                        .iter_mut()
                        .find(|mutation| mutation["operation"] == "add_node")
                    {
                        if let Some(node_object) = node_mutation.as_object_mut() {
                            node_object
                                .entry("spans")
                                .or_insert_with(|| json!([]))
                                .as_array_mut()
                                .expect("spans is an array")
                                .push(resolved.to_payload());
                        }
                    }
                    mutations.push(json!({
                        "operation": "add_edge",
                        "relation": relation,
                        "source_id": node["node_id"],
                        "target_id": node_id,
                        "source_role": source_role,
                        "target_role": "src",
                        "span": resolved.to_payload(),
                    }));
                }
                Err(error) => errors.push(error),
            }
        }
        (errors, mutations)
    }

    /// Mirror Python `OntologyResolver._check_edge_shape`: return a
    /// deterministic error code when roles violate the edge shape.
    fn check_edge_shape(
        &self,
        relation: &str,
        source_role: &str,
        target_role: &str,
    ) -> Option<String> {
        let shape = self
            .package
            .edge_shapes
            .iter()
            .find(|e| e.relation == relation)?;
        if !shape.allowed_source_roles.iter().any(|r| r == source_role) {
            return Some(format!("edge_shape_violation:{relation}:source_role"));
        }
        if !shape.allowed_target_roles.iter().any(|r| r == target_role) {
            return Some(format!("edge_shape_violation:{relation}:target_role"));
        }
        None
    }
}

/// Mirror Python `_resolve_cited_span`: resolve one cited span against the
/// authoritative source text and return the deterministic error code on
/// failure.
///
/// Borrowed from kg-doc-parser ``workflow_ingest.page_index_tree.resolve_pointer``
/// and ``workflow_ingest.semantics.correct_and_validate_pointer``:
///
/// 1. In-bounds caller offsets whose slice equals the excerpt are
///    authoritative; the excerpt is rehydrated from the source slice.
/// 2. An in-bounds range whose slice disagrees fails closed with
///    ``span_excerpt_mismatch`` (strict final gate mirroring Python
///    ``pointer_source_validation_error``).
/// 3. Otherwise exactly one exact occurrence relocates it.
/// 4. Otherwise the fuzzy scan repairs a near miss; the canonical slice is
///    rehydrated and trimmed back to its non-whitespace extent.
/// 5. Anything else fails closed with a deterministic error code.
pub fn resolve_cited_span(
    node_id: &str,
    citation: &CitedSpan,
    content: &str,
    document_id: Option<&str>,
    origin_start: i64,
) -> Result<ResolvedSpan, String> {
    let excerpt: String = citation.excerpt.trim().to_owned();
    if excerpt.is_empty() {
        return Err(format!("span_excerpt_required:{node_id}"));
    }
    let doc_id = citation
        .doc_id
        .as_deref()
        .filter(|value| !value.is_empty())
        .or(document_id.filter(|value| !value.is_empty()));
    let Some(doc_id) = doc_id else {
        return Err(format!("span_doc_id_required:{node_id}"));
    };

    let content_chars: Vec<char> = content.chars().collect();
    let excerpt_chars: Vec<char> = excerpt.chars().collect();
    let mut offsets_out_of_bounds = false;

    if let (Some(start), Some(end)) = (citation.start_char, citation.end_char) {
        let mut end = end;
        if end == END_OF_SOURCE_SENTINEL {
            end = start + excerpt_chars.len() as i64;
        }
        if start < 0 || end <= start || end > content_chars.len() as i64 {
            offsets_out_of_bounds = true;
        } else {
            let start_index = start as usize;
            let end_index = end as usize;
            let slice: String = content_chars[start_index..end_index].iter().collect();
            if slice != excerpt {
                return Err(format!("span_excerpt_mismatch:{node_id}"));
            }
            return Ok(ResolvedSpan {
                node_id: node_id.to_owned(),
                doc_id: doc_id.to_owned(),
                start_char: start,
                end_char: end,
                excerpt: slice,
                source_cluster_id: citation.source_cluster_id.clone(),
                pointer_scope: "aggregate".to_owned(),
                repair_method: "authoritative".to_owned(),
            });
        }
    }

    let occurrences = count_exact_occurrences(&content_chars, &excerpt_chars);
    if occurrences == 1 {
        let start = find_exact_occurrence(&content_chars, &excerpt_chars, 0)
            .expect("one occurrence exists");
        let end = start + excerpt_chars.len();
        let slice: String = content_chars[start..end].iter().collect();
        return Ok(ResolvedSpan {
            node_id: node_id.to_owned(),
            doc_id: doc_id.to_owned(),
            start_char: start as i64,
            end_char: end as i64,
            excerpt: slice,
            source_cluster_id: citation.source_cluster_id.clone(),
            pointer_scope: "aggregate".to_owned(),
            repair_method: "exact".to_owned(),
        });
    }
    if occurrences > 1 {
        return Err(format!("span_ambiguous:{node_id}"));
    }

    if let Some(hit) = find_best_fuzzy_span(&content_chars, &excerpt_chars, origin_start) {
        // The fuzzy scan window can be wider than the excerpt; trim the
        // rehydrated slice back to its non-whitespace extent so the canonical
        // excerpt is what the citation carries (mirrors Python).
        let window: Vec<char> = content_chars[hit.start..hit.end].to_vec();
        let trimmed: Vec<char> = trim_whitespace_chars(&window);
        if !trimmed.is_empty() {
            let leading = window.iter().position(|c| !c.is_whitespace()).unwrap_or(0);
            let start = hit.start + leading;
            let end = start + trimmed.len();
            return Ok(ResolvedSpan {
                node_id: node_id.to_owned(),
                doc_id: doc_id.to_owned(),
                start_char: start as i64,
                end_char: end as i64,
                excerpt: trimmed.into_iter().collect(),
                source_cluster_id: citation.source_cluster_id.clone(),
                pointer_scope: "aggregate".to_owned(),
                repair_method: "fuzzy".to_owned(),
            });
        }
    }

    if offsets_out_of_bounds {
        return Err(format!("span_offsets_out_of_bounds:{node_id}"));
    }
    Err(format!("span_not_resolvable:{node_id}"))
}

fn trim_whitespace_chars(chars: &[char]) -> Vec<char> {
    let mut start = 0;
    let mut end = chars.len();
    while start < end && chars[start].is_whitespace() {
        start += 1;
    }
    while end > start && chars[end - 1].is_whitespace() {
        end -= 1;
    }
    chars[start..end].to_vec()
}

/// Mirror Python `_count_exact_occurrences` over code-point sequences.
fn count_exact_occurrences(content: &[char], excerpt: &[char]) -> usize {
    let mut count = 0;
    let mut start = 0;
    while let Some(found) = find_exact_occurrence(content, excerpt, start) {
        count += 1;
        start = found + 1;
    }
    count
}

/// Mirror Python ``str.find`` over code-point sequences.
fn find_exact_occurrence(content: &[char], excerpt: &[char], from: usize) -> Option<usize> {
    if excerpt.is_empty() || from + excerpt.len() > content.len() {
        return None;
    }
    (from..=(content.len() - excerpt.len()))
        .find(|&start| content[start..start + excerpt.len()] == *excerpt)
}

/// Mirror core ``kogwistar.fuzzy_offsets.offset_repair_threshold``: the
/// excerpt-length ladder gating repair quality (0-100 score scale).
pub fn offset_repair_threshold(excerpt_len: usize) -> f64 {
    if excerpt_len <= 8 {
        95.0
    } else if excerpt_len <= 20 {
        92.0
    } else if excerpt_len <= 60 {
        88.0
    } else if excerpt_len <= 120 {
        85.0
    } else {
        82.0
    }
}

/// A fuzzy candidate hit (mirrors core ``FuzzySpanHit``; offsets are code-point
/// indexes with exclusive ``end``).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FuzzySpanHit {
    pub start: usize,
    pub end: usize,
    pub score: f64,
}

/// Mirror core ``kogwistar.fuzzy_offsets.find_best_fuzzy_span`` scan
/// semantics (scan band, width deltas, step, threshold gate, sort by
/// ``(-score, |start - origin_start|, width)``, dedupe by start). The scorer
/// backend diverges by design: normalized Levenshtein similarity instead of
/// rapidfuzz ``partial_ratio`` (see module docs).
pub fn find_best_fuzzy_span(
    content: &[char],
    excerpt: &[char],
    origin_start: i64,
) -> Option<FuzzySpanHit> {
    let excerpt_len = excerpt.len();
    if excerpt_len == 0 {
        return None;
    }
    let threshold = offset_repair_threshold(excerpt_len);
    let scan_band = std::cmp::max(2000, excerpt_len * 50) as i64;
    let origin = std::cmp::max(0, origin_start);
    let lo = std::cmp::max(0, origin - scan_band) as usize;
    let hi = std::cmp::min(content.len() as i64, origin + scan_band) as usize;
    if lo >= hi {
        return None;
    }
    let region = &content[lo..hi];

    let mut deltas = vec![0isize];
    if excerpt_len >= 20 {
        let delta_5 = std::cmp::max(1, excerpt_len / 20) as isize;
        deltas.push(delta_5);
        deltas.push(-delta_5);
    }
    if excerpt_len >= 60 {
        let delta_10 = std::cmp::max(2, excerpt_len / 10) as isize;
        deltas.push(delta_10);
        deltas.push(-delta_10);
    }
    let step = if excerpt_len <= 40 {
        1
    } else {
        std::cmp::max(2, excerpt_len / 25)
    };
    let content_norm = normalize_for_fuzzy_filter(content);

    let mut hits: Vec<FuzzySpanHit> = Vec::new();
    for delta in deltas {
        let width = excerpt_len as isize + delta;
        if width <= 0 || width as usize > region.len() {
            continue;
        }
        let width = width as usize;
        let max_i = region.len() - width;
        let mut i = 0;
        while i <= max_i {
            let candidate = &region[i..i + width];
            // Mirrors kg-doc-parser page_index_find_best_fuzzy_span: a
            // candidate equal to the whole normalized content is a trivial
            // match, never a repair.
            if normalize_for_fuzzy_filter(candidate) != content_norm {
                let score = levenshtein_similarity_score(candidate, excerpt);
                if score >= threshold {
                    hits.push(FuzzySpanHit {
                        start: lo + i,
                        end: lo + i + width,
                        score,
                    });
                }
            }
            i += step;
        }
    }

    if hits.is_empty() {
        return None;
    }
    hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                (a.start as i64 - origin)
                    .abs()
                    .cmp(&(b.start as i64 - origin).abs())
            })
            .then_with(|| (a.end - a.start).cmp(&(b.end - b.start)))
    });
    let mut seen_starts = std::collections::HashSet::new();
    hits.into_iter().find(|hit| seen_starts.insert(hit.start))
}

/// Normalize text the way kg-doc-parser ``page_index_normalize_text`` does:
/// collapse whitespace and lowercase (compared over code points).
fn normalize_for_fuzzy_filter(chars: &[char]) -> String {
    let mut out = String::new();
    let mut previous_whitespace = true;
    for ch in chars {
        if ch.is_whitespace() {
            if !previous_whitespace {
                out.push(' ');
                previous_whitespace = true;
            }
        } else {
            out.extend(ch.to_lowercase());
            previous_whitespace = false;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Fuzzy candidate scorer: normalized Levenshtein similarity on the 0-100
/// scale (documented divergence from Python rapidfuzz ``partial_ratio``; see
/// module docs).
fn levenshtein_similarity_score(candidate: &[char], excerpt: &[char]) -> f64 {
    if candidate.is_empty() || excerpt.is_empty() {
        return 0.0;
    }
    let distance = levenshtein_distance(candidate, excerpt);
    let max_len = candidate.len().max(excerpt.len());
    100.0 * (1.0 - distance as f64 / max_len as f64)
}

/// Two-row Levenshtein distance over code points.
fn levenshtein_distance(a: &[char], b: &[char]) -> usize {
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    let mut current = vec![0; b.len() + 1];
    for (i, char_a) in a.iter().enumerate() {
        current[0] = i + 1;
        for (j, char_b) in b.iter().enumerate() {
            let substitution = previous[j] + usize::from(char_a != char_b);
            let deletion = previous[j + 1] + 1;
            let insertion = current[j] + 1;
            current[j + 1] = substitution.min(deletion).min(insertion);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[b.len()]
}

/// Mirror Python `compute_document_edit_digest`: sorted keys, compact
/// separators, no ASCII escaping (``ensure_ascii=False``); optional topology
/// identifiers only enter the payload when set so legacy digests stay
/// byte-stable.
#[allow(clippy::too_many_arguments)]
pub fn compute_document_edit_digest(
    workspace_id: &str,
    operation: &str,
    document_id: Option<&str>,
    page_node_ids: &[String],
    source_cluster_id: Option<&str>,
    version: i64,
    topic_node_id: Option<&str>,
    claim_node_id: Option<&str>,
    target_node_id: Option<&str>,
    replacement_node_id: Option<&str>,
    reason: Option<&str>,
) -> String {
    let mut payload = Map::new();
    payload.insert("version".to_owned(), json!(version));
    payload.insert("workspace_id".to_owned(), json!(workspace_id));
    payload.insert("operation".to_owned(), json!(operation));
    payload.insert(
        "document_id".to_owned(),
        match document_id {
            Some(value) => json!(value),
            None => Value::Null,
        },
    );
    let mut sorted_pages = page_node_ids.to_vec();
    sorted_pages.sort();
    payload.insert("page_node_ids".to_owned(), json!(sorted_pages));
    payload.insert(
        "source_cluster_id".to_owned(),
        match source_cluster_id {
            Some(value) => json!(value),
            None => Value::Null,
        },
    );
    if let Some(value) = topic_node_id {
        payload.insert("topic_node_id".to_owned(), json!(value));
    }
    if let Some(value) = claim_node_id {
        payload.insert("claim_node_id".to_owned(), json!(value));
    }
    if let Some(value) = target_node_id {
        payload.insert("target_node_id".to_owned(), json!(value));
    }
    if let Some(value) = replacement_node_id {
        payload.insert("replacement_node_id".to_owned(), json!(value));
    }
    if let Some(value) = reason {
        payload.insert("reason".to_owned(), json!(value));
    }
    // serde_json::Map is a BTreeMap (sorted keys); to_string is compact with
    // raw UTF-8, matching Python json.dumps(sort_keys=True,
    // separators=(",", ":"), ensure_ascii=False).
    let canonical = serde_json::to_string(&Value::Object(payload)).expect("serialize payload");
    "sha256:".to_owned() + &hex::encode(Sha256::digest(canonical.as_bytes()))
}

/// A validated document_edit proposal, ready for propose/confirm (mirrors
/// Python `DocumentEditProposal`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DocumentEditProposal {
    pub workspace_id: String,
    pub operation: String,
    pub document_id: Option<String>,
    pub page_node_ids: Vec<String>,
    pub source_cluster_id: Option<String>,
    pub valid: bool,
    pub errors: Vec<String>,
    pub proposed_mutations: Vec<Value>,
    pub digest: String,
    pub updated_at_ms: i64,
    pub target_node_id: Option<String>,
    pub replacement_node_id: Option<String>,
    pub reason: Option<String>,
}

impl DocumentEditProposal {
    /// Mirror Python `DocumentEditProposal.model_dump`.
    pub fn to_payload(&self) -> Value {
        json!({
            "workspace_id": self.workspace_id,
            "operation": self.operation,
            "document_id": self.document_id,
            "page_node_ids": self.page_node_ids,
            "source_cluster_id": self.source_cluster_id,
            "valid": self.valid,
            "errors": self.errors,
            "proposed_mutations": self.proposed_mutations,
            "digest": self.digest,
            "updated_at_ms": self.updated_at_ms,
            "target_node_id": self.target_node_id,
            "replacement_node_id": self.replacement_node_id,
            "reason": self.reason,
        })
    }

    fn from_payload(item: &Value) -> Option<Self> {
        let object = item.as_object()?;
        Some(Self {
            workspace_id: object.get("workspace_id")?.as_str()?.to_owned(),
            operation: object.get("operation")?.as_str()?.to_owned(),
            document_id: object
                .get("document_id")
                .and_then(Value::as_str)
                .map(str::to_owned),
            page_node_ids: object
                .get("page_node_ids")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            source_cluster_id: object
                .get("source_cluster_id")
                .and_then(Value::as_str)
                .map(str::to_owned),
            valid: object
                .get("valid")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            errors: object
                .get("errors")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            proposed_mutations: object
                .get("proposed_mutations")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            digest: object.get("digest")?.as_str()?.to_owned(),
            updated_at_ms: object.get("updated_at_ms")?.as_i64()?,
            target_node_id: object
                .get("target_node_id")
                .and_then(Value::as_str)
                .map(str::to_owned),
            replacement_node_id: object
                .get("replacement_node_id")
                .and_then(Value::as_str)
                .map(str::to_owned),
            reason: object
                .get("reason")
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
    }
}

/// Per-workspace document edit proposal storage under the data dir (mirrors
/// Python `DocumentEditStore`: one JSON file per workspace, thread-safe
/// writes, corrupt-tolerant reads, atomic ``.tmp`` + rename writes).
#[derive(Debug)]
pub struct DocumentEditStore {
    root: PathBuf,
    write_lock: Mutex<()>,
}

impl DocumentEditStore {
    /// Open the store rooted at ``<data_dir>/document_edit`` (mirrors Python
    /// `DocumentEditStore.__init__`).
    pub fn new(data_dir: impl AsRef<Path>) -> Self {
        Self {
            root: data_dir.as_ref().join("document_edit"),
            write_lock: Mutex::new(()),
        }
    }

    /// Mirror Python `DocumentEditStore._path`:
    /// ``<root>/<safe>--<sha256[:16]>.json``.
    pub fn path(&self, workspace_id: &str) -> PathBuf {
        let safe: String = workspace_id
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                    ch
                } else {
                    '_'
                }
            })
            .take(64)
            .collect();
        let safe = if safe.is_empty() { "ws" } else { safe.as_str() };
        let digest = hex::encode(Sha256::digest(workspace_id.as_bytes()));
        let digest: String = digest.chars().take(16).collect();
        self.root.join(format!("{safe}--{digest}.json"))
    }

    /// Mirror Python `DocumentEditStore.read`: proposals keyed
    /// ``"{operation}:{document_id or 'all'}"``; a missing, unreadable,
    /// corrupt, or non-object file degrades to ``None``; invalid entries are
    /// skipped; an all-invalid file reads as absent.
    pub fn read(&self, workspace_id: &str) -> Option<BTreeMap<String, DocumentEditProposal>> {
        let raw = fs::read_to_string(self.path(workspace_id)).ok()?;
        let value: Value = serde_json::from_str(&raw).ok()?;
        let object = value.as_object()?;
        let mut result = BTreeMap::new();
        for (key, item) in object {
            if let Some(proposal) = DocumentEditProposal::from_payload(item) {
                result.insert(key.clone(), proposal);
            }
        }
        if result.is_empty() {
            None
        } else {
            Some(result)
        }
    }

    /// Mirror Python `DocumentEditStore.write`: persist ``proposal`` under
    /// its workspace key, atomically.
    pub fn write(&self, proposal: &DocumentEditProposal) -> io::Result<()> {
        if proposal.workspace_id.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "proposal requires a non-empty workspace_id",
            ));
        }
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        fs::create_dir_all(&self.root)?;
        let path = self.path(&proposal.workspace_id);
        let mut existing: Map<String, Value> = Map::new();
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(Value::Object(object)) = serde_json::from_str::<Value>(&raw) {
                existing = object;
            }
        }
        let key = format!(
            "{}:{}",
            proposal.operation,
            proposal.document_id.as_deref().unwrap_or("all")
        );
        existing.insert(key, proposal.to_payload());
        let payload = serde_json::to_vec(&Value::Object(existing))
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let mut temp_name = path.as_os_str().to_os_string();
        temp_name.push(".tmp");
        let temp = PathBuf::from(temp_name);
        fs::write(&temp, &payload)?;
        fs::rename(&temp, &path)?;
        Ok(())
    }

    /// Mirror Python `DocumentEditStore.clear`: idempotent removal.
    pub fn clear(&self, workspace_id: &str) -> io::Result<()> {
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        match fs::remove_file(self.path(workspace_id)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

/// Parse the MCP ``document_edit`` arguments into a `DocumentEditRequest`
/// (mirrors the argument parsing in Python
/// `AgentDocumentEditToolsMixin.document_edit`).
pub fn parse_document_edit_request(arguments: &Value, workspace_id: &str) -> DocumentEditRequest {
    let mut request = DocumentEditRequest {
        workspace_id: workspace_id.to_owned(),
        ..Default::default()
    };
    request.operation =
        opt_argument_str(arguments, "operation").unwrap_or_else(|| "validate".to_owned());
    request.document_id = non_empty_str(arguments, "document_id");
    request.source_cluster_id = non_empty_str(arguments, "source_cluster_id");
    request.topic_node_id = non_empty_str(arguments, "topic_node_id");
    request.topic = non_empty_str(arguments, "topic");
    request.claim_node_id = non_empty_str(arguments, "claim_node_id");
    request.claim_type = non_empty_str(arguments, "claim_type");
    request.description = non_empty_str(arguments, "description");
    request.target_node_id = non_empty_str(arguments, "target_node_id");
    request.replacement_node_id = non_empty_str(arguments, "replacement_node_id");
    request.reason = non_empty_str(arguments, "reason");
    if let Some(page_node_ids) = arguments.get("page_node_ids").and_then(Value::as_array) {
        request.page_node_ids = page_node_ids
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
    }
    if let Some(evidence) = arguments.get("evidence_node_ids").and_then(Value::as_array) {
        request.evidence_node_ids = evidence
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
    }
    if let Some(map) = arguments.get("page_number_map").and_then(Value::as_object) {
        for (key, value) in map {
            if let Some(number) = value.as_i64().or_else(|| value.as_f64().map(|v| v as i64)) {
                request.page_number_map.insert(key.clone(), number);
            }
        }
    }
    if let Some(map) = arguments.get("origin_starts").and_then(Value::as_object) {
        for (key, value) in map {
            if let Some(number) = value.as_i64().or_else(|| value.as_f64().map(|v| v as i64)) {
                request.origin_starts.insert(key.clone(), number);
            }
        }
    }
    if let Some(map) = arguments.get("source_texts").and_then(Value::as_object) {
        for (key, value) in map {
            if let Some(text) = value.as_str() {
                request.source_texts.insert(key.clone(), text.to_owned());
            }
        }
    }
    if let Some(map) = arguments.get("target_spans").and_then(Value::as_object) {
        for (node_id, item) in map {
            let Some(item) = item.as_object() else {
                continue;
            };
            request.cited_spans.insert(
                node_id.clone(),
                CitedSpan {
                    doc_id: item
                        .get("doc_id")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    excerpt: item
                        .get("excerpt")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    start_char: item.get("start_char").and_then(Value::as_i64).or_else(|| {
                        item.get("start_char")
                            .and_then(Value::as_f64)
                            .map(|v| v as i64)
                    }),
                    end_char: item.get("end_char").and_then(Value::as_i64).or_else(|| {
                        item.get("end_char")
                            .and_then(Value::as_f64)
                            .map(|v| v as i64)
                    }),
                    source_cluster_id: item
                        .get("source_cluster_id")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                },
            );
        }
    }
    request.confidence = arguments
        .get("confidence")
        .and_then(|value| value.as_f64().or_else(|| value.as_i64().map(|v| v as f64)));
    request
}

fn opt_argument_str(arguments: &Value, name: &str) -> Option<String> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|value| !value.is_empty())
}

fn non_empty_str(arguments: &Value, name: &str) -> Option<String> {
    opt_argument_str(arguments, name)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Error returned by [`compose_packages`] (mirrors Python
/// `config.compose_ontology_packages` raising `ValueError`).
#[derive(Debug, Eq, PartialEq, Error)]
pub enum OntologyCompositionError {
    /// Mirrors Python
    /// `ValueError("ontology_composition_conflict:<kind>:<name>")`.
    #[error("ontology_composition_conflict:{kind}:{name}")]
    Conflict { kind: &'static str, name: String },
    /// Mirrors Python flat `ValueError` messages that carry no
    /// `<kind>:<name>` suffix (endpoint_resolution merge conflict and
    /// edge-shape cardinality conflict; ADR D5).
    #[error("{0}")]
    FlatConflict(String),
    /// Mirrors Python
    /// `ValueError("ontology_composition_requires_at_least_one_package")`.
    #[error("ontology_composition_requires_at_least_one_package")]
    Empty,
}

/// Error returned by [`DocumentEditResolver::load_with_selection`] (mirrors
/// Python `config.load_ontology_resolver` / `load_ontology_packages`
/// raising `FileNotFoundError` / `ValueError`).
#[derive(Debug, Eq, PartialEq, Error)]
pub enum OntologyLoadError {
    /// Mirrors Python `FileNotFoundError("ontology_package_missing:<path>")`.
    #[error("ontology_package_missing:{path}")]
    Missing { path: String },
    /// Mirrors Python `ValueError("invalid_ontology_package:<path>")`.
    #[error("invalid_ontology_package:{path}")]
    Invalid { path: String },
    /// Mirrors Python
    /// `ValueError("invalid_ontology_selection_config:<path>")`.
    #[error("invalid_ontology_selection_config:{path}")]
    InvalidSelectionConfig { path: String },
    /// Mirrors Python
    /// `ValueError("ontology_package_digest_mismatch:<name>:<path>")`.
    #[error("ontology_package_digest_mismatch:{name}:{path}")]
    DigestMismatch { name: String, path: String },
    /// The embedded bundled package failed its own digest gate (Python's
    /// bundled file ships verified with the wheel, so this is unreachable
    /// in practice).
    #[error("embedded_ontology_unavailable")]
    EmbeddedUnavailable,
    #[error(transparent)]
    Composition(#[from] OntologyCompositionError),
}

/// Parse an ontology package document and verify its digest (mirrors the
/// Python `_parse_ontology_package` plus the per-file digest gate inside
/// `config.load_ontology_packages`).
fn package_from_json_str(raw: &str, display: &str) -> Result<OntologyPackage, OntologyLoadError> {
    let parsed: RawOntologyPackage =
        serde_json::from_str(raw).map_err(|_| OntologyLoadError::Invalid {
            path: display.to_owned(),
        })?;
    let package = OntologyPackage {
        version: parsed.version,
        name: parsed.name,
        description: parsed.description,
        classes: parsed
            .classes
            .into_iter()
            .map(|c| OntologyClassDescriptor {
                name: c.name,
                description: c.description,
                required_fields: c.required_fields,
                optional_fields: c.optional_fields,
            })
            .collect(),
        relations: parsed
            .relations
            .into_iter()
            .map(|r| OntologyRelationDescriptor {
                name: r.name,
                description: r.description,
                source_role: r.source_role,
                target_role: r.target_role,
            })
            .collect(),
        edge_shapes: parsed
            .edge_shapes
            .into_iter()
            .map(|e| OntologyEdgeShapeDescriptor {
                relation: e.relation,
                allowed_source_roles: e.allowed_source_roles,
                allowed_target_roles: e.allowed_target_roles,
                max_source_endpoints: e.max_source_endpoints,
                max_target_endpoints: e.max_target_endpoints,
            })
            .collect(),
        content_digest: parsed.content_digest,
        endpoint_resolution: parsed
            .endpoint_resolution
            .map(|r| OntologyEndpointResolution {
                namespaces: r.namespaces,
                write_namespace: r.write_namespace,
            }),
    };
    if !package.verify_digest() {
        return Err(OntologyLoadError::DigestMismatch {
            name: package.name.clone(),
            path: display.to_owned(),
        });
    }
    Ok(package)
}

/// Deterministically merge ontology packages into one composed package
/// (mirrors Python `config.compose_ontology_packages`). Identical duplicate
/// class/relation/edge-shape definitions dedupe; the same name with a
/// conflicting definition returns `OntologyCompositionError::Conflict` with
/// the same message as the Python `ValueError`. The composed package carries
/// a fresh self-consistent `content_digest` rendered byte-identically to the
/// Python normalization.
pub fn compose_packages(
    packages: &[OntologyPackage],
) -> Result<OntologyPackage, OntologyCompositionError> {
    let Some(first) = packages.first() else {
        return Err(OntologyCompositionError::Empty);
    };
    if packages.len() == 1 {
        return Ok(first.clone());
    }
    let mut classes: Vec<OntologyClassDescriptor> = Vec::new();
    for package in packages {
        for descriptor in &package.classes {
            match classes
                .iter()
                .position(|existing| existing.name == descriptor.name)
            {
                None => classes.push(descriptor.clone()),
                Some(index) if classes[index] == *descriptor => {}
                Some(_) => {
                    return Err(OntologyCompositionError::Conflict {
                        kind: "class",
                        name: descriptor.name.clone(),
                    });
                }
            }
        }
    }
    let mut relations: Vec<OntologyRelationDescriptor> = Vec::new();
    for package in packages {
        for descriptor in &package.relations {
            match relations
                .iter()
                .position(|existing| existing.name == descriptor.name)
            {
                None => relations.push(descriptor.clone()),
                Some(index) if relations[index] == *descriptor => {}
                Some(_) => {
                    return Err(OntologyCompositionError::Conflict {
                        kind: "relation",
                        name: descriptor.name.clone(),
                    });
                }
            }
        }
    }
    let mut endpoint_resolution: Option<OntologyEndpointResolution> = None;
    for package in packages {
        if let Some(resolution) = &package.endpoint_resolution {
            match &endpoint_resolution {
                None => endpoint_resolution = Some(resolution.clone()),
                Some(existing) if existing == resolution => {}
                Some(_) => {
                    return Err(OntologyCompositionError::FlatConflict(
                        "ontology_composition_conflict:endpoint_resolution".to_owned(),
                    ));
                }
            }
        }
    }
    let mut edge_shapes: Vec<OntologyEdgeShapeDescriptor> = Vec::new();
    for package in packages {
        for descriptor in &package.edge_shapes {
            match edge_shapes
                .iter()
                .position(|existing| existing.relation == descriptor.relation)
            {
                None => edge_shapes.push(descriptor.clone()),
                Some(index) if edge_shapes[index] == *descriptor => {}
                Some(index) => {
                    // Same roles with differing cardinality bounds gets the
                    // typed cardinality-conflict code (mirrors Python).
                    if edge_shapes[index].allowed_source_roles == descriptor.allowed_source_roles
                        && edge_shapes[index].allowed_target_roles
                            == descriptor.allowed_target_roles
                    {
                        return Err(OntologyCompositionError::FlatConflict(format!(
                            "edge_cardinality_conflict:{}",
                            descriptor.relation
                        )));
                    }
                    return Err(OntologyCompositionError::Conflict {
                        kind: "edge_shape",
                        name: descriptor.relation.clone(),
                    });
                }
            }
        }
    }
    let mut names: Vec<&str> = packages
        .iter()
        .map(|package| package.name.as_str())
        .filter(|name| !name.is_empty())
        .collect();
    names.sort_unstable();
    names.dedup();
    let mut composed = OntologyPackage {
        version: packages
            .iter()
            .map(|package| package.version)
            .max()
            .unwrap_or(1),
        name: names.join("+"),
        description: packages
            .iter()
            .map(|package| package.description.as_str())
            .filter(|description| !description.is_empty())
            .collect::<Vec<_>>()
            .join(" | "),
        classes,
        relations,
        edge_shapes,
        content_digest: String::new(),
        endpoint_resolution,
    };
    composed.content_digest =
        hex::encode(Sha256::digest(composed.python_digest_payload().as_bytes()));
    Ok(composed)
}

/// Environment variable naming ontology package / selection config paths
/// (mirrors Python `config.ONTOLOGY_PATHS_ENV_VAR`).
#[cfg(not(target_arch = "wasm32"))]
pub const ONTOLOGY_PATHS_ENV_VAR: &str = "LLM_WIKI_ONTOLOGY_PATHS";

/// Read, parse and digest-verify one package file (mirrors the per-file
/// branch of Python `config.load_ontology_packages`).
#[cfg(not(target_arch = "wasm32"))]
fn load_package_file(path: &Path) -> Result<OntologyPackage, OntologyLoadError> {
    let display = path.display().to_string();
    let text = fs::read_to_string(path).map_err(|_| OntologyLoadError::Missing {
        path: display.clone(),
    })?;
    package_from_json_str(&text, &display)
}

/// A JSON document is a selection config when it carries `packages` or
/// `path` (mirrors Python `config._is_selection_config`).
#[cfg(not(target_arch = "wasm32"))]
fn is_selection_config(value: &Value) -> bool {
    value.get("packages").is_some_and(|entry| !entry.is_null())
        || value.get("path").is_some_and(|entry| !entry.is_null())
}

/// Expand a selection config into package paths; relative entries resolve
/// against the config file's directory (mirrors Python
/// `config._selection_config_package_paths`).
#[cfg(not(target_arch = "wasm32"))]
fn parse_selection_config(
    value: &Value,
    config_path: &Path,
) -> Result<Vec<PathBuf>, OntologyLoadError> {
    let invalid = || OntologyLoadError::InvalidSelectionConfig {
        path: config_path.display().to_string(),
    };
    let entries: Vec<String> =
        if let Some(packages) = value.get("packages").filter(|entry| !entry.is_null()) {
            let Some(array) = packages.as_array() else {
                return Err(invalid());
            };
            let mut collected = Vec::with_capacity(array.len());
            for item in array {
                let Some(text) = item.as_str() else {
                    return Err(invalid());
                };
                collected.push(text.to_owned());
            }
            collected
        } else if let Some(single) = value.get("path") {
            let Some(text) = single.as_str() else {
                return Err(invalid());
            };
            vec![text.to_owned()]
        } else {
            return Err(invalid());
        };
    if entries.is_empty() || entries.iter().any(|entry| entry.trim().is_empty()) {
        return Err(invalid());
    }
    let base = config_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Ok(entries
        .iter()
        .map(|entry| {
            let candidate = PathBuf::from(entry);
            if candidate.is_absolute() {
                candidate
            } else {
                base.join(candidate)
            }
        })
        .collect())
}

/// Expand one path into package paths; selection configs expand, plain
/// package JSONs stay as-is (mirrors Python `config.expand_selection_path`).
#[cfg(not(target_arch = "wasm32"))]
fn expand_selection_path(path: &Path) -> Result<Vec<PathBuf>, OntologyLoadError> {
    let display = path.display().to_string();
    let text = fs::read_to_string(path).map_err(|_| OntologyLoadError::Missing {
        path: display.clone(),
    })?;
    let value: Value =
        serde_json::from_str(&text).map_err(|_| OntologyLoadError::Invalid { path: display })?;
    if is_selection_config(&value) {
        parse_selection_config(&value, path)
    } else {
        Ok(vec![path.to_path_buf()])
    }
}

/// Resolve the selection priority chain to package paths, or `None` for the
/// embedded bundled default (mirrors Python
/// `config._resolve_selection_paths`).
#[cfg(not(target_arch = "wasm32"))]
fn resolve_selection_paths(
    workspace_id: Option<&str>,
    data_dir: Option<&Path>,
    explicit_path: Option<&Path>,
) -> Result<Option<Vec<PathBuf>>, OntologyLoadError> {
    if let Some(explicit) = explicit_path {
        return Ok(Some(expand_selection_path(explicit)?));
    }
    if let (Some(workspace), Some(dir)) = (workspace_id, data_dir) {
        let config_path = dir.join("ontology").join(format!("{workspace}.json"));
        if config_path.is_file() {
            return Ok(Some(expand_selection_path(&config_path)?));
        }
    }
    if let Ok(value) = std::env::var(ONTOLOGY_PATHS_ENV_VAR) {
        let entries: Vec<PathBuf> = std::env::split_paths(&value)
            .filter(|path| !path.as_os_str().is_empty())
            .collect();
        if !entries.is_empty() {
            let mut paths = Vec::new();
            for entry in &entries {
                paths.extend(expand_selection_path(entry)?);
            }
            return Ok(Some(paths));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTENT: &str = "Integration Overview\nThe MagicCube marker sentence is unique here.\nTrailing prose that does not repeat the marker.\n";
    const EXCERPT: &str = "The MagicCube marker sentence is unique here.";
    // "Integration Overview\n" is 21 code points.
    const START: i64 = 21;

    fn topic_request() -> DocumentEditRequest {
        let mut cited_spans = BTreeMap::new();
        cited_spans.insert(
            "page-1".to_owned(),
            CitedSpan {
                doc_id: Some("doc-1".to_owned()),
                excerpt: EXCERPT.to_owned(),
                start_char: None,
                end_char: None,
                source_cluster_id: None,
            },
        );
        let mut source_texts = BTreeMap::new();
        source_texts.insert("page-1".to_owned(), CONTENT.to_owned());
        DocumentEditRequest {
            workspace_id: "ws-topology".to_owned(),
            operation: "assert_topic_link".to_owned(),
            topic_node_id: Some("topic-1".to_owned()),
            topic: Some("magic cube taxonomy".to_owned()),
            source_cluster_id: Some("cluster-topology".to_owned()),
            cited_spans,
            source_texts,
            ..Default::default()
        }
    }

    #[test]
    fn embedded_package_digest_verifies() {
        // Mirrors the Python OntologyResolver.load_from_file digest gate.
        let resolver = DocumentEditResolver::load_default().expect("digest verifies");
        assert!(resolver.package.verify_digest());
        assert_eq!(resolver.package.name, "page_document_assembler");
    }

    #[test]
    fn topic_link_resolves_exact_span() {
        let resolver = DocumentEditResolver::load_default().unwrap();
        let result = resolver.validate_edit(&topic_request());
        assert!(result.valid, "{:?}", result.errors);
        let edges: Vec<&Value> = result
            .proposed_mutations
            .iter()
            .filter(|m| m["operation"] == "add_edge")
            .collect();
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0]["relation"], "cites_span");
        assert_eq!(edges[0]["source_role"], "topic_node");
        assert_eq!(edges[0]["target_role"], "src");
        assert_eq!(edges[0]["span"]["repair_method"], "exact");
        assert_eq!(edges[0]["span"]["start_char"], START);
        assert_eq!(
            edges[0]["span"]["end_char"],
            START + EXCERPT.chars().count() as i64
        );
        assert_eq!(edges[0]["span"]["pointer_scope"], "aggregate");
    }

    #[test]
    fn topic_node_mutation_carries_resolved_spans() {
        let resolver = DocumentEditResolver::load_default().unwrap();
        let result = resolver.validate_edit(&topic_request());
        assert!(result.valid, "{:?}", result.errors);
        let node = result
            .proposed_mutations
            .iter()
            .find(|m| m["operation"] == "add_node")
            .expect("topic node emitted");
        let spans = node["spans"].as_array().expect("node spans emitted");
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0]["doc_id"], "doc-1");
        assert_eq!(spans[0]["start_char"], START);
        assert_eq!(spans[0]["excerpt"], EXCERPT);
    }

    #[test]
    fn topic_link_accepts_authoritative_offsets() {
        let resolver = DocumentEditResolver::load_default().unwrap();
        let mut request = topic_request();
        request.cited_spans.get_mut("page-1").unwrap().start_char = Some(START);
        request.cited_spans.get_mut("page-1").unwrap().end_char =
            Some(START + EXCERPT.chars().count() as i64);
        let result = resolver.validate_edit(&request);
        assert!(result.valid, "{:?}", result.errors);
        let edge = result
            .proposed_mutations
            .iter()
            .find(|m| m["operation"] == "add_edge")
            .expect("edge emitted");
        assert_eq!(edge["span"]["repair_method"], "authoritative");
    }

    #[test]
    fn topic_link_rejects_ambiguous_excerpt() {
        let resolver = DocumentEditResolver::load_default().unwrap();
        let mut request = topic_request();
        request
            .source_texts
            .insert("page-1".to_owned(), format!("{CONTENT}{CONTENT}"));
        let result = resolver.validate_edit(&request);
        assert!(!result.valid);
        assert!(result.errors.iter().any(|e| e == "span_ambiguous:page-1"));
    }

    #[test]
    fn topic_link_rejects_out_of_bounds_offsets() {
        let resolver = DocumentEditResolver::load_default().unwrap();
        let mut request = topic_request();
        let citation = request.cited_spans.get_mut("page-1").unwrap();
        citation.excerpt = "needle that does not exist".to_owned();
        citation.start_char = Some(9999);
        citation.end_char = Some(10020);
        let result = resolver.validate_edit(&request);
        assert!(!result.valid);
        assert!(result
            .errors
            .iter()
            .any(|e| e == "span_offsets_out_of_bounds:page-1"));
    }

    #[test]
    fn topic_link_rejects_excerpt_mismatch() {
        let resolver = DocumentEditResolver::load_default().unwrap();
        let mut request = topic_request();
        let citation = request.cited_spans.get_mut("page-1").unwrap();
        citation.start_char = Some(0);
        citation.end_char = Some(5);
        let result = resolver.validate_edit(&request);
        assert!(!result.valid);
        assert!(result
            .errors
            .iter()
            .any(|e| e == "span_excerpt_mismatch:page-1"));
    }

    #[test]
    fn topic_link_fuzzy_repairs_near_miss() {
        let resolver = DocumentEditResolver::load_default().unwrap();
        let mut request = topic_request();
        request.cited_spans.get_mut("page-1").unwrap().excerpt =
            EXCERPT.replace("sentence", "sentance");
        let result = resolver.validate_edit(&request);
        assert!(result.valid, "{:?}", result.errors);
        let edge = result
            .proposed_mutations
            .iter()
            .find(|m| m["operation"] == "add_edge")
            .expect("edge emitted");
        assert_eq!(edge["span"]["repair_method"], "fuzzy");
        assert_eq!(edge["span"]["excerpt"], EXCERPT);
        assert_eq!(edge["span"]["start_char"], START);
    }

    #[test]
    fn topic_link_missing_source_text() {
        let resolver = DocumentEditResolver::load_default().unwrap();
        let mut request = topic_request();
        request.source_texts.clear();
        let result = resolver.validate_edit(&request);
        assert!(!result.valid);
        assert!(result
            .errors
            .iter()
            .any(|e| e == "span_source_text_missing:page-1"));
    }

    #[test]
    fn contradiction_requires_two_targets() {
        let resolver = DocumentEditResolver::load_default().unwrap();
        let mut request = topic_request();
        request.operation = "assert_contradiction".to_owned();
        request.claim_node_id = Some("claim-1".to_owned());
        request.topic_node_id = None;
        request.topic = None;
        let result = resolver.validate_edit(&request);
        assert!(!result.valid);
        assert!(result
            .errors
            .iter()
            .any(|e| e == "contradiction_requires_at_least_two_targets"));
    }

    #[test]
    fn supports_emits_claim_node_and_edge() {
        let resolver = DocumentEditResolver::load_default().unwrap();
        let mut request = topic_request();
        request.operation = "assert_supports".to_owned();
        request.claim_node_id = Some("claim-1".to_owned());
        request.topic_node_id = None;
        request.topic = None;
        let result = resolver.validate_edit(&request);
        assert!(result.valid, "{:?}", result.errors);
        let node = result
            .proposed_mutations
            .iter()
            .find(|m| m["operation"] == "add_node")
            .expect("claim node emitted");
        assert_eq!(node["node_class"], "analytic_claim");
        assert_eq!(node["node"]["claim_type"], "support");
        let edge = result
            .proposed_mutations
            .iter()
            .find(|m| m["operation"] == "add_edge")
            .expect("edge emitted");
        assert_eq!(edge["relation"], "supports");
        assert_eq!(edge["source_role"], "analytic_claim");
    }

    #[test]
    fn legacy_link_next_page_orders_pages() {
        let resolver = DocumentEditResolver::load_default().unwrap();
        let mut page_number_map = BTreeMap::new();
        page_number_map.insert("page-3".to_owned(), 3);
        page_number_map.insert("page-1".to_owned(), 1);
        page_number_map.insert("page-2".to_owned(), 2);
        let request = DocumentEditRequest {
            workspace_id: "ws-test".to_owned(),
            operation: "link_next_page".to_owned(),
            page_node_ids: vec![
                "page-3".to_owned(),
                "page-1".to_owned(),
                "page-2".to_owned(),
            ],
            page_number_map,
            ..Default::default()
        };
        let result = resolver.validate_edit(&request);
        assert!(result.valid, "{:?}", result.errors);
        assert_eq!(result.proposed_mutations.len(), 2);
        assert_eq!(result.proposed_mutations[0]["source_id"], "page-1");
        assert_eq!(result.proposed_mutations[1]["source_id"], "page-2");
    }

    #[test]
    fn mark_same_document_emits_append_only_group() {
        let resolver = DocumentEditResolver::load_default().unwrap();
        let request = DocumentEditRequest {
            workspace_id: "ws-test".to_owned(),
            operation: "mark_same_document".to_owned(),
            document_id: Some("doc-a".to_owned()),
            page_node_ids: vec!["page-1".to_owned(), "page-2".to_owned()],
            source_cluster_id: Some("cluster-a".to_owned()),
            ..Default::default()
        };
        let result = resolver.validate_edit(&request);
        assert!(result.valid, "{:?}", result.errors);
        let node = result
            .proposed_mutations
            .iter()
            .find(|m| m["operation"] == "add_node")
            .expect("group node emitted");
        assert_eq!(node["node_class"], "document_group");
        assert_eq!(node["node"]["source_cluster_id"], "cluster-a");
        let edges: Vec<&Value> = result
            .proposed_mutations
            .iter()
            .filter(|m| m["operation"] == "add_edge")
            .collect();
        assert_eq!(edges.len(), 2);
        assert!(edges
            .iter()
            .all(|edge| edge["relation"] == "member_of_document"));
        assert!(edges.iter().all(|edge| edge["edge_id"].is_string()));
    }

    #[test]
    fn mark_same_document_requires_apply_document_id() {
        let resolver = DocumentEditResolver::load_default().unwrap();
        let request = DocumentEditRequest {
            workspace_id: "ws-test".to_owned(),
            operation: "mark_same_document".to_owned(),
            page_node_ids: vec!["page-1".to_owned()],
            source_cluster_id: Some("cluster-a".to_owned()),
            ..Default::default()
        };
        let result = resolver.validate_edit(&request);
        assert!(!result.valid);
        assert!(result
            .errors
            .iter()
            .any(|error| error == "document_id_required_for_apply"));
    }

    #[test]
    fn split_document_uses_append_only_group() {
        let resolver = DocumentEditResolver::load_default().unwrap();
        let request = DocumentEditRequest {
            workspace_id: "ws-test".to_owned(),
            operation: "split_document".to_owned(),
            document_id: Some("doc-a".to_owned()),
            page_node_ids: vec!["page-1".to_owned()],
            ..Default::default()
        };
        let result = resolver.validate_edit(&request);
        assert!(result.valid, "{:?}", result.errors);
        assert!(result
            .proposed_mutations
            .iter()
            .any(|mutation| mutation["operation"] == "add_node"
                && mutation["node_class"] == "document_group"));
        assert!(!result
            .proposed_mutations
            .iter()
            .any(|mutation| mutation["operation"] == "clear_source_cluster_id"));
    }

    #[test]
    fn legacy_digest_is_stable_without_topology_ids() {
        let baseline = compute_document_edit_digest(
            "ws-1",
            "mark_same_document",
            Some("doc-a"),
            &["n1".to_owned()],
            Some("c-1"),
            1,
            None,
            None,
            None,
            None,
            None,
        );
        assert!(baseline.starts_with("sha256:"));
        let unchanged = compute_document_edit_digest(
            "ws-1",
            "mark_same_document",
            Some("doc-a"),
            &["n1".to_owned()],
            Some("c-1"),
            1,
            None,
            None,
            None,
            None,
            None,
        );
        assert_eq!(baseline, unchanged);
    }

    #[test]
    fn cross_language_digest_constant_matches_python() {
        // Frozen constant shared with
        // tests/unit/test_document_edit.py::TestDocumentEditMixinSpanForwarding::test_cross_language_digest_constant.
        let digest = compute_document_edit_digest(
            "ws-1",
            "mark_same_document",
            Some("doc-a"),
            &["n1".to_owned()],
            Some("c-1"),
            1,
            None,
            None,
            None,
            None,
            None,
        );
        assert_eq!(
            digest,
            "sha256:c4f8bdcbf83c74173190e566da08d0e2ae4f737d56ae58aff0a4e799262ec36f"
        );
    }

    #[test]
    fn store_round_trip_is_corrupt_tolerant() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = DocumentEditStore::new(dir.path());
        let proposal = DocumentEditProposal {
            workspace_id: "ws-test".to_owned(),
            operation: "mark_same_document".to_owned(),
            document_id: Some("doc-abc".to_owned()),
            page_node_ids: vec!["node-1".to_owned()],
            source_cluster_id: Some("cluster-123".to_owned()),
            valid: true,
            errors: Vec::new(),
            proposed_mutations: Vec::new(),
            digest: "sha256:abc".to_owned(),
            updated_at_ms: 1,
            target_node_id: None,
            replacement_node_id: None,
            reason: None,
        };
        store.write(&proposal).expect("write");
        let read_back = store.read("ws-test").expect("read");
        assert!(read_back.contains_key("mark_same_document:doc-abc"));
        store.clear("ws-test").expect("clear");
        assert!(store.read("ws-test").is_none());
    }

    // --- Frozen batch: configurable + composable ontology selection.
    // Mirrors tests/unit/test_ontology_config.py (Python side).

    const STRATUM_PACKAGE_JSON: &str = r#"{"version":1,"name":"building_strata_mini","description":"Test-only mini package proving ontology composability","content_digest":"b477b67ed50bbc1bcfda8e6b3434ea081f6c956a6fac69c3d2451681bf676298","classes":[{"name":"stratum","description":"A building stratum layer","required_fields":["node_id","stratum_name"],"optional_fields":["depth_m"]}],"relations":[{"name":"overlies","description":"A stratum lies above another stratum","source_role":"src","target_role":"tgt"}],"edge_shapes":[{"relation":"overlies","allowed_source_roles":["stratum"],"allowed_target_roles":["stratum"]}]}"#;

    fn stratum_package() -> OntologyPackage {
        package_from_json_str(STRATUM_PACKAGE_JSON, "<test-stratum>")
            .expect("stratum fixture digest verifies")
    }

    fn bundled_package() -> OntologyPackage {
        DocumentEditResolver::load_default()
            .expect("bundled digest verifies")
            .package
    }

    #[test]
    fn compose_packages_merges_two_packages() {
        // Mirrors Python test_composition_merges_classes_relations_edge_shapes.
        let composed = compose_packages(&[bundled_package(), stratum_package()]).expect("compose");
        assert!(composed.verify_digest());
        let class_names: Vec<&str> = composed.classes.iter().map(|c| c.name.as_str()).collect();
        assert!(class_names.contains(&"source_document"));
        assert!(class_names.contains(&"stratum"));
        let relation_names: Vec<&str> =
            composed.relations.iter().map(|r| r.name.as_str()).collect();
        assert!(relation_names.contains(&"next_page"));
        assert!(relation_names.contains(&"overlies"));
        let shape_relations: Vec<&str> = composed
            .edge_shapes
            .iter()
            .map(|e| e.relation.as_str())
            .collect();
        assert!(shape_relations.contains(&"next_page"));
        assert!(shape_relations.contains(&"overlies"));
        assert!(composed.name.contains("building_strata_mini"));
        assert!(composed.name.contains("page_document_assembler"));
    }

    #[test]
    fn compose_packages_conflict_errors() {
        // Mirrors Python test_composition_conflict_raises.
        let bundled = bundled_package();
        let conflicting_class = OntologyPackage {
            version: 1,
            name: "conflicting".to_owned(),
            description: String::new(),
            classes: vec![OntologyClassDescriptor {
                name: "source_document".to_owned(),
                description: "different shape".to_owned(),
                required_fields: vec!["node_id".to_owned()],
                optional_fields: Vec::new(),
            }],
            relations: Vec::new(),
            edge_shapes: Vec::new(),
            content_digest: String::new(),
            endpoint_resolution: None,
        };
        assert_eq!(
            compose_packages(&[bundled.clone(), conflicting_class])
                .unwrap_err()
                .to_string(),
            "ontology_composition_conflict:class:source_document"
        );

        let conflicting_relation = OntologyPackage {
            version: 1,
            name: "conflicting_relation".to_owned(),
            description: String::new(),
            classes: Vec::new(),
            relations: vec![OntologyRelationDescriptor {
                name: "next_page".to_owned(),
                description: "different roles".to_owned(),
                source_role: "tgt".to_owned(),
                target_role: "src".to_owned(),
            }],
            edge_shapes: Vec::new(),
            content_digest: String::new(),
            endpoint_resolution: None,
        };
        assert_eq!(
            compose_packages(&[bundled.clone(), conflicting_relation])
                .unwrap_err()
                .to_string(),
            "ontology_composition_conflict:relation:next_page"
        );

        let conflicting_shape = OntologyPackage {
            version: 1,
            name: "conflicting_shape".to_owned(),
            description: String::new(),
            classes: Vec::new(),
            relations: Vec::new(),
            edge_shapes: vec![OntologyEdgeShapeDescriptor {
                relation: "next_page".to_owned(),
                allowed_source_roles: vec!["topic_node".to_owned()],
                allowed_target_roles: vec!["src".to_owned()],
                max_source_endpoints: 1,
                max_target_endpoints: 1,
            }],
            content_digest: String::new(),
            endpoint_resolution: None,
        };
        assert_eq!(
            compose_packages(&[bundled, conflicting_shape])
                .unwrap_err()
                .to_string(),
            "ontology_composition_conflict:edge_shape:next_page"
        );
    }

    #[test]
    fn compose_packages_deduplicates_identical_definitions() {
        // Mirrors Python test_composition_deduplicates_identical_definitions.
        let bundled = bundled_package();
        let composed = compose_packages(&[bundled.clone(), bundled.clone()]).expect("dedupe");
        assert_eq!(composed.classes.len(), bundled.classes.len());
        assert_eq!(composed.relations.len(), bundled.relations.len());
        assert_eq!(composed.edge_shapes.len(), bundled.edge_shapes.len());
        assert_eq!(composed.name, bundled.name);
    }

    #[test]
    fn compose_packages_empty_errors() {
        // Mirrors Python compose_ontology_packages empty-input ValueError.
        assert_eq!(
            compose_packages(&[]).unwrap_err().to_string(),
            "ontology_composition_requires_at_least_one_package"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[serial_test::serial]
    fn load_with_selection_explicit_path_wins() {
        // Mirrors Python test_explicit_package_path_wins_over_config_and_env:
        // both decoys point at missing files, so any wrong priority errors.
        let dir = tempfile::tempdir().expect("tempdir");
        let stratum_path = dir.path().join("stratum.json");
        fs::write(&stratum_path, STRATUM_PACKAGE_JSON).expect("write");
        let ontology_dir = dir.path().join("ontology");
        fs::create_dir_all(&ontology_dir).expect("mkdir");
        fs::write(
            ontology_dir.join("ws-demo.json"),
            r#"{"packages": ["missing-decoy.json"]}"#,
        )
        .expect("write config");
        std::env::set_var(ONTOLOGY_PATHS_ENV_VAR, dir.path().join("missing-env.json"));
        let resolver = DocumentEditResolver::load_with_selection(
            Some("ws-demo"),
            Some(dir.path()),
            Some(&stratum_path),
        )
        .expect("explicit path wins over config and env");
        assert_eq!(resolver.package.name, "building_strata_mini");
        std::env::remove_var(ONTOLOGY_PATHS_ENV_VAR);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn load_with_selection_workspace_config_selected() {
        // Mirrors Python test_per_workspace_config_selected_from_data_dir.
        let dir = tempfile::tempdir().expect("tempdir");
        let ontology_dir = dir.path().join("ontology");
        fs::create_dir_all(&ontology_dir).expect("mkdir");
        fs::write(ontology_dir.join("stratum.json"), STRATUM_PACKAGE_JSON).expect("write");
        fs::write(
            ontology_dir.join("ws-demo.json"),
            r#"{"packages": ["stratum.json"]}"#,
        )
        .expect("write config");
        let resolver =
            DocumentEditResolver::load_with_selection(Some("ws-demo"), Some(dir.path()), None)
                .expect("workspace config selected");
        assert_eq!(resolver.package.name, "building_strata_mini");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[serial_test::serial]
    fn load_with_selection_env_paths_compose() {
        // Mirrors Python test_env_paths_compose_multiple_packages.
        let dir = tempfile::tempdir().expect("tempdir");
        let bundled_path = dir.path().join("bundled.json");
        fs::write(&bundled_path, ONTOLOGY_PACKAGE_JSON).expect("write");
        let stratum_path = dir.path().join("stratum.json");
        fs::write(&stratum_path, STRATUM_PACKAGE_JSON).expect("write");
        let separator = if cfg!(windows) { ";" } else { ":" };
        std::env::set_var(
            ONTOLOGY_PATHS_ENV_VAR,
            format!(
                "{}{separator}{}",
                bundled_path.display(),
                stratum_path.display()
            ),
        );
        let resolver =
            DocumentEditResolver::load_with_selection(Some("ws-demo"), Some(dir.path()), None)
                .expect("env paths compose");
        std::env::remove_var(ONTOLOGY_PATHS_ENV_VAR);
        assert!(resolver.package.verify_digest());
        let class_names: Vec<&str> = resolver
            .package
            .classes
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert!(class_names.contains(&"source_document"));
        assert!(class_names.contains(&"stratum"));
        assert!(resolver.package.name.contains("building_strata_mini"));
        assert!(resolver.package.name.contains("page_document_assembler"));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn load_with_selection_missing_package_errors() {
        // Mirrors Python test_missing_package_file_raises.
        let dir = tempfile::tempdir().expect("tempdir");
        let selection_path = dir.path().join("selection.json");
        fs::write(&selection_path, r#"{"packages": ["does_not_exist.json"]}"#).expect("write");
        let error = DocumentEditResolver::load_with_selection(None, None, Some(&selection_path))
            .expect_err("missing package errors");
        assert!(matches!(error, OntologyLoadError::Missing { .. }));
        assert!(error.to_string().starts_with("ontology_package_missing:"));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn load_with_selection_digest_mismatch_errors() {
        // Mirrors Python test_digest_mismatch_raises.
        let dir = tempfile::tempdir().expect("tempdir");
        let tampered = STRATUM_PACKAGE_JSON.replace(
            "b477b67ed50bbc1bcfda8e6b3434ea081f6c956a6fac69c3d2451681bf676298",
            &"0".repeat(64),
        );
        let path = dir.path().join("stratum.json");
        fs::write(&path, tampered).expect("write");
        let error = DocumentEditResolver::load_with_selection(None, None, Some(&path))
            .expect_err("digest mismatch errors");
        assert!(matches!(error, OntologyLoadError::DigestMismatch { .. }));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[serial_test::serial]
    fn load_with_selection_default_when_nothing_configured() {
        // Mirrors Python test_default_selection_loads_bundled_package.
        std::env::remove_var(ONTOLOGY_PATHS_ENV_VAR);
        let dir = tempfile::tempdir().expect("tempdir");
        let resolver =
            DocumentEditResolver::load_with_selection(Some("ws-absent"), Some(dir.path()), None)
                .expect("bundled default loads");
        assert_eq!(resolver.package.name, "page_document_assembler");
        assert!(resolver.package.verify_digest());
    }
}
