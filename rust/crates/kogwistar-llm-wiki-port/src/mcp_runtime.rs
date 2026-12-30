use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::cli_runtime::{CliRuntimeError, InMemoryCliRuntime};
use crate::configuration::auth::configured_workspace_acl;
use crate::configuration::identity::LlmWikiIdentity;
use crate::curation_guideline::{
    build_curation_guideline, CurationGuideline, CurationGuidelineStore, OrientationHints,
};
use crate::document_edit::{
    compute_document_edit_digest, parse_document_edit_request, DocumentEditProposal,
    DocumentEditResolver, DocumentEditStore,
};
use crate::llm_client::LlmClient;
use crate::mcp_server::{McpCallContext, McpGateway, McpServerError};
use crate::models::{IngestPipelineRequest, JsonObject, ProvenancePolicy};
use crate::multimodal_projection::{
    embed_pending, FakeMultimodalEncoder, InMemoryMultimodalProjectionStore, MultimodalEncoder,
    MultimodalSourceUnit, SourceModality,
};
use crate::node_history::{
    build_knowledge_diff_payload, build_node_history_payload, parse_as_of_ms,
};
use crate::personal_write::{authorize_personal_write_target, personal_write_payload};
use crate::project_memory::{MemoryService, MemoryServiceConfig};

const READ_TOOLS: &[&str] = &[
    "query",
    "search",
    "source",
    "status",
    "hypergraph_search",
    "history",
    "node_history",
    "knowledge_diff",
    "memory_recall",
    "memory_review",
    "multimodal_search",
    "multimodal_status",
    "personal_write",
];

const WRITE_TOOLS: &[&str] = &[
    "ingest",
    "reingest",
    "maintain",
    "propose",
    "confirm",
    "memory_capture",
    "multimodal_capture",
    "multimodal_index",
    "curation_guideline",
    "document_edit",
];

pub fn tool_scope(name: &str) -> &'static str {
    if READ_TOOLS.contains(&name) {
        "read"
    } else if WRITE_TOOLS.contains(&name) {
        "write"
    } else {
        "none"
    }
}

fn opt_str(arguments: &Value, name: &str) -> Option<String> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn validate_agent_source_uri(source_uri: &str) -> Result<(), McpServerError> {
    let value = source_uri.trim();
    let bytes = value.as_bytes();
    if value.is_empty()
        || bytes.contains(&92)
        || (bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic())
    {
        return Err(McpServerError::Gateway(
            "local filesystem source_uri values are not accepted".to_owned(),
        ));
    }
    let parsed = reqwest::Url::parse(value).map_err(|_| {
        McpServerError::Gateway(
            "local filesystem and executable source_uri schemes are not accepted".to_owned(),
        )
    })?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if matches!(scheme.as_str(), "file" | "data" | "javascript") {
        return Err(McpServerError::Gateway(
            "local filesystem and executable source_uri schemes are not accepted".to_owned(),
        ));
    }
    if matches!(scheme.as_str(), "http" | "https")
        && (parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.fragment().is_some())
    {
        return Err(McpServerError::Gateway(
            "source_uri must be a credential-free http(s) URL".to_owned(),
        ));
    }
    Ok(())
}

fn ingest_request(arguments: &Value) -> Result<IngestPipelineRequest, McpServerError> {
    let workspace_id = req_str(arguments, "workspace_id")?;
    let source_uri = req_str(arguments, "source_uri")?;
    validate_agent_source_uri(&source_uri)?;
    let raw_text = opt_str(arguments, "raw_text").unwrap_or_default();
    let title = opt_str(arguments, "title").unwrap_or_default();
    let provenance = to_json_object(arguments.get("provenance").unwrap_or(&Value::Null));
    Ok(IngestPipelineRequest {
        workspace_id,
        source_uri,
        title,
        raw_text,
        source_format: "text".to_owned(),
        operation_mode: "parse_first".to_owned(),
        parser_mode: "heuristic".to_owned(),
        parser_lane: "page_index".to_owned(),
        promotion_mode: "sync".to_owned(),
        auto_accept_threshold: 0.85,
        llm_provider: opt_str(arguments, "llm_provider"),
        llm_model: opt_str(arguments, "llm_model"),
        provenance_policy: ProvenancePolicy::Optional,
        provenance,
        parse_limits: BTreeMap::new(),
    })
}

fn req_str(arguments: &Value, name: &str) -> Result<String, McpServerError> {
    opt_str(arguments, name)
        .ok_or_else(|| McpServerError::Gateway(format!("missing required argument: {name}")))
}

fn opt_bool(arguments: &Value, name: &str) -> bool {
    arguments
        .get(name)
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Mirror Python ``_hint_words`` in
/// ``src/kogwistar_llm_wiki/agent/curation_tools.py``: null/absent degrades to
/// an empty list; anything that is not a list of strings is rejected with the
/// Python error wording.
fn hint_words(value: Option<&Value>, field: &str) -> Result<Vec<String>, McpServerError> {
    let invalid = || {
        McpServerError::Gateway(format!(
            "curation_guideline {field} must be a list of strings"
        ))
    };
    match value {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().map(str::to_owned).ok_or_else(invalid))
            .collect(),
        Some(_) => Err(invalid()),
    }
}

/// Render the Python ``model_dump(mode="json")`` payload shape for a
/// guideline (mirrors ``_guideline_payload`` in
/// ``src/kogwistar_llm_wiki/agent/curation_tools.py``): every field key is
/// present, nulls included. Serde's own serialization omits null optional
/// keys, so the MCP response value is assembled explicitly to keep the
/// Python-visible payload shape identical.
fn guideline_payload(guideline: &CurationGuideline) -> Value {
    let mut payload = Map::new();
    payload.insert("version".to_owned(), json!(guideline.version));
    payload.insert(
        "workspace_id".to_owned(),
        Value::String(guideline.workspace_id.clone()),
    );
    payload.insert(
        "guideline".to_owned(),
        Value::String(guideline.guideline.clone()),
    );
    payload.insert(
        "extraction_guideline".to_owned(),
        guideline
            .extraction_guideline
            .as_deref()
            .map_or(Value::Null, |text| Value::String(text.to_owned())),
    );
    payload.insert(
        "curation_guideline".to_owned(),
        guideline
            .curation_guideline
            .as_deref()
            .map_or(Value::Null, |text| Value::String(text.to_owned())),
    );
    payload.insert(
        "orientation_hints".to_owned(),
        match guideline.orientation_hints.as_ref() {
            Some(hints) => json!({
                "salience": hints
                    .salience
                    .iter()
                    .map(|item| Value::String(item.clone()))
                    .collect::<Vec<Value>>(),
                "demote": hints
                    .demote
                    .iter()
                    .map(|item| Value::String(item.clone()))
                    .collect::<Vec<Value>>(),
            }),
            None => Value::Null,
        },
    );
    payload.insert(
        "guideline_digest".to_owned(),
        Value::String(guideline.guideline_digest.clone()),
    );
    payload.insert("updated_at_ms".to_owned(), json!(guideline.updated_at_ms));
    Value::Object(payload)
}

