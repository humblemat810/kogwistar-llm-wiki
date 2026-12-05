//! WebAssembly entry point for the kogwistar-llm-wiki MCP server over PGlite.
//!
//! The browser loads this module next to an in-page PGlite instance. Rust
//! drives the whole store path: it builds the kogwistar SQL from the shared
//! contract, calls the in-page database across the wasm-bindgen boundary, and
//! decodes the returned rows into kogwistar contract types. The JavaScript on
//! the page only creates the PGlite instance and hands it to this module.

use kogwistar_store_pglite::transport::PgliteTransport;
use kogwistar_store_pglite::workload::run_workflow_graph_workload as run_shared_workload;
use kogwistar_store_pglite::Statement;
use serde::Serialize;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use wasm_bindgen::prelude::*;

pub mod transport;

pub mod telemetry;

use transport::PgliteWasmTransport;

pub use telemetry::{configure_otel, flush_otel, otel_status, record_otel_event};

thread_local! {
    static GATEWAY: RefCell<Option<Rc<InMemoryMcpGateway>>> = const { RefCell::new(None) };
}

thread_local! {
    static DOC_ID_COUNTER: RefCell<u64> = const { RefCell::new(0) };
}

/// Bind the in-page PGlite instance used by every subsequent call.
#[wasm_bindgen]
pub fn bind_database(database: JsValue) -> Result<(), JsValue> {
    if !database.is_object() {
        return Err(JsValue::from_str(
            "bind_database expects the PGlite instance object",
        ));
    }
    transport::bind_database(database);
    Ok(())
}

/// Report whether a PGlite database is bound.
#[wasm_bindgen]
pub fn database_bound() -> bool {
    transport::database_is_bound()
}

/// Bind an in-memory MCP gateway for subsequent `call_mcp_tool` calls.
#[wasm_bindgen]
pub fn bind_gateway() -> Result<(), JsValue> {
    let gateway = Rc::new(InMemoryMcpGateway::default());
    GATEWAY.with(|cell| {
        *cell.borrow_mut() = Some(gateway);
    });
    Ok(())
}

/// Report whether an MCP gateway is bound.
#[wasm_bindgen]
pub fn gateway_bound() -> bool {
    GATEWAY.with(|cell| cell.borrow().is_some())
}

/// Expose the wasm module to JavaScript as a plain object.
#[wasm_bindgen]
pub fn module_marker() -> String {
    String::from("kogwistar-llm-wiki-wasm")
}

/// The bound transport, if any.
fn transport() -> Result<PgliteWasmTransport, String> {
    if !transport::database_is_bound() {
        return Err("PGlite database is not bound; call bind_database first".to_owned());
    }
    Ok(PgliteWasmTransport::new())
}

/// The bound MCP gateway, if any.
fn gateway() -> Result<Rc<InMemoryMcpGateway>, String> {
    GATEWAY.with(|cell| {
        cell.borrow()
            .clone()
            .ok_or_else(|| "MCP gateway is not bound; call bind_gateway first".to_owned())
    })
}

