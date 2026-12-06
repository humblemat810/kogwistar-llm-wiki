use serde_json::{json, Map, Value};

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;

use crate::cli_runtime::{CliRuntimeError, InMemoryCliRuntime};
use crate::configuration::identity::LlmWikiIdentity;
use crate::llm_client::LlmClient;
use crate::mcp_server::{McpCallContext, McpGateway, McpServerError};
use crate::models::{IngestPipelineRequest, ProvenancePolicy};
use crate::multimodal_projection::{
    embed_pending, FakeMultimodalEncoder, InMemoryMultimodalProjectionStore, MultimodalEncoder,
    MultimodalSourceUnit, SourceModality,
};
use crate::project_memory::{MemoryService, MemoryServiceConfig};

const READ_TOOLS: &[&str] = &[
    "query",
    "search",
    "source",
    "status",
    "hypergraph_search",
    "history",
    "memory_recall",
    "memory_review",
    "multimodal_search",
    "multimodal_status",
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

#[derive(Debug, Default)]
pub struct InMemoryMcpGateway {
    runtime: Mutex<InMemoryCliRuntime>,
    memory: Mutex<MemoryService>,
    multimodal: Mutex<InMemoryMultimodalProjectionStore>,
    auth_required: bool,
    identity: Mutex<Option<crate::configuration::identity::LlmWikiIdentity>>,
    store_path: Option<PathBuf>,
    llm_client: Option<Arc<dyn LlmClient>>,
}

impl InMemoryMcpGateway {
    pub fn new(runtime: InMemoryCliRuntime) -> Self {
        Self {
            runtime: Mutex::new(runtime),
            memory: Mutex::new(MemoryService::new(
                MemoryServiceConfig::from_env_or_defaults(Some(true)),
            )),
            multimodal: Mutex::new(InMemoryMultimodalProjectionStore::default()),
            auth_required: false,
            identity: Mutex::new(None),
            store_path: None,
            llm_client: None,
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

    pub fn with_identity(self, identity: crate::configuration::identity::LlmWikiIdentity) -> Self {
        *self.identity.lock().expect("identity lock") = Some(identity);
        self
    }

    pub fn new_with_llm_client(llm_client: Arc<dyn LlmClient>) -> InMemoryMcpGateway {
        InMemoryMcpGateway {
            runtime: Mutex::new(InMemoryCliRuntime::default()),
            memory: Mutex::new(MemoryService::new(
                MemoryServiceConfig::from_env_or_defaults(Some(true)),
            )),
            multimodal: Mutex::new(InMemoryMultimodalProjectionStore::default()),
            auth_required: false,
            identity: Mutex::new(None),
            store_path: None,
            llm_client: Some(llm_client),
        }
    }

    pub fn new_with_llm_client_and_runtime(
        llm_client: Arc<dyn LlmClient>,
        runtime: InMemoryCliRuntime,
    ) -> InMemoryMcpGateway {
        InMemoryMcpGateway {
            runtime: Mutex::new(runtime),
            memory: Mutex::new(MemoryService::new(
                MemoryServiceConfig::from_env_or_defaults(Some(true)),
            )),
            multimodal: Mutex::new(InMemoryMultimodalProjectionStore::default()),
            auth_required: false,
            identity: Mutex::new(None),
            store_path: None,
            llm_client: Some(llm_client),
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
        let acl = Value::Object(serde_json::Map::new());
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
        let scope = tool_scope(name);
        let workspace_id = arguments
            .get("workspace_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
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
                let job = runtime.queue_maintenance(&workspace_id, &topic, &objective, max_rounds);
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
                let mut store = self
                    .multimodal
                    .lock()
                    .expect("multimodal store lock poisoned");
                let encoder = FakeMultimodalEncoder;
                let profile = encoder.profile();
                let mut captured = 0usize;
                for item in units {
                    let obj = item.as_object().ok_or_else(|| {
                        McpServerError::Gateway("multimodal unit must be an object".to_owned())
                    })?;
                    let view_id = opt_str_from_obj(obj, "view_id")
                        .unwrap_or_else(|| format!("unit-{captured}"));
                    let modality = modality_from_str(
                        opt_str_from_obj(obj, "modality")
                            .as_deref()
                            .unwrap_or("text"),
                    );
                    let content_ref = opt_str_from_obj(obj, "content_ref");
                    let mut unit = MultimodalSourceUnit::new(&view_id, &workspace_id, modality);
                    unit.content_ref = content_ref;
                    let embeddings =
                        encoder
                            .encode_documents(&[unit.clone()], None)
                            .map_err(|error| {
                                McpServerError::Gateway(format!(
                                    "multimodal encoding failed: {error}"
                                ))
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
                    "workspace_id": workspace_id,
                    "captured": captured,
                }))
            }
            "multimodal_index" => {
                let workspace_id = req_str(arguments, "workspace_id")?;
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
                    "workspace_id": workspace_id,
                    "indexed": indexed,
                }))
            }
            "multimodal_search" => {
                let workspace_id = req_str(arguments, "workspace_id")?;
                let query_text = opt_str(arguments, "query_text").unwrap_or_default();
                let limit = opt_usize(arguments, "limit").unwrap_or(10);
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
                    "workspace_id": workspace_id,
                    "query_text": query_text,
                    "hits": hits
                        .iter()
                        .map(|hit| json!({"view_id": hit.view_id, "score": hit.score}))
                        .collect::<Vec<_>>(),
                }))
            }
            "multimodal_status" => {
                let workspace_id = req_str(arguments, "workspace_id")?;
                let store = self
                    .multimodal
                    .lock()
                    .expect("multimodal store lock poisoned");
                let pending = store.pending_units(Some(&workspace_id)).len();
                Ok(json!({
                    "command": "multimodal_status",
                    "workspace_id": workspace_id,
                    "pending_units": pending,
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