/// Current wall-clock time in milliseconds (mirrors Python
/// ``build_curation_guideline``'s ``int(time.time() * 1000)`` default).
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as i64)
}

fn opt_usize(arguments: &Value, name: &str) -> Option<usize> {
    arguments
        .get(name)
        .and_then(Value::as_u64)
        .map(|value| value as usize)
}

fn modality_from_str(value: &str) -> SourceModality {
    match value {
        "image" => SourceModality::Image,
        "audio" => SourceModality::Audio,
        "video" => SourceModality::Video,
        "webpage" => SourceModality::Webpage,
        _ => SourceModality::Text,
    }
}

fn opt_str_from_obj(obj: &Map<String, Value>, name: &str) -> Option<String> {
    obj.get(name).and_then(Value::as_str).map(str::to_owned)
}

fn to_json_object(value: &Value) -> Option<BTreeMap<String, Value>> {
    value.as_object().map(|map| {
        map.iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    })
}

fn multimodal_source_key(workspace_id: &str, source_id: &str, source_revision_id: &str) -> String {
    format!("{workspace_id}\u{1f}{source_id}\u{1f}{source_revision_id}")
}

fn validate_multimodal_unit(
    unit: &MultimodalSourceUnit,
    source_map: &JsonObject,
) -> Result<(), String> {
    for (key, actual) in [
        ("workspace_id", unit.workspace_id.as_str()),
        ("source_id", unit.source_id.as_deref().unwrap_or("")),
        (
            "source_revision_id",
            unit.source_revision_id.as_deref().unwrap_or(""),
        ),
    ] {
        if source_map.get(key).and_then(Value::as_str) != Some(actual) {
            return Err(format!("authoritative source map mismatch: {key}"));
        }
    }
    let namespace = unit
        .source_namespace
        .as_deref()
        .unwrap_or(&unit.workspace_id);
    let namespace_authorized = source_map.get("source_namespace").and_then(Value::as_str)
        == Some(namespace)
        || source_map
            .get("authorized_namespaces")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|item| item == namespace)
            });
    if !namespace_authorized {
        return Err("source namespace is not authorized for this workspace".to_owned());
    }
    if unit.modality == SourceModality::Text {
        let raw_text = source_map
            .get("raw_text")
            .and_then(Value::as_str)
            .ok_or_else(|| "text projection requires source map text".to_owned())?;
        let locator = unit
            .locator
            .as_ref()
            .ok_or_else(|| "text projection requires a bounded source map span".to_owned())?;
        let start = locator
            .get("start_char")
            .and_then(Value::as_u64)
            .ok_or_else(|| "invalid text range".to_owned())? as usize;
        let end = locator
            .get("end_char")
            .and_then(Value::as_u64)
            .ok_or_else(|| "invalid text range".to_owned())? as usize;
        if start > end
            || end > raw_text.chars().count()
            || unit.text.as_deref()
                != Some(
                    raw_text
                        .chars()
                        .skip(start)
                        .take(end - start)
                        .collect::<String>()
                        .as_str(),
                )
        {
            return Err("multimodal text does not match the source map span".to_owned());
        }
        let expected_digest = source_map
            .get("source_digest")
            .and_then(Value::as_str)
            .unwrap_or("");
        if expected_digest != format!("{:x}", Sha256::digest(raw_text.as_bytes())) {
            return Err("multimodal source digest does not match the source map".to_owned());
        }
    }
    let expected_ref = source_map
        .get("content_ref")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !expected_ref.is_empty() && unit.content_ref.as_deref() != Some(expected_ref) {
        return Err("multimodal asset reference does not match the source map".to_owned());
    }
    if unit.modality != SourceModality::Text {
        let expected_hash = source_map
            .get("asset_sha256")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        if expected_hash.is_empty()
            || unit.asset_sha256.as_deref().unwrap_or("").to_lowercase() != expected_hash
        {
            return Err("multimodal asset digest does not match the source map".to_owned());
        }
    }
    Ok(())
}

#[derive(Debug, Default)]
pub struct InMemoryMcpGateway {
    runtime: Arc<Mutex<InMemoryCliRuntime>>,
    memory: Mutex<MemoryService>,
    multimodal: Mutex<InMemoryMultimodalProjectionStore>,
    multimodal_source_maps: Mutex<BTreeMap<String, JsonObject>>,
    auth_required: bool,
    identity: Mutex<Option<crate::configuration::identity::LlmWikiIdentity>>,
    store_path: Option<PathBuf>,
    /// Workspace curation guideline store (mirrors the Python gateway's
    /// ``curation_guideline_store`` attribute consumed by
    /// ``AgentCurationToolsMixin.curation_guideline``); ``None`` makes the
    /// ``curation_guideline`` tool fail closed.
    curation_store: Option<Arc<CurationGuidelineStore>>,
    /// Per-workspace document edit proposal store (mirrors the Python
    /// gateway's ``document_edit_store`` attribute consumed by
    /// ``AgentDocumentEditToolsMixin.document_edit``); ``None`` makes the
    /// ``document_edit`` tool fail closed with ``no_workspace_ontology``.
    document_edit_store: Option<Arc<DocumentEditStore>>,
    /// Workspace ontology resolver (mirrors the Python gateway's
    /// ``ontology_resolver`` attribute); ``None`` makes ``document_edit``
    /// fail closed with ``no_workspace_ontology``.
    document_edit_resolver: Option<Arc<DocumentEditResolver>>,
    /// Test/runtime seam for the core event log. This port has no native graph
    /// engine, so callers inject the same JSON envelope shapes returned by the
    /// Python workspace event collector helper.
    node_events: Mutex<BTreeMap<String, Vec<Value>>>,
    llm_client: Option<Arc<dyn LlmClient>>,
    personal_nodes: Mutex<BTreeMap<String, Value>>,
}

