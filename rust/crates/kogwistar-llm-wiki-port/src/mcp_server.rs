use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::configuration::identity::LlmWikiIdentity;

pub type McpSseResponse = (u16, Vec<(String, String)>, Value);

const HANDSHAKE_PROTOCOL_VERSIONS: [&str; 4] =
    ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];
const LATEST_HANDSHAKE_PROTOCOL_VERSION: &str = "2025-11-25";
const MODERN_PROTOCOL_VERSION: &str = "2026-07-28";
const RUNTIME_LABEL: &str = "rust";

pub use crate::mcp_auth::{
    auth_mode, authenticate_bearer, bearer_from_headers, build_mcp_auth, headers_from_scope,
    McpAuthSettings,
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct McpToolSpec {
    pub name: String,
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum McpServerError {
    UnknownTool(String),
    Gateway(String),
}

impl std::fmt::Display for McpServerError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownTool(name) => write!(formatter, "unknown tool: {name}"),
            Self::Gateway(message) => write!(formatter, "gateway error: {message}"),
        }
    }
}

impl std::error::Error for McpServerError {}

#[derive(Clone, Debug, Default)]
pub struct McpCallContext {
    pub identity: Option<LlmWikiIdentity>,
    pub trace_id: Option<String>,
    /// The W3C trace context, when the request carried valid headers.
    pub trace_context: Option<crate::w3c_trace::W3cTraceContext>,
}

pub trait McpGateway: Send + Sync {
    fn call_mcp_tool(&self, name: &str, arguments: &Value) -> Result<Value, McpServerError>;

    fn call_mcp_tool_with_context(
        &self,
        name: &str,
        arguments: &Value,
        _context: &McpCallContext,
    ) -> Result<Value, McpServerError> {
        self.call_mcp_tool(name, arguments)
    }
}

pub fn dispatch(
    name: &str,
    arguments: &Value,
    gateway: &dyn McpGateway,
) -> Result<Value, McpServerError> {
    dispatch_with_context(name, arguments, gateway, &McpCallContext::default())
}

pub fn dispatch_with_context(
    name: &str,
    arguments: &Value,
    gateway: &dyn McpGateway,
    context: &McpCallContext,
) -> Result<Value, McpServerError> {
    let specs = tool_specs().map_err(|error| McpServerError::Gateway(error.to_string()))?;
    if !specs.iter().any(|spec| spec.name == name) {
        return Err(McpServerError::UnknownTool(name.to_owned()));
    }
    let mut value = gateway.call_mcp_tool_with_context(name, arguments, context)?;
    let trace = build_trace(
        name,
        arguments,
        persistence_outcome(name),
        context.trace_id.as_deref(),
        context.trace_context.as_ref(),
    );
    merge_trace_fields(&mut value, &trace);
    Ok(value)
}

pub fn call_tool_result(result: Result<&Value, &McpServerError>, pretty: bool) -> Value {
    call_tool_result_with_context(result, pretty, None)
}

pub fn call_tool_result_with_context(
    result: Result<&Value, &McpServerError>,
    pretty: bool,
    context: Option<&Value>,
) -> Value {
    match result {
        Ok(value) => {
            let mut structured = value.clone();
            if let Some(context) = context {
                merge_trace_fields(&mut structured, context);
            }
            let text = if pretty {
                serde_json::to_string_pretty(&structured).unwrap_or_else(|_| structured.to_string())
            } else {
                structured.to_string()
            };
            serde_json::json!({
                "content": [{"type": "text", "text": text}],
                "isError": false,
                "structuredContent": structured,
            })
        }
        Err(error) => {
            let mut structured = context.cloned().unwrap_or_else(|| serde_json::json!({}));
            if let Some(object) = structured.as_object_mut() {
                object.insert("error".to_owned(), Value::String(error.to_string()));
                object.insert(
                    "persistence_outcome".to_owned(),
                    Value::String("failed".to_owned()),
                );
            }
            serde_json::json!({
                "content": [{"type": "text", "text": error.to_string()}],
                "isError": true,
                "structuredContent": structured,
            })
        }
    }
}

fn negotiate_protocol_version(requested: Option<&str>) -> &'static str {
    requested
        .and_then(|version| {
            HANDSHAKE_PROTOCOL_VERSIONS
                .iter()
                .copied()
                .find(|candidate| *candidate == version)
        })
        .unwrap_or(LATEST_HANDSHAKE_PROTOCOL_VERSION)
}

fn persistence_outcome(command: &str) -> &'static str {
    match command {
        "ingest" | "reingest" | "confirm" | "maintain" | "propose" | "memory_capture"
        | "multimodal_capture" | "multimodal_index" => "committed",
        _ => "not_applicable",
    }
}