/// Ask the bound PGlite for its server version.
#[wasm_bindgen]
pub async fn server_version() -> Result<String, JsValue> {
    async move {
        let transport = transport()?;
        let statement = Statement {
            sql: String::from("SELECT version() AS version"),
            params: Vec::new(),
        };
        let rows = transport
            .query(&statement)
            .await
            .map_err(|error| error.to_string())?;
        rows.first()
            .and_then(|row| row.get("version"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "PGlite did not report a server version".to_owned())
    }
    .await
    .map_err(|error| JsValue::from_str(&error))
}

/// Run the default workflow graph workload against the bound PGlite.
///
/// This loads the real kogwistar workflow design graph fixture into the
/// database, reads it back through the ordinary read contract, and checks the
/// graph is internally consistent: every edge endpoint resolves to a loaded
/// node, the edge relation survives the round trip, a proposal citing the edge
/// as grounding evidence is accepted, and one citing an unknown id is rejected.
#[wasm_bindgen]
pub async fn run_workflow_graph_workload(schema: String) -> Result<JsValue, JsValue> {
    let transport = transport().map_err(|error| JsValue::from_str(&error))?;
    let report = run_shared_workload(&transport, &schema)
        .await
        .map_err(|error| JsValue::from_str(&error.to_string()))?;
    let summary = WorkflowGraphSummary {
        executed_by: "rust-wasm",
        workflow_id: report.workflow_id,
        nodes_loaded: report.nodes_loaded,
        edges_loaded: report.edges_loaded,
        node_ids: report.node_ids,
        edge_id: report.edge_id,
        edge_source_ids: report.edge_source_ids,
        edge_target_ids: report.edge_target_ids,
        edge_relation: report.edge_relation,
        endpoints_resolve: report.endpoints_resolve,
        edge_is_hyperedge: report.edge_is_hyperedge,
        edge_evidence_accepted: report.edge_evidence_accepted,
        missing_evidence_rejected: report.missing_evidence_rejected,
        consistent: report.consistent,
    };
    serde_wasm_bindgen::to_value(&summary).map_err(|error| JsValue::from_str(&error.to_string()))
}

/// Call an MCP tool through the bound in-memory gateway.
#[wasm_bindgen]
pub async fn call_mcp_tool(name: String, arguments: JsValue) -> Result<JsValue, JsValue> {
    let gateway = gateway().map_err(|error| JsValue::from_str(error.as_str()))?;
    let args: Value = serde_wasm_bindgen::from_value(arguments)
        .map_err(|error| JsValue::from_str(&error.to_string()))?;
    let result = gateway
        .call_mcp_tool(&name, &args)
        .map_err(|error| JsValue::from_str(&error.to_string()))?;
    serde_wasm_bindgen::to_value(&result).map_err(|error| JsValue::from_str(&error.to_string()))
}

/// Call the LLM through the browser fetch API.
#[wasm_bindgen]
pub async fn call_llm(prompt: String, base_url: String) -> Result<String, JsValue> {
    let window = web_sys::window()
        .ok_or_else(|| JsValue::from_str("no window global available in this context"))?;
    let body = serde_json::to_string(&serde_json::json!({
        "model": "wasm-model",
        "prompt": prompt,
        "temperature": 0.1,
        "max_tokens": 128,
        "stream": false,
    }))
    .map_err(|error| JsValue::from_str(&error.to_string()))?;

    let opts = web_sys::RequestInit::new();
    opts.set_method("POST");
    opts.set_body(&JsValue::from_str(&body));

    let request = web_sys::Request::new_with_str_and_init(&base_url, &opts)
        .map_err(|error| JsValue::from_str(&format!("failed to build request: {error:?}")))?;

    let promise = window.fetch_with_request(&request);
    let response = wasm_bindgen_futures::JsFuture::from(promise)
        .await
        .map_err(|error| JsValue::from_str(&format!("fetch failed: {error:?}")))?;

    let response: web_sys::Response = response
        .dyn_into()
        .map_err(|error| JsValue::from_str(&format!("response not a Response: {error:?}")))?;

    if !response.ok() {
        return Err(JsValue::from_str(&format!(
            "LLM HTTP error: {}",
            response.status()
        )));
    }

    let text_promise = response
        .text()
        .map_err(|error| JsValue::from_str(&format!("failed to read response text: {error:?}")))?;
    let text = wasm_bindgen_futures::JsFuture::from(text_promise)
        .await
        .map_err(|error| JsValue::from_str(&format!("text read failed: {error:?}")))?;

    let text: String = text
        .as_string()
        .ok_or_else(|| JsValue::from_str("LLM response was not a string"))?;

    let parsed: Value = serde_json::from_str(&text)
        .map_err(|error| JsValue::from_str(&format!("failed to parse LLM response: {error}")))?;

    let completion = parsed
        .get("choices")
        .and_then(|choices| choices.as_array())
        .and_then(|arr| arr.first())
        .and_then(|choice| {
            choice
                .get("text")
                .or_else(|| choice.get("message").and_then(|m| m.get("content")))
        })
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|s| !s.is_empty())
        .ok_or(JsValue::from_str("LLM returned empty completion"))?;

    Ok(completion)
}

/// The workflow graph result handed to JavaScript.
///
/// The struct is typed rather than a `serde_json::Value` because
/// `serde_wasm_bindgen` does not serialize a JSON value into a JavaScript
/// object with the expected shape.
#[derive(Serialize)]
struct WorkflowGraphSummary {
    executed_by: &'static str,
    workflow_id: String,
    nodes_loaded: usize,
    edges_loaded: usize,
    node_ids: Vec<String>,
    edge_id: String,
    edge_source_ids: Vec<String>,
    edge_target_ids: Vec<String>,
    edge_relation: String,
    endpoints_resolve: bool,
    edge_is_hyperedge: bool,
    edge_evidence_accepted: bool,
    missing_evidence_rejected: bool,
    consistent: bool,
}