impl InMemoryMcpGateway {
    pub fn new(runtime: InMemoryCliRuntime) -> Self {
        Self {
            runtime: Arc::new(Mutex::new(runtime)),
            memory: Mutex::new(MemoryService::new(
                MemoryServiceConfig::from_env_or_defaults(Some(true)),
            )),
            multimodal: Mutex::new(InMemoryMultimodalProjectionStore::default()),
            multimodal_source_maps: Mutex::new(BTreeMap::new()),
            auth_required: false,
            identity: Mutex::new(None),
            store_path: None,
            curation_store: None,
            document_edit_store: None,
            document_edit_resolver: None,
            node_events: Mutex::new(BTreeMap::new()),
            llm_client: None,
            personal_nodes: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn persistent(path: &Path) -> Result<Self, CliRuntimeError> {
        let runtime = if path.exists() {
            InMemoryCliRuntime::load_from_path(
                path.to_str()
                    .ok_or_else(|| CliRuntimeError::Io("invalid store path".to_owned()))?,
            )?
        } else {
            InMemoryCliRuntime::default()
        };
        Ok(Self {
            store_path: Some(path.to_path_buf()),
            ..Self::new(runtime)
        })
    }

    pub fn with_auth(mut self, required: bool) -> Self {
        self.auth_required = required;
        self
    }

    /// Attach the workspace curation guideline store (mirrors the Python
    /// gateway wiring of ``AgentCurationToolsMixin.curation_guideline_store``).
    /// Without a store the ``curation_guideline`` tool fails closed, exactly
    /// as the Python tool does.
    pub fn with_curation_store(mut self, store: CurationGuidelineStore) -> Self {
        self.curation_store = Some(Arc::new(store));
        self
    }

    /// Attach the per-workspace document edit store (mirrors the Python
    /// gateway wiring of ``AgentDocumentEditToolsMixin.document_edit_store``).
    /// Without a store the ``document_edit`` tool fails closed, exactly as
    /// the Python tool does.
    pub fn with_document_edit_store(mut self, store: DocumentEditStore) -> Self {
        self.document_edit_store = Some(Arc::new(store));
        self
    }

    /// Attach the workspace ontology resolver (mirrors the Python gateway
    /// wiring of ``AgentDocumentEditToolsMixin.ontology_resolver``). Without
    /// a resolver the ``document_edit`` tool fails closed.
    pub fn with_document_edit_resolver(mut self, resolver: DocumentEditResolver) -> Self {
        self.document_edit_resolver = Some(Arc::new(resolver));
        self
    }

    /// Attach an in-memory event-log slice (mirrors the Python read surface's
    /// dependency on ).
    pub fn with_node_events(self, workspace_id: &str, events: Vec<Value>) -> Self {
        self.node_events
            .lock()
            .expect("node event lock poisoned")
            .insert(workspace_id.to_owned(), events);
        self
    }

    pub fn with_identity(self, identity: crate::configuration::identity::LlmWikiIdentity) -> Self {
        *self.identity.lock().expect("identity lock") = Some(identity);
        self
    }

    pub fn shared_runtime(&self) -> Arc<Mutex<InMemoryCliRuntime>> {
        Arc::clone(&self.runtime)
    }

    pub fn register_multimodal_source_map(&self, payload: Value) -> Result<(), String> {
        let source_map =
            to_json_object(&payload).ok_or_else(|| "source map must be an object".to_owned())?;
        for key in ["workspace_id", "source_id", "source_revision_id"] {
            if source_map
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .is_empty()
            {
                return Err(format!("source map requires {key}"));
            }
        }
        let key = multimodal_source_key(
            source_map
                .get("workspace_id")
                .and_then(Value::as_str)
                .unwrap_or(""),
            source_map
                .get("source_id")
                .and_then(Value::as_str)
                .unwrap_or(""),
            source_map
                .get("source_revision_id")
                .and_then(Value::as_str)
                .unwrap_or(""),
        );
        self.multimodal_source_maps
            .lock()
            .expect("source map lock poisoned")
            .insert(key, source_map);
        Ok(())
    }

    fn has_multimodal_acl(&self, workspace_id: &str) -> bool {
        self.multimodal_source_maps
            .lock()
            .expect("source map lock poisoned")
            .values()
            .any(|source_map| {
                source_map.get("workspace_id").and_then(Value::as_str) == Some(workspace_id)
            })
    }

    pub fn new_with_llm_client(llm_client: Arc<dyn LlmClient>) -> InMemoryMcpGateway {
        InMemoryMcpGateway {
            runtime: Arc::new(Mutex::new(InMemoryCliRuntime::default())),
            memory: Mutex::new(MemoryService::new(
                MemoryServiceConfig::from_env_or_defaults(Some(true)),
            )),
            multimodal: Mutex::new(InMemoryMultimodalProjectionStore::default()),
            multimodal_source_maps: Mutex::new(BTreeMap::new()),
            auth_required: false,
            identity: Mutex::new(None),
            store_path: None,
            curation_store: None,
            document_edit_store: None,
            document_edit_resolver: None,
            node_events: Mutex::new(BTreeMap::new()),
            llm_client: Some(llm_client),
            personal_nodes: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn new_with_llm_client_and_runtime(
        llm_client: Arc<dyn LlmClient>,
        runtime: InMemoryCliRuntime,
    ) -> InMemoryMcpGateway {
        InMemoryMcpGateway {
            runtime: Arc::new(Mutex::new(runtime)),
            memory: Mutex::new(MemoryService::new(
                MemoryServiceConfig::from_env_or_defaults(Some(true)),
            )),
            multimodal: Mutex::new(InMemoryMultimodalProjectionStore::default()),
            multimodal_source_maps: Mutex::new(BTreeMap::new()),
            auth_required: false,
            identity: Mutex::new(None),
            store_path: None,
            curation_store: None,
            document_edit_store: None,
            document_edit_resolver: None,
            node_events: Mutex::new(BTreeMap::new()),
            llm_client: Some(llm_client),
            personal_nodes: Mutex::new(BTreeMap::new()),
        }
    }
}

impl InMemoryMcpGateway {
    /// Enforce per-tool scope against the current identity.
    /// Returns true when the request is authorized, false when denied.
    fn authorize_request(
        &self,
        workspace_id: &str,
        scope: &str,
        request_identity: Option<&LlmWikiIdentity>,
    ) -> Result<bool, String> {
        if scope == "none" {
            return Ok(true);
        }
        if !self.auth_required && request_identity.is_none() {
            return Ok(true);
        }
        let identity = self
            .identity
            .lock()
            .map_err(|error| format!("identity lock: {error}"))?;
        let identity_ref = request_identity.or(identity.as_ref());
        if identity_ref.is_none() {
            return Err("forbidden: authenticated identity is required".to_owned());
        }
        let acl = configured_workspace_acl().unwrap_or(Value::Object(serde_json::Map::new()));
        crate::configuration::identity::authorize(identity_ref, Some(workspace_id), scope, &acl)
            .map(|_| true)
            .map_err(|error| error.message)
    }
}

impl InMemoryMcpGateway {
    fn call_mcp_tool_impl(
        &self,
        name: &str,
        arguments: &Value,
        request_identity: Option<&LlmWikiIdentity>,
    ) -> Result<Value, McpServerError> {
        // Authorization gate: classify tool scope and enforce identity + workspace ACL.
        // The role tool policy runs first, mirroring Python
        // `agent/mcp_server.py::_dispatch` (authorize_tool before authorize).
        let scope = tool_scope(name);
        let workspace_id = arguments
            .get("workspace_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let stored_identity = self
            .identity
            .lock()
            .expect("identity lock poisoned")
            .clone();
        let identity_ref: Option<&LlmWikiIdentity> = request_identity.or(stored_identity.as_ref());
        crate::tool_policy::authorize_tool(identity_ref, name)
            .map_err(|error| McpServerError::Gateway(error.message))?;
        let pinned_arguments =
            crate::tool_policy::curated_only_lens_arguments(identity_ref, name, arguments);
        let arguments = &pinned_arguments;
        if scope != "none" {
            let auth = self
                .authorize_request(&workspace_id, scope, request_identity)
                .map_err(|error| McpServerError::Gateway(error.to_string()))?;
            if !auth {
                return Err(McpServerError::Gateway(format!(
                    "forbidden: scope '{scope}' required for tool '{name}'"
                )));
            }
        }
        let result = match name {
            "status" => {
                let workspace_id = arguments
                    .get("workspace_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim();
                let runtime = self.runtime.lock().expect("runtime lock poisoned");
                runtime
                    .report(workspace_id, "all", "summary", 20)
                    .map_err(|error| McpServerError::Gateway(error.to_string()))
            }
            "query" => {
                let runtime = self.runtime.lock().expect("runtime lock poisoned");
                let workspace_id = arguments
                    .get("workspace_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let query_text = arguments
                    .get("query_text")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let llm_mode = arguments
                    .get("llm_mode")
                    .and_then(Value::as_str)
                    .unwrap_or("deterministic");
                let search_result = runtime
                    .search(workspace_id, query_text)
                    .map_err(|error| McpServerError::Gateway(error.to_string()))?;
                let nodes = search_result
                    .get("nodes")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let session_id = arguments.get("session_id").unwrap_or(&Value::Null);

                if llm_mode != "deterministic" {
                    let llm_client = self.llm_client.as_ref().ok_or_else(|| {
                        McpServerError::Gateway(
                            "llm_mode requested but no LLM client configured".to_owned(),
                        )
                    })?;

                    let context: String = if nodes.is_empty() {
                        "No matching knowledge found in the workspace.".to_owned()
                    } else {
                        nodes
                            .iter()
                            .map(|node| {
                                let label = node.get("label").and_then(Value::as_str).unwrap_or("");
                                let summary =
                                    node.get("summary").and_then(Value::as_str).unwrap_or("");
                                format!("- {}: {}", label, summary)
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    };

                    let prompt = format!("Answer the question based on the following context.\n\nContext:\n{context}\n\nQuestion: {query_text}\n\nAnswer:");

                    let answer_text =
                        crate::llm_client::call_blocking(llm_client.as_ref(), &prompt).map_err(
                            |error| McpServerError::Gateway(format!("LLM call failed: {error}")),
                        )?;

                    Ok(json!({
                        "answer": {
                            "text": answer_text,
                            "workspace_id": workspace_id,
                        },
                        "session_id": session_id,
                        "llm_mode": llm_mode,
                    }))
                } else if nodes.is_empty() {
                    Ok(json!({
                        "answer": {
                            "text": "No matching knowledge yet.",
                            "workspace_id": workspace_id,
                        },
                        "session_id": session_id,
                    }))
                } else {
                    let first = &nodes[0];
                    let summary = first.get("summary").and_then(Value::as_str).unwrap_or("");
                    let doc_id = first.get("doc_id").cloned().unwrap_or(Value::Null);
                    Ok(json!({
                        "answer": {
                            "text": summary,
                            "workspace_id": workspace_id,
                            "doc_id": doc_id,
                        },
                        "session_id": session_id,
                    }))
                }
            }
            "search" => {
                let runtime = self.runtime.lock().expect("runtime lock poisoned");
                let workspace_id = arguments
                    .get("workspace_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                let query_text = arguments
                    .get("query_text")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let search_result = runtime
                    .search(&workspace_id, query_text)
                    .map_err(|error| McpServerError::Gateway(error.to_string()))?;
                let nodes = search_result
                    .get("nodes")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let hits: Vec<Value> = nodes
                    .iter()
                    .map(|node| {
                        json!({
                            "label": node.get("label").cloned().unwrap_or(Value::Null),
                            "summary": node.get("summary").cloned().unwrap_or(Value::Null),
                            "doc_id": node.get("doc_id").cloned().unwrap_or(Value::Null),
                        })
                    })
                    .collect();
                Ok(json!({
                    "command": "search",
                    "workspace_id": workspace_id,
                    "query_text": query_text,
                    "nodes": nodes,
                    "hits": hits,
                    "count": hits.len(),
                }))
            }
            "ingest" => {
                let request = ingest_request(arguments)?;
                let source_uri = request.source_uri.clone();
                let mut runtime = self.runtime.lock().expect("runtime lock poisoned");
                let document = runtime
                    .ingest(request)
                    .map_err(|error| McpServerError::Gateway(error.to_string()))?;
                Ok(json!({
                    "command": "ingest",
                    "workspace_id": arguments.get("workspace_id").unwrap_or(&Value::Null),
                    "source_uri": source_uri,
                    "source_document_id": document.source_unit.source_document_id,
                    "revision_id": document.source_unit.revision_id,
                    "status": "ingested",
                }))
            }
            "source" => {
                let workspace_id = req_str(arguments, "workspace_id")?;
                let runtime = self.runtime.lock().expect("runtime lock poisoned");
                runtime
                    .source(
                        &workspace_id,
                        &opt_str(arguments, "source_uri").unwrap_or_default(),
                        &opt_str(arguments, "source_document_id").unwrap_or_default(),
                    )
                    .map_err(|error| McpServerError::Gateway(error.to_string()))
            }
            "reingest" => {
                let request = ingest_request(arguments)?;
                let source_uri = request.source_uri.clone();
                let mut runtime = self.runtime.lock().expect("runtime lock poisoned");
                let document = runtime
                    .reingest(request)
                    .map_err(|error| McpServerError::Gateway(error.to_string()))?;
                Ok(json!({
                    "command": "reingest",
                    "workspace_id": arguments.get("workspace_id").unwrap_or(&Value::Null),
                    "source_uri": source_uri,
                    "source_document_id": document.source_unit.source_document_id,
                    "revision_id": document.source_unit.revision_id,
                    "status": "reingested",
                }))
            }
            "maintain" => {
                let workspace_id = req_str(arguments, "workspace_id")?;
                let topic = opt_str(arguments, "topic").unwrap_or_default();
                let objective = opt_str(arguments, "objective").unwrap_or_default();
                let max_rounds = opt_usize(arguments, "max_rounds");
                let mut runtime = self.runtime.lock().expect("runtime lock poisoned");
                let acl =
                    configured_workspace_acl().unwrap_or(Value::Object(serde_json::Map::new()));
                let job = runtime
                    .queue_maintenance(
                        &workspace_id,
                        &topic,
                        &objective,
                        max_rounds,
                        request_identity,
                        &acl,
                    )
                    .map_err(|error| McpServerError::Gateway(error.to_string()))?;
                Ok(json!({
                    "command": "maintain",
                    "workspace_id": workspace_id,
                    "topic": topic,
                    "objective": objective,
                    "max_rounds": max_rounds,
                    "status": "queued",
                    "job_ids": [job.get("job_id").cloned().unwrap_or(Value::Null)],
                    "budgets": {},
                    "skipped_source_document_ids": [],
                }))
            }
            "hypergraph_search" => {
                let workspace_id = req_str(arguments, "workspace_id")?;
                let query_text = opt_str(arguments, "query_text").unwrap_or_default();
                let runtime = self.runtime.lock().expect("runtime lock poisoned");
                let search = runtime
                    .search(&workspace_id, &query_text)
                    .map_err(|error| McpServerError::Gateway(error.to_string()))?;
                let hits = search
                    .get("nodes")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                Ok(json!({
                    "command": "hypergraph_search",
                    "workspace_id": workspace_id,
                    "query_text": query_text,
                    "hop_limit": opt_usize(arguments, "hop_limit"),
                    "max_nodes": opt_usize(arguments, "max_nodes"),
                    "max_edges": opt_usize(arguments, "max_edges"),
                    "max_hyperedges": opt_usize(arguments, "max_hyperedges"),
                    "hits": hits,
                    "count": hits.len(),
                }))
            }
            "history" => {
                let workspace_id = req_str(arguments, "workspace_id")?;
                let session_id = opt_str(arguments, "session_id");
                let limit = opt_usize(arguments, "limit").unwrap_or(50);
                let runtime = self.runtime.lock().expect("runtime lock poisoned");
                let mut result = runtime.history(&workspace_id, session_id.as_deref(), limit);
                if let Some(object) = result.as_object_mut() {
                    object.insert("command".to_owned(), Value::String("history".to_owned()));
                }
                Ok(result)
            }
            "memory_recall" => {
                let workspace_id = req_str(arguments, "workspace_id")?;
                let query_text = opt_str(arguments, "query_text").unwrap_or_default();
                let include_inferred = opt_bool(arguments, "include_inferred");
                let limit = opt_usize(arguments, "limit");
                let memory = self.memory.lock().expect("memory service lock poisoned");
                let result = memory
                    .recall(&workspace_id, &query_text, include_inferred, limit)
                    .map_err(|error| McpServerError::Gateway(error.to_string()))?;
                Ok(json!({
                    "command": "memory_recall",
                    "workspace_id": workspace_id,
                    "result": result,
                }))
            }
            "memory_capture" => {
                let records: Vec<_> = match arguments.get("records").and_then(Value::as_array) {
                    Some(array) => array.clone(),
                    None => match arguments.get("record") {
                        Some(record) => vec![record.clone()],
                        None => {
                            return Err(McpServerError::Gateway(
                                "memory_capture requires record or records".to_owned(),
                            ))
                        }
                    },
                };
                if records.is_empty() {
                    return Err(McpServerError::Gateway(
                        "memory_capture requires at least one record".to_owned(),
                    ));
                }
                let payload: Vec<_> = records.iter().filter_map(to_json_object).collect();
                if payload.len() != records.len() {
                    return Err(McpServerError::Gateway(
                        "memory_capture records must be objects".to_owned(),
                    ));
                }
                let mut memory = self.memory.lock().expect("memory service lock poisoned");
                let result = memory
                    .capture(payload)
                    .map_err(|error| McpServerError::Gateway(error.to_string()))?;
                Ok(json!({
                    "command": "memory_capture",
                    "workspace_id": arguments.get("workspace_id").unwrap_or(&Value::Null),
                    "captured": records.len(),
                    "result": result,
                }))
            }
            "memory_review" => {
                let workspace_id = req_str(arguments, "workspace_id")?;
                let kind = opt_str(arguments, "kind");
                let confidence = opt_str(arguments, "confidence");
                let lifecycle_status = opt_str(arguments, "lifecycle_status");
                let limit = opt_usize(arguments, "limit");
                let memory = self.memory.lock().expect("memory service lock poisoned");
                let result = memory
                    .review(
                        &workspace_id,
                        kind.as_deref(),
                        confidence.as_deref(),
                        lifecycle_status.as_deref(),
                        limit,
                    )
                    .map_err(|error| McpServerError::Gateway(error.to_string()))?;
                Ok(json!({
                    "command": "memory_review",
                    "workspace_id": workspace_id,
                    "result": result,
                }))
            }
            "multimodal_capture" => {
                let workspace_id = req_str(arguments, "workspace_id")?;
                let units = arguments
                    .get("units")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        McpServerError::Gateway(
                            "multimodal_capture units must be an array".to_owned(),
                        )
                    })?;
                if units.is_empty() || units.len() > 100 {
                    return Err(McpServerError::Gateway(
                        "multimodal_capture requires between 1 and 100 units".to_owned(),
                    ));
                }
                let source_maps = self
                    .multimodal_source_maps
                    .lock()
                    .expect("source map lock poisoned");
                let mut validated_units = Vec::new();
                for (index, item) in units.iter().enumerate() {
                    let obj = item.as_object().ok_or_else(|| {
                        McpServerError::Gateway("multimodal unit must be an object".to_owned())
                    })?;
                    if obj.contains_key("embedding_reference") {
                        return Err(McpServerError::Gateway(
                            "embedding_reference is host-generated and cannot be supplied"
                                .to_owned(),
                        ));
                    }
                    let unit_workspace = opt_str_from_obj(obj, "workspace_id").unwrap_or_default();
                    if unit_workspace != workspace_id {
                        return Err(McpServerError::Gateway(
                            "multimodal unit belongs to a different workspace".to_owned(),
                        ));
                    }
                    let source_id = opt_str_from_obj(obj, "source_id").unwrap_or_default();
                    let source_revision_id =
                        opt_str_from_obj(obj, "source_revision_id").unwrap_or_default();
                    if source_id.is_empty() || source_revision_id.is_empty() {
                        return Err(McpServerError::Gateway(
                            "multimodal unit requires source_id and source_revision_id".to_owned(),
                        ));
                    }
                    let key = multimodal_source_key(&workspace_id, &source_id, &source_revision_id);
                    let source_map = source_maps.get(&key).ok_or_else(|| {
                        McpServerError::Gateway(
                            "authoritative source map revision is unavailable".to_owned(),
                        )
                    })?;
                    let view_id =
                        opt_str_from_obj(obj, "view_id").unwrap_or_else(|| format!("unit-{index}"));
                    let modality = modality_from_str(
                        opt_str_from_obj(obj, "modality")
                            .as_deref()
                            .unwrap_or("text"),
                    );
                    let mut unit = MultimodalSourceUnit::new(&view_id, &workspace_id, modality);
                    unit.content_ref = opt_str_from_obj(obj, "content_ref");
                    unit.asset_sha256 = opt_str_from_obj(obj, "asset_sha256");
                    unit.text = opt_str_from_obj(obj, "text");
                    unit.source_id = Some(source_id);
                    unit.source_revision_id = Some(source_revision_id);
                    unit.source_namespace = opt_str_from_obj(obj, "source_namespace");
                    unit.locator = obj.get("locator").cloned();
                    unit.metadata = obj
                        .get("metadata")
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default();
                    validate_multimodal_unit(&unit, source_map).map_err(McpServerError::Gateway)?;
                    validated_units.push(unit);
                }
                drop(source_maps);
                let mut store = self
                    .multimodal
                    .lock()
                    .expect("multimodal store lock poisoned");
                let encoder = FakeMultimodalEncoder;
                let profile = encoder.profile();
                let mut captured = 0usize;
                for unit in validated_units {
                    let embeddings = encoder
                        .encode_documents(std::slice::from_ref(&unit), None)
                        .map_err(|error| {
                            McpServerError::Gateway(format!("multimodal encoding failed: {error}"))
                        })?;
                    let embedding = embeddings.into_iter().next().unwrap_or_default();
                    store
                        .upsert_embedding(&unit, embedding, profile)
                        .map_err(|error| {
                            McpServerError::Gateway(format!("multimodal upsert failed: {error}"))
                        })?;
                    captured += 1;
                }
                Ok(json!({
                    "command": "multimodal_capture",
                    "status": "captured",
                    "workspace_id": workspace_id,
                    "captured": captured,
                    "stage_counts": store.stage_counts(&workspace_id),
                }))
            }
            "multimodal_index" => {
                let workspace_id = req_str(arguments, "workspace_id")?;
                if !self.has_multimodal_acl(&workspace_id) {
                    return Err(McpServerError::Gateway(
                        "multimodal projection is not authorized".to_owned(),
                    ));
                }
                let batch_size = opt_usize(arguments, "batch_size");
                let mut store = self
                    .multimodal
                    .lock()
                    .expect("multimodal store lock poisoned");
                let store_ref: &mut InMemoryMultimodalProjectionStore = &mut store;
                let indexed = embed_pending(
                    store_ref,
                    &FakeMultimodalEncoder,
                    Some(&workspace_id),
                    batch_size,
                )
                .map_err(|error| {
                    McpServerError::Gateway(format!("multimodal index failed: {error}"))
                })?;
                Ok(json!({
                    "command": "multimodal_index",
                    "status": "indexed",
                    "workspace_id": workspace_id,
                    "indexed": indexed,
                    "embedded_count": indexed,
                    "stage_counts": store.stage_counts(&workspace_id),
                    "profile_fingerprint": FakeMultimodalEncoder.profile().fingerprint(),
                }))
            }
            "multimodal_search" => {
                let workspace_id = req_str(arguments, "workspace_id")?;
                let query_text = opt_str(arguments, "query_text").unwrap_or_default();
                let limit = opt_usize(arguments, "limit").unwrap_or(10);
                if !self.has_multimodal_acl(&workspace_id) {
                    return Ok(
                        json!({"status": "degraded", "workspace_id": workspace_id, "reason": "source_authorization_not_configured", "hits": []}),
                    );
                }
                let mut vector = [0.0f64, 0.0];
                if !query_text.is_empty() {
                    let sum: u64 = query_text
                        .bytes()
                        .fold(0u64, |acc, b| acc.wrapping_add(b as u64));
                    vector[0] = (sum % 97 + 1) as f64;
                    vector[1] = (query_text.len() % 97 + 1) as f64;
                }
                let store = self
                    .multimodal
                    .lock()
                    .expect("multimodal store lock poisoned");
                let hits = store.search(&vector, Some(&workspace_id), limit);
                Ok(json!({
                    "command": "multimodal_search",
                    "status": "ok",
                    "workspace_id": workspace_id,
                    "query_text": query_text,
                    "hits": hits
                        .iter()
                        .map(|hit| json!({"view_id": hit.view_id, "score": hit.score, "source_revision_id": hit.source_revision_id, "dereference_status": hit.dereference_status, "metadata": hit.metadata}))
                        .collect::<Vec<_>>(),
                    "timing_ms": {"query_embedding": 0, "vector_search": 0, "reference_resolution": 0},
                }))
            }
            "multimodal_status" => {
                let workspace_id = req_str(arguments, "workspace_id")?;
                if !self.has_multimodal_acl(&workspace_id) {
                    return Err(McpServerError::Gateway(
                        "multimodal projection is not authorized".to_owned(),
                    ));
                }
                let store = self
                    .multimodal
                    .lock()
                    .expect("multimodal store lock poisoned");
                let pending = store.pending_units(Some(&workspace_id)).len();
                Ok(json!({
                    "command": "multimodal_status",
                    "status": "ready",
                    "workspace_id": workspace_id,
                    "pending_units": pending,
                    "readiness": {"ready": true},
                    "profile": {"fingerprint": FakeMultimodalEncoder.profile().fingerprint(), "model": FakeMultimodalEncoder.profile().model, "dimension": FakeMultimodalEncoder.profile().dimension, "metric": FakeMultimodalEncoder.profile().metric.as_str()},
                    "stage_counts": store.stage_counts(&workspace_id),
                }))
            }
            "propose" => {
                let workspace_id = req_str(arguments, "workspace_id")?;
                let request = arguments.get("request").cloned().unwrap_or(Value::Null);
                let proposal = arguments.get("proposal").cloned().unwrap_or(Value::Null);
                let mut runtime = self.runtime.lock().expect("runtime lock poisoned");
                let interaction = runtime
                    .propose(&workspace_id, &request, &proposal)
                    .map_err(|error| McpServerError::Gateway(error.to_string()))?;
                Ok(json!({
                    "command": "propose",
                    "workspace_id": workspace_id,
                    "request": request,
                    "proposal": proposal,
                    "interaction_id": interaction.get("interaction_id").cloned().unwrap_or(Value::Null),
                    "status": "proposed",
                }))
            }
            "confirm" => {
                let workspace_id = req_str(arguments, "workspace_id")?;
                let interaction_id = req_str(arguments, "interaction_id")?;
                let confirmed = opt_bool(arguments, "confirmed");
                let mut runtime = self.runtime.lock().expect("runtime lock poisoned");
                let interaction = runtime
                    .confirm(&workspace_id, &interaction_id, confirmed)
                    .map_err(|error| McpServerError::Gateway(error.to_string()))?;
                Ok(json!({
                    "command": "confirm",
                    "workspace_id": workspace_id,
                    "interaction_id": interaction_id,
                    "confirmed": confirmed,
                    "status": interaction.get("status").cloned().unwrap_or(Value::Null),
                }))
            }
            // Mirrors Python AgentCurationToolsMixin.curation_guideline
            // (src/kogwistar_llm_wiki/agent/curation_tools.py): get/set/clear
            // over the workspace guideline store. The guideline stays advisory;
            // it is never used for validation or authorization.
            "curation_guideline" => {
                let store = self.curation_store.as_ref().ok_or_else(|| {
                    McpServerError::Gateway(
                        "curation_guideline requires a configured curation guideline store"
                            .to_owned(),
                    )
                })?;
                let requested_workspace = req_str(arguments, "workspace_id")?;
                let workspace_id = requested_workspace.trim();
                if workspace_id.is_empty() {
                    return Err(McpServerError::Gateway(
                        "curation_guideline requires workspace_id".to_owned(),
                    ));
                }
                let operation = opt_str(arguments, "operation")
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| "get".to_owned());
                let current = store.read(workspace_id);
                match operation.as_str() {
                    "get" => Ok(json!({
                        "operation": "get",
                        "workspace_id": workspace_id,
                        "present": current.is_some(),
                        "guideline": current.as_ref().map_or(Value::Null, guideline_payload),
                    })),
                    "clear" => {
                        let present_before = current.is_some();
                        store.clear(workspace_id).map_err(|error| {
                            McpServerError::Gateway(format!(
                                "curation_guideline clear failed: {error}"
                            ))
                        })?;
                        Ok(json!({
                            "operation": "clear",
                            "workspace_id": workspace_id,
                            "present_before": present_before,
                            "guideline": Value::Null,
                        }))
                    }
                    "set" => {
                        let guideline = match arguments.get("guideline") {
                            Some(Value::String(text)) => text.as_str(),
                            Some(Value::Null) | None => "",
                            Some(_) => {
                                return Err(McpServerError::Gateway(
                                    "curation_guideline guideline must be a string".to_owned(),
                                ))
                            }
                        };
                        if guideline.trim().is_empty() {
                            return Err(McpServerError::Gateway(
                                "curation_guideline set requires a non-blank guideline".to_owned(),
                            ));
                        }
                        let extraction = opt_str(arguments, "extraction_guideline");
                        let curation = opt_str(arguments, "curation_guideline");
                        let salience = hint_words(arguments.get("salience"), "salience")?;
                        let demote = hint_words(arguments.get("demote"), "demote")?;
                        let hints = if salience.is_empty() && demote.is_empty() {
                            None
                        } else {
                            Some(OrientationHints { salience, demote })
                        };
                        let version = match arguments.get("version") {
                            Some(Value::Null) | None => 1,
                            Some(Value::Number(number)) => {
                                let value = number
                                    .as_u64()
                                    .or_else(|| number.as_f64().map(|value| value as u64))
                                    .ok_or_else(|| {
                                        McpServerError::Gateway(
                                            "curation_guideline version must be an integer"
                                                .to_owned(),
                                        )
                                    })?;
                                if value < 1 || value > u32::MAX as u64 {
                                    return Err(McpServerError::Gateway(
                                        "curation_guideline version must be between 1 and 4294967295"
                                            .to_owned(),
                                    ));
                                }
                                value as u32
                            }
                            Some(_) => {
                                return Err(McpServerError::Gateway(
                                    "curation_guideline version must be an integer".to_owned(),
                                ))
                            }
                        };
                        let present_before = current.is_some();
                        let built = build_curation_guideline(
                            workspace_id,
                            guideline,
                            extraction.as_deref(),
                            curation.as_deref(),
                            hints,
                            version,
                            now_ms(),
                        );
                        store.write(&built).map_err(|error| {
                            McpServerError::Gateway(format!(
                                "curation_guideline write failed: {error}"
                            ))
                        })?;
                        Ok(json!({
                            "operation": "set",
                            "workspace_id": workspace_id,
                            "present_before": present_before,
                            "guideline": guideline_payload(&built),
                        }))
                    }
                    other => Err(McpServerError::Gateway(format!(
                        "unknown curation_guideline operation: {other}"
                    ))),
                }
            }
            // Mirrors Python AgentDocumentEditToolsMixin.document_edit
            // (src/kogwistar_llm_wiki/agent/document_edit_tools.py):
            // ontology-validated document edits; arbitrary graph editing is
            // never exposed. Fail-closed responses mirror the Python tool
            // (a response object, not a transport error).
            "document_edit" => {
                let workspace_id = arguments
                    .get("workspace_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                if workspace_id.is_empty() {
                    return Ok(json!({"valid": false, "errors": ["workspace_id_required"]}));
                }
                let (Some(store), Some(resolver)) = (
                    self.document_edit_store.as_ref(),
                    self.document_edit_resolver.as_ref(),
                ) else {
                    return Ok(json!({"valid": false, "errors": ["no_workspace_ontology"]}));
                };
                let request = parse_document_edit_request(arguments, &workspace_id);
                let validation = resolver.validate_edit(&request);
                let digest = compute_document_edit_digest(
                    &request.workspace_id,
                    &request.operation,
                    request.document_id.as_deref(),
                    &request.page_node_ids,
                    request.source_cluster_id.as_deref(),
                    1,
                    request.topic_node_id.as_deref(),
                    request.claim_node_id.as_deref(),
                    request.target_node_id.as_deref(),
                    request.replacement_node_id.as_deref(),
                    request.reason.as_deref(),
                );
                let proposal = DocumentEditProposal {
                    workspace_id: request.workspace_id.clone(),
                    operation: request.operation.clone(),
                    document_id: request.document_id.clone(),
                    page_node_ids: request.page_node_ids.clone(),
                    source_cluster_id: request.source_cluster_id.clone(),
                    valid: validation.valid,
                    errors: validation.errors.clone(),
                    proposed_mutations: validation.proposed_mutations.clone(),
                    digest: digest.clone(),
                    updated_at_ms: now_ms(),
                    target_node_id: request.target_node_id.clone(),
                    replacement_node_id: request.replacement_node_id.clone(),
                    reason: request.reason.clone(),
                };
                if validation.valid {
                    store.write(&proposal).map_err(|error| {
                        McpServerError::Gateway(format!("document_edit write failed: {error}"))
                    })?;
                }
                Ok(json!({
                    "operation": request.operation,
                    "workspace_id": request.workspace_id,
                    "document_id": request.document_id,
                    "valid": validation.valid,
                    "errors": validation.errors,
                    "proposed_mutations": validation.proposed_mutations,
                    "source_cluster_id": validation.source_cluster_id,
                    "digest": digest,
                    "target_node_id": request.target_node_id,
                    "replacement_node_id": request.replacement_node_id,
                    "reason": request.reason,
                }))
            }
            // Mirrors Python AgentVersionHistoryToolsMixin.node_history.
            "node_history" => {
                let workspace_id = req_str(arguments, "workspace_id")?;
                let node_id = req_str(arguments, "node_id")?;
                let as_of_ms = parse_as_of_ms(arguments.get("as_of"))
                    .map_err(|error| McpServerError::Gateway(error.to_string()))?;
                let events = self
                    .node_events
                    .lock()
                    .expect("node event lock poisoned")
                    .get(&workspace_id)
                    .cloned()
                    .unwrap_or_default();
                Ok(build_node_history_payload(
                    &node_id, &events, as_of_ms, None,
                ))
            }
            // Mirrors Python AgentVersionHistoryToolsMixin.knowledge_diff.
            "knowledge_diff" => {
                let workspace_id = req_str(arguments, "workspace_id")?;
                let since_ms = parse_as_of_ms(arguments.get("since_ms"))
                    .map_err(|error| McpServerError::Gateway(error.to_string()))?;
                let until_ms = parse_as_of_ms(arguments.get("until_ms"))
                    .map_err(|error| McpServerError::Gateway(error.to_string()))?;
                let events: Vec<Value> = self
                    .node_events
                    .lock()
                    .expect("node event lock poisoned")
                    .get(&workspace_id)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|event| {
                        let created_at = event
                            .get("created_at_ms")
                            .and_then(Value::as_i64)
                            .unwrap_or(0);
                        since_ms.is_none_or(|from| created_at >= from)
                            && until_ms.is_none_or(|until| created_at <= until)
                    })
                    .collect();
                Ok(build_knowledge_diff_payload(&events, since_ms, until_ms))
            }
            // Mirrors Python AgentPersonalWriteToolsMixin.personal_write
            // (src/kogwistar_llm_wiki/agent/personal_write_tools.py).
            "personal_write" => {
                let workspace_id = req_str(arguments, "workspace_id")?;
                let content = opt_str(arguments, "content").unwrap_or_default();
                let content = content.trim();
                if content.is_empty() {
                    return Err(McpServerError::Gateway(
                        "personal_write requires non-empty content".to_owned(),
                    ));
                }
                let stored_identity = self.identity.lock().expect("identity lock").clone();
                let identity = request_identity
                    .or(stored_identity.as_ref())
                    .ok_or_else(|| {
                        McpServerError::Gateway(
                            "forbidden: authenticated identity is required".to_owned(),
                        )
                    })?;
                let namespace = authorize_personal_write_target(identity, &workspace_id)
                    .map_err(|error| McpServerError::Gateway(error.message))?;
                let title = opt_str(arguments, "title").unwrap_or_default();
                let title = title.trim();
                let title = if title.is_empty() {
                    "Personal Knowledge"
                } else {
                    title
                };
                let mut nodes = self
                    .personal_nodes
                    .lock()
                    .expect("personal nodes lock poisoned");
                let ids = crate::personal_write::personal_write_ids(
                    &workspace_id,
                    &identity.principal_id,
                    content,
                );
                let already_present = nodes.contains_key(&ids.node_id);
                let (node_id, node) = personal_write_payload(
                    &ids,
                    &workspace_id,
                    &identity.principal_id,
                    &identity.storage_ns,
                    content,
                    title,
                    now_ms(),
                );
                nodes.entry(node_id.clone()).or_insert(node);
                Ok(json!({
                    "written": true,
                    "node_id": node_id,
                    "note_document_id": ids.note_document_id,
                    "namespace": namespace,
                    "workspace_id": workspace_id,
                    "already_present": already_present,
                }))
            }
            _ => Err(McpServerError::Gateway(format!("unsupported tool: {name}"))),
        };
        if result.is_ok() && tool_scope(name) == "write" {
            if let Some(path) = self.store_path.as_ref() {
                let runtime = self.runtime.lock().expect("runtime lock poisoned");
                runtime
                    .save_to_path(path.to_str().ok_or_else(|| {
                        McpServerError::Gateway("invalid MCP store path".to_owned())
                    })?)
                    .map_err(|error| McpServerError::Gateway(error.to_string()))?;
            }
        }
        result
    }
}

impl McpGateway for InMemoryMcpGateway {
    fn call_mcp_tool(&self, name: &str, arguments: &Value) -> Result<Value, McpServerError> {
        self.call_mcp_tool_impl(name, arguments, None)
    }

    fn call_mcp_tool_with_context(
        &self,
        name: &str,
        arguments: &Value,
        context: &McpCallContext,
    ) -> Result<Value, McpServerError> {
        self.call_mcp_tool_impl(name, arguments, context.identity.as_ref())
    }
}