fn build_trace(
    command: &str,
    arguments: &Value,
    outcome: &str,
    trace_id: Option<&str>,
    trace_context: Option<&crate::w3c_trace::W3cTraceContext>,
) -> Value {
    let mut payload = serde_json::json!({
        "runtime": RUNTIME_LABEL,
        "command": command,
        "workspace_id": arguments.get("workspace_id").cloned().unwrap_or(Value::Null),
        "trace_id": trace_id.map(str::to_owned).unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        "run_id": uuid::Uuid::new_v4().to_string(),
        "persistence_outcome": outcome,
    });
    // The legacy x-trace-id identifier stays authoritative for `trace_id`; the
    // W3C context is additive so the parent span, the flags and the
    // tracestate survive the trip as well.
    if let Some(context) = trace_context {
        if let Some(target) = payload.as_object_mut() {
            target.insert("trace_context".to_owned(), context.to_value());
        }
    }
    payload
}

fn merge_trace_fields(target: &mut Value, trace: &Value) {
    let Some(target) = target.as_object_mut() else {
        return;
    };
    let Some(trace) = trace.as_object() else {
        return;
    };
    for (key, value) in trace {
        target.entry(key.clone()).or_insert_with(|| value.clone());
    }
}

fn emit_trace(trace: &Value) {
    let field = |name: &str| {
        trace
            .get(name)
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string())
            })
            .unwrap_or_else(|| "null".to_owned())
    };
    eprintln!(
        "mcp_trace runtime={} request_id={} command={} trace_id={} run_id={} persistence_outcome={}",
        field("runtime"),
        field("request_id"),
        field("command"),
        field("trace_id"),
        field("run_id"),
        field("persistence_outcome"),
    );
}

pub fn handle_stdio_message(
    message: &Value,
    gateway: &dyn McpGateway,
) -> Result<Option<Value>, McpServerError> {
    handle_stdio_message_with_context(message, gateway, &McpCallContext::default())
}

pub fn handle_stdio_message_with_context(
    message: &Value,
    gateway: &dyn McpGateway,
    context: &McpCallContext,
) -> Result<Option<Value>, McpServerError> {
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let id = message.get("id").cloned();
    if method.starts_with("notifications/") {
        return Ok(None);
    }
    let response = match method {
        "initialize" => {
            let requested = message
                .get("params")
                .and_then(|params| params.get("protocolVersion"))
                .and_then(Value::as_str);
            crate::gateway_protocol::jsonrpc_result(
                &id.unwrap_or(Value::Null),
                &serde_json::json!({
                    "protocolVersion": negotiate_protocol_version(requested),
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "llm-wiki", "version": "1.0.0"},
                }),
            )
        }
        "server/discover" => {
            let meta = message
                .get("params")
                .and_then(|params| params.get("_meta"))
                .and_then(Value::as_object);
            let required = [
                "io.modelcontextprotocol/protocolVersion",
                "io.modelcontextprotocol/clientCapabilities",
            ];
            let valid = meta.is_some_and(|meta| required.iter().all(|key| meta.contains_key(*key)));
            if !valid {
                crate::gateway_protocol::jsonrpc_error(
                    &id.unwrap_or(Value::Null),
                    -32602,
                    "params._meta must carry the modern protocol version and client capabilities",
                    None,
                )
            } else {
                crate::gateway_protocol::jsonrpc_result(
                    &id.unwrap_or(Value::Null),
                    &serde_json::json!({
                        "supportedVersions": [MODERN_PROTOCOL_VERSION],
                        "capabilities": {"tools": {"listChanged": false}},
                        "instructions": "Kogwistar LLM-Wiki Rust MCP server",
                        "resultType": "complete",
                    }),
                )
            }
        }
        "tools/list" => crate::gateway_protocol::jsonrpc_result(
            &id.unwrap_or(Value::Null),
            &serde_json::json!({"tools": tool_specs().map_err(|error| McpServerError::Gateway(error.to_string()))?}),
        ),
        "tools/call" => {
            let params = message.get("params").cloned().unwrap_or(Value::Null);
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or(Value::Object(Default::default()));
            match dispatch_with_context(name, &arguments, gateway, context) {
                Ok(mut result) => {
                    merge_trace_fields(
                        &mut result,
                        &serde_json::json!({"request_id": id.clone().unwrap_or(Value::Null)}),
                    );
                    emit_trace(&result);
                    crate::gateway_protocol::jsonrpc_result(
                        &id.unwrap_or(Value::Null),
                        &call_tool_result(Ok(&result), true),
                    )
                }
                Err(error) => {
                    let mut trace = build_trace(
                        name,
                        &arguments,
                        "failed",
                        context.trace_id.as_deref(),
                        context.trace_context.as_ref(),
                    );
                    merge_trace_fields(
                        &mut trace,
                        &serde_json::json!({"request_id": id.clone().unwrap_or(Value::Null)}),
                    );
                    emit_trace(&trace);
                    crate::gateway_protocol::jsonrpc_result(
                        &id.unwrap_or(Value::Null),
                        &call_tool_result_with_context(Err(&error), true, Some(&trace)),
                    )
                }
            }
        }
        _ => crate::gateway_protocol::jsonrpc_error(
            &id.unwrap_or(Value::Null),
            -32601,
            &format!("unknown method: {method}"),
            None,
        ),
    };
    Ok(Some(response))
}