/// A minimal in-memory MCP gateway for the WASM POC.
///
/// Supports a small, stable set of read and write tools that mirror the
/// kogwistar MCP surface: `query`, `search`, `source`, `status`, `ingest`,
/// `memory_capture`, `memory_recall`. Unknown tools return an error so the
/// boundary is explicit about what is implemented.
#[derive(Debug, Default)]
pub struct InMemoryMcpGateway {
    documents: RefCell<BTreeMap<String, Value>>,
}

impl InMemoryMcpGateway {
    /// Call an MCP tool by name with JSON arguments.
    pub fn call_mcp_tool(&self, name: &str, arguments: &Value) -> Result<Value, McpError> {
        match name {
            "query" => self.handle_query(arguments),
            "search" => self.handle_search(arguments),
            "source" => self.handle_source(arguments),
            "status" => self.handle_status(arguments),
            "ingest" => self.handle_ingest(arguments),
            "memory_capture" => self.handle_memory_capture(arguments),
            "memory_recall" => self.handle_memory_recall(arguments),
            _ => Err(McpError::UnsupportedTool(name.to_owned())),
        }
    }

    fn handle_query(&self, arguments: &Value) -> Result<Value, McpError> {
        let workspace_id = req_str(arguments, "workspace_id")?;
        let docs = self.documents.borrow();
        let hits: Vec<Value> = docs
            .iter()
            .filter(|(_, doc)| {
                doc.get("workspace_id").and_then(Value::as_str) == Some(&workspace_id)
            })
            .map(|(id, doc)| serde_json::json!({"id": id, "document": doc}))
            .collect();
        Ok(serde_json::json!({
            "command": "query",
            "workspace_id": workspace_id,
            "hits": hits,
        }))
    }

    fn handle_search(&self, arguments: &Value) -> Result<Value, McpError> {
        let workspace_id = req_str(arguments, "workspace_id")?;
        let query_text = opt_str(arguments, "query_text").unwrap_or_default();
        let docs = self.documents.borrow();
        let hits: Vec<Value> = docs
            .iter()
            .filter(|(_, doc)| {
                doc.get("workspace_id").and_then(Value::as_str) == Some(&workspace_id)
                    && doc
                        .get("content")
                        .and_then(Value::as_str)
                        .map(|c| c.contains(&query_text))
                        .unwrap_or(query_text.is_empty())
            })
            .map(|(id, doc)| serde_json::json!({"id": id, "document": doc, "score": 1.0}))
            .collect();
        Ok(serde_json::json!({
            "command": "search",
            "workspace_id": workspace_id,
            "query_text": query_text,
            "hits": hits,
        }))
    }

    fn handle_source(&self, arguments: &Value) -> Result<Value, McpError> {
        let workspace_id = req_str(arguments, "workspace_id")?;
        let source_uri = req_str(arguments, "source_uri")?;
        Ok(serde_json::json!({
            "command": "source",
            "workspace_id": workspace_id,
            "source_uri": source_uri,
            "status": "indexed",
        }))
    }

    fn handle_status(&self, arguments: &Value) -> Result<Value, McpError> {
        let workspace_id = req_str(arguments, "workspace_id")?;
        let docs = self.documents.borrow();
        let count = docs
            .values()
            .filter(|doc| doc.get("workspace_id").and_then(Value::as_str) == Some(&workspace_id))
            .count();
        Ok(serde_json::json!({
            "command": "status",
            "workspace_id": workspace_id,
            "document_count": count,
            "mode": "rust-wasm",
        }))
    }

    fn handle_ingest(&self, arguments: &Value) -> Result<Value, McpError> {
        let workspace_id = req_str(arguments, "workspace_id")?;
        let source_uri = req_str(arguments, "source_uri")?;
        let content = opt_str(arguments, "content").unwrap_or_default();
        let doc_id = next_doc_id();
        self.documents.borrow_mut().insert(
            doc_id.clone(),
            serde_json::json!({
                "id": doc_id,
                "workspace_id": workspace_id,
                "source_uri": source_uri,
                "content": content,
            }),
        );
        Ok(serde_json::json!({
            "command": "ingest",
            "workspace_id": workspace_id,
            "document_id": doc_id,
            "status": "ingested",
        }))
    }