pub fn handle_http_request(
    method: &str,
    path: &str,
    message: &Value,
    gateway: &dyn McpGateway,
) -> Result<(u16, Value), McpServerError> {
    if path != "/mcp" {
        return Ok((404, serde_json::json!({"error": "not found"})));
    }
    match method {
        "POST" => Ok(match handle_stdio_message(message, gateway)? {
            Some(response) => (200, response),
            None => (202, serde_json::json!({})),
        }),
        "GET" => Ok((405, serde_json::json!({"error": "method not allowed"}))),
        _ => Ok((405, serde_json::json!({"error": "method not allowed"}))),
    }
}

pub fn handle_sse_request(
    method: &str,
    path: &str,
    session_id: &str,
    message: &Value,
    gateway: &dyn McpGateway,
) -> Result<McpSseResponse, McpServerError> {
    if path == "/mcp" {
        if method == "GET" {
            return Ok((
                200,
                vec![
                    ("content-type".to_owned(), "text/event-stream".to_owned()),
                    ("mcp-session-id".to_owned(), session_id.to_owned()),
                ],
                Value::String("event: connected\n\n".to_owned()),
            ));
        }
        return Ok((
            405,
            Vec::new(),
            serde_json::json!({"error": "method not allowed"}),
        ));
    }
    if path == "/mcp/messages" {
        if method != "POST" {
            return Ok((
                405,
                Vec::new(),
                serde_json::json!({"error": "method not allowed"}),
            ));
        }
        let (_status, response) = match handle_stdio_message(message, gateway)? {
            Some(response) => (200, response),
            None => (202, serde_json::json!({})),
        };
        return Ok((
            202,
            vec![("mcp-session-id".to_owned(), session_id.to_owned())],
            response,
        ));
    }
    Ok((404, Vec::new(), Value::String("Not Found".to_owned())))
}

pub fn tool_specs() -> Result<Vec<McpToolSpec>, serde_json::Error> {
    let raw_specs = [
        include_str!("mcp_tool_specs_1.json"),
        include_str!("mcp_tool_specs_2.json"),
        include_str!("mcp_tool_specs_3.json"),
        include_str!("mcp_tool_specs_4.json"),
        include_str!("mcp_tool_specs_5.json"),
    ];
    let mut specs = Vec::new();
    let mut personal_write_specs = Vec::new();
    for raw_spec in raw_specs {
        let tuples = serde_json::from_str::<Vec<(String, String, Value)>>(raw_spec)?;
        for (name, description, input_schema) in tuples {
            let spec = McpToolSpec {
                name,
                description,
                input_schema,
            };
            if spec.name == "personal_write" {
                personal_write_specs.push(spec);
            } else {
                specs.push(spec);
            }
        }
    }
    let mut specs = ensure_document_edit_lifecycle_schema(specs);
    specs.extend(personal_write_specs);
    Ok(specs)
}

/// The bundled document_edit schema predates lifecycle edits.
/// Extend it here so the Rust schema mirrors the Python MCP server.
fn ensure_document_edit_lifecycle_schema(mut specs: Vec<McpToolSpec>) -> Vec<McpToolSpec> {
    if let Some(spec) = specs.iter_mut().find(|spec| spec.name == "document_edit") {
        if let Some(properties) = spec
            .input_schema
            .get_mut("properties")
            .and_then(Value::as_object_mut)
        {
            properties.insert(
                "target_node_id".to_owned(),
                json!({"anyOf":[{"type":"string"},{"type":"null"}],"default":null}),
            );
            properties.insert(
                "replacement_node_id".to_owned(),
                json!({"anyOf":[{"type":"string"},{"type":"null"}],"default":null}),
            );
            properties.insert(
                "reason".to_owned(),
                json!({"anyOf":[{"type":"string"},{"type":"null"}],"default":null}),
            );
        }
    }
    specs
}