    fn handle_memory_capture(&self, arguments: &Value) -> Result<Value, McpError> {
        let workspace_id = req_str(arguments, "workspace_id")?;
        let content = opt_str(arguments, "content").unwrap_or_default();
        let doc_id = next_doc_id();
        self.documents.borrow_mut().insert(
            doc_id.clone(),
            serde_json::json!({
                "id": doc_id,
                "workspace_id": workspace_id,
                "content": content,
                "type": "memory",
            }),
        );
        Ok(serde_json::json!({
            "command": "memory_capture",
            "workspace_id": workspace_id,
            "document_id": doc_id,
            "status": "captured",
        }))
    }

    fn handle_memory_recall(&self, arguments: &Value) -> Result<Value, McpError> {
        let workspace_id = req_str(arguments, "workspace_id")?;
        let docs = self.documents.borrow();
        let hits: Vec<Value> = docs
            .iter()
            .filter(|(_, doc)| {
                doc.get("workspace_id").and_then(Value::as_str) == Some(&workspace_id)
                    && doc.get("type").and_then(Value::as_str) == Some("memory")
            })
            .map(|(id, doc)| serde_json::json!({"id": id, "document": doc}))
            .collect();
        Ok(serde_json::json!({
            "command": "memory_recall",
            "workspace_id": workspace_id,
            "hits": hits,
        }))
    }
}

/// Error type for the WASM MCP gateway.
#[derive(Debug, thiserror::Error)]
pub enum McpError {
    #[error("missing required argument: {0}")]
    MissingArgument(String),
    #[error("unsupported tool: {0}")]
    UnsupportedTool(String),
    #[error("internal: {0}")]
    Internal(String),
}

impl From<McpError> for JsValue {
    fn from(error: McpError) -> Self {
        JsValue::from_str(&error.to_string())
    }
}

/// Read a required string argument.
fn req_str(arguments: &Value, name: &str) -> Result<String, McpError> {
    opt_str(arguments, name).ok_or_else(|| McpError::MissingArgument(name.to_owned()))
}

/// Read an optional string argument.
fn opt_str(arguments: &Value, name: &str) -> Option<String> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Generate the next document ID.
fn next_doc_id() -> String {
    DOC_ID_COUNTER.with(|cell| {
        let mut n = cell.borrow_mut();
        *n += 1;
        format!("doc-wasm-{}", n)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wasm_lifecycle_reports_unbound_initially() {
        assert!(!transport::database_is_bound());
        assert!(!GATEWAY.with(|cell| cell.borrow().is_some()));
    }

    #[test]
    fn mcp_gateway_ingest_and_query_roundtrip() {
        let gateway = InMemoryMcpGateway::default();
        let args = serde_json::json!({
            "workspace_id": "ws-wasm",
            "source_uri": "https://example.com/doc1",
            "content": "hello wasm",
        });
        let result = gateway.call_mcp_tool("ingest", &args).expect("ingest");
        let doc_id = result
            .get("document_id")
            .and_then(Value::as_str)
            .expect("doc id");

        let query = serde_json::json!({
            "workspace_id": "ws-wasm",
        });
        let hits = gateway.call_mcp_tool("query", &query).expect("query");
        let hits_arr = hits
            .get("hits")
            .and_then(Value::as_array)
            .expect("hits array");
        assert!(hits_arr
            .iter()
            .any(|hit| hit.get("id").and_then(Value::as_str) == Some(doc_id)));
    }

    #[test]
    fn mcp_gateway_rejects_unknown_tool() {
        let gateway = InMemoryMcpGateway::default();
        let args = serde_json::json!({});
        let err = gateway
            .call_mcp_tool("nonexistent", &args)
            .expect_err("should fail");
        assert!(matches!(err, McpError::UnsupportedTool(_)));
    }

    #[test]
    fn mcp_gateway_memory_capture_and_recall() {
        let gateway = InMemoryMcpGateway::default();
        let args = serde_json::json!({
            "workspace_id": "ws-mem",
            "content": "remember this",
        });
        let result = gateway
            .call_mcp_tool("memory_capture", &args)
            .expect("capture");
        let doc_id = result
            .get("document_id")
            .and_then(Value::as_str)
            .expect("doc id");

        let recall = serde_json::json!({
            "workspace_id": "ws-mem",
        });
        let hits = gateway
            .call_mcp_tool("memory_recall", &recall)
            .expect("recall");
        let hits_arr = hits
            .get("hits")
            .and_then(Value::as_array)
            .expect("hits array");
        assert!(hits_arr
            .iter()
            .any(|hit| hit.get("id").and_then(Value::as_str) == Some(doc_id)));
    }
}
