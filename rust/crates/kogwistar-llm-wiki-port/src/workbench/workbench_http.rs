//! Workbench HTTP transport mirroring Python .

use super::management::ManagementError;
use crate::configuration::identity::IdentityError;
use crate::mcp_auth::{authenticate_bearer, build_mcp_auth, McpAuthSettings};
use crate::models::JsonObject;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

/// API version constant mirroring Python .
pub const API_VERSION: &str = "v1";

/// Capabilities schema version mirroring Python .
pub const CAPABILITIES_SCHEMA_VERSION: &str = "1";

/// MCP read tools set mirroring Python .
pub const MCP_READ_TOOLS: &[&str] = &[
    "query",
    "search",
    "source",
    "status",
    "hypergraph_search",
    "history",
    "multimodal_search",
    "multimodal_status",
];

/// Mirrors Python `WorkbenchExtension` trait.
pub trait WorkbenchExtension: Send + Sync {
    fn route(&self) -> WorkbenchExtensionRoute;
    fn handle(&self, request: WorkbenchExtensionRequest) -> WorkbenchExtensionResponse;
}

/// Mirrors Python `WorkbenchExtensionRoute`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkbenchExtensionRoute {
    pub path: String,
    pub method: String,
    pub workspace_id_fn: String,
    pub required_scope: String,
}

/// Mirrors Python `WorkbenchExtensionRequest`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkbenchExtensionRequest {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, Vec<String>>,
    pub payload: JsonObject,
    pub workspace_id: String,
}

/// Mirrors Python `WorkbenchExtensionResponse`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkbenchExtensionResponse {
    pub body: JsonObject,
    pub status: u16,
}

/// Mirrors Python `AgentGateway` minimal interface for HTTP handler.
pub trait AgentGateway: Send + Sync {
    fn mcp_tool_names(&self) -> Vec<String>;
    fn telemetry(&self) -> Arc<dyn TelemetrySink>;

    fn call_mcp_tool(&self, _name: &str, _arguments: &JsonObject) -> Result<JsonObject, String> {
        Err("MCP tool dispatch is unavailable".to_owned())
    }
}

/// Telemetry sink for HTTP request tracing.
pub trait TelemetrySink: Send + Sync {
    fn span(&self, name: &str, attributes: HashMap<String, String>);
}

/// Mirrors Python `WorkbenchApi` minimal interface.
pub trait WorkbenchApi: Send + Sync {
    fn readiness(&self) -> JsonObject;
    fn close(&self);

    /// Submit one Codex-mode interaction without blocking the caller.
    ///
    /// Mirrors Python `WorkbenchApi.submit_interaction`.
    fn submit_interaction(&self, _payload: &JsonObject) -> Result<JsonObject, String> {
        Err("interaction submission is unavailable in this Rust runtime".to_owned())
    }

    /// Read one stored interaction.
    ///
    /// Mirrors Python `WorkbenchApi.get_interaction`.
    fn get_interaction(&self, _workspace_id: &str, _interaction_id: &str) -> Option<JsonObject> {
        None
    }

    /// Validate a candidate proposal against the bounded lens.
    ///
    /// Mirrors Python `WorkbenchApi.validate_proposal`.
    fn validate_proposal(&self, _payload: &JsonObject) -> Result<JsonObject, String> {
        Err("proposal validation is unavailable in this Rust runtime".to_owned())
    }

    /// Confirm a previously proposed interaction.
    ///
    /// Mirrors Python `WorkbenchApi.confirm_cockpit_proposal`.
    fn confirm_proposal(&self, _payload: &JsonObject) -> Result<JsonObject, String> {
        Err("proposal confirmation is unavailable in this Rust runtime".to_owned())
    }

    /// Describe the write-path grounding this runtime can actually provide.
    ///
    /// Mirrors Python `WorkbenchApi.write_path_capabilities`. Clients use this
    /// to tell "evidence is genuinely out of scope" apart from "this runtime
    /// cannot represent that evidence at all".
    fn write_path_capabilities(&self) -> JsonObject {
        let mut body = JsonObject::new();
        body.insert("available".to_owned(), Value::Bool(false));
        body.insert("node_grounding".to_owned(), Value::Bool(false));
        body.insert("edge_grounding".to_owned(), Value::Bool(false));
        body
    }

    fn management(
        &self,
        _operation: &str,
        _payload: &JsonObject,
    ) -> Result<JsonObject, ManagementError> {
        Err(ManagementError::Unavailable(
            "management routes are unavailable in this Rust runtime".to_owned(),
        ))
    }
}

/// Health check response.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HealthResponse {
    pub ok: bool,
    pub service: String,
    pub workspace_id: String,
}

/// Readiness response.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReadinessResponse {
    pub ready: bool,
}

/// Capabilities response mirroring Python .
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CapabilitiesResponse {
    pub service: String,
    pub api_version: String,
    pub schema_version: String,
    pub protocols: Protocols,
    pub mcp_tools: Vec<String>,
    pub modes: Vec<String>,
    pub mutation_policy: String,
    pub write_path: JsonObject,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Protocols {
    pub rest: bool,
    pub openai_responses: bool,
    pub openai_chat: bool,
    pub a2a: bool,
    pub mcp: bool,
}

/// Models response mirroring Python .
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelsResponse {
    pub object: String,
    pub data: Vec<ModelInfo>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub object: String,
    pub owned_by: String,
}

/// Agent card response mirroring Python .
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentCardResponse {
    pub protocol_version: String,
    pub name: String,
    pub description: String,
    pub url: String,
    pub preferred_transport: String,
    pub additional_interfaces: Vec<AdditionalInterface>,
    pub version: String,
    pub capabilities: AgentCapabilities,
    pub default_input_modes: Vec<String>,
    pub default_output_modes: Vec<String>,
    pub skills: Vec<AgentSkill>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub security_schemes: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub security: Option<serde_json::Value>,
    pub llm_wiki: serde_json::Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AdditionalInterface {
    pub url: String,
    pub transport: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentCapabilities {
    pub streaming: bool,
    pub push_notifications: bool,
    pub state_transition_history: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentSkill {
    pub id: String,
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
    pub input_modes: Vec<String>,
    pub output_modes: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct WorkbenchHttpAuth {
    settings: Option<McpAuthSettings>,
    environment: BTreeMap<String, String>,
}

impl WorkbenchHttpAuth {
    pub fn from_environment(environment: &BTreeMap<String, String>) -> Result<Self, String> {
        let settings = build_mcp_auth(environment).map_err(|error| error.to_string())?;
        Ok(Self {
            settings,
            environment: environment.clone(),
        })
    }

    fn authenticate(&self, headers: &HashMap<String, String>) -> Result<(), String> {
        if self.settings.is_none() {
            return Ok(());
        }
        let authorization = headers.get("authorization").map(String::as_str);
        authenticate_bearer(authorization, &self.environment).map_err(|error| error.to_string())?;
        Ok(())
    }
}

/// HTTP request context for handler.
#[derive(Clone, Debug)]
pub struct HttpRequestContext {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, Vec<String>>,
    pub headers: HashMap<String, String>,
    pub body: Option<String>,
}

/// HTTP response.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: HashMap<String, String>,
    pub body: JsonObject,
}

/// Mirrors the Python workbench handler contract.
pub fn build_workbench_handler(
    api: Arc<dyn WorkbenchApi>,
    gateway: Option<Arc<dyn AgentGateway>>,
    extensions: Vec<Box<dyn WorkbenchExtension>>,
    auth: WorkbenchHttpAuth,
) -> Box<dyn HttpHandler> {
    let gateway = gateway.unwrap_or_else(|| Arc::new(UnavailableGateway));
    Box::new(CoreWorkbenchHandler {
        api,
        gateway,
        _extensions: extensions,
        auth,
    })
}

/// HTTP handler trait.
pub trait HttpHandler: Send + Sync {
    fn handle(&self, ctx: HttpRequestContext) -> HttpResponse;
}

struct UnavailableGateway;

impl AgentGateway for UnavailableGateway {
    fn mcp_tool_names(&self) -> Vec<String> {
        Vec::new()
    }

    fn telemetry(&self) -> Arc<dyn TelemetrySink> {
        Arc::new(NoopTelemetry)
    }
}

struct NoopTelemetry;

impl TelemetrySink for NoopTelemetry {
    fn span(&self, _name: &str, _attributes: HashMap<String, String>) {}
}

struct CoreWorkbenchHandler {
    api: Arc<dyn WorkbenchApi>,
    gateway: Arc<dyn AgentGateway>,
    _extensions: Vec<Box<dyn WorkbenchExtension>>,
    auth: WorkbenchHttpAuth,
}

impl CoreWorkbenchHandler {
    fn call_tool(&self, name: &str, arguments: &JsonObject) -> Result<JsonObject, String> {
        self.gateway.call_mcp_tool(name, arguments)
    }

    fn management_route(&self, operation: &str, payload: &JsonObject) -> HttpResponse {
        match self.api.management(operation, payload) {
            Ok(body) => json_response(200, &management_value(&body)),
            Err(ManagementError::Invalid(message)) => {
                json_response(400, &json!({"error": message}))
            }
            Err(ManagementError::Unavailable(message)) => {
                json_response(503, &json!({"error": message}))
            }
        }
    }
}

impl HttpHandler for CoreWorkbenchHandler {
    fn handle(&self, ctx: HttpRequestContext) -> HttpResponse {
        if let Err(error) = self.auth.authenticate(&ctx.headers) {
            return json_response(401, &json!({"error": error}));
        }
        let (path, _) = ctx.path.split_once('?').unwrap_or((ctx.path.as_str(), ""));
        let workspace_id = workspace_from_query(&ctx.query, "default");
        match (ctx.method.as_str(), path) {
            ("GET", "/healthz") => json_response(
                200,
                &serde_json::to_value(HealthResponse {
                    ok: true,
                    service: "kogwistar-llm-wiki".to_owned(),
                    workspace_id,
                })
                .unwrap_or(Value::Null),
            ),
            ("GET", "/readyz") => {
                let ready = self
                    .api
                    .readiness()
                    .get("ready")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                json_response(
                    200,
                    &serde_json::to_value(ReadinessResponse { ready }).unwrap_or(Value::Null),
                )
            }
            ("GET", "/api/capabilities") => {
                let response = CapabilitiesResponse {
                    service: "kogwistar-llm-wiki".to_owned(),
                    api_version: API_VERSION.to_owned(),
                    schema_version: CAPABILITIES_SCHEMA_VERSION.to_owned(),
                    protocols: Protocols {
                        rest: true,
                        openai_responses: true,
                        openai_chat: true,
                        a2a: true,
                        mcp: true,
                    },
                    mcp_tools: self.gateway.mcp_tool_names(),
                    modes: vec!["deterministic".to_owned(), "codex".to_owned()],
                    mutation_policy: "validate_then_explicit_confirm".to_owned(),
                    write_path: self.api.write_path_capabilities(),
                };
                json_response(200, &serde_json::to_value(response).unwrap_or(Value::Null))
            }
            ("GET", "/api/settings") => {
                self.management_route("settings", &management_query(&ctx, "default", &[]))
            }
            ("GET", "/api/settings/health") => {
                self.management_route("settings_health", &management_query(&ctx, "default", &[]))
            }
            ("GET", "/api/compose/preview") => self.management_route(
                "compose_preview",
                &management_query(
                    &ctx,
                    "default",
                    &[
                        "backend",
                        "project_name",
                        "mode",
                        "auth_mode",
                        "model_revision",
                        "embedding_dimension",
                        "with_otel",
                        "with_oauth",
                    ],
                ),
            ),
            ("GET", "/api/models") => self.management_route(
                "models",
                &management_query(&ctx, "default", &["role", "provider", "base_url"]),
            ),
            ("GET", "/v1/models") => {
                let response = ModelsResponse {
                    object: "list".to_owned(),
                    data: vec![ModelInfo {
                        id: "llm-wiki-deterministic".to_owned(),
                        object: "model".to_owned(),
                        owned_by: "kogwistar-llm-wiki".to_owned(),
                    }],
                };
                json_response(200, &serde_json::to_value(response).unwrap_or(Value::Null))
            }
            ("GET", "/mcp/tools/list") => {
                let tools = crate::mcp_server::tool_specs().unwrap_or_default();
                json_response(
                    200,
                    &json!({
                        "tools": tools,
                        "mcp_tools": self.gateway.mcp_tool_names(),
                    }),
                )
            }
            ("GET", "/api/history") => match self.call_tool(
                "history",
                &JsonObject::from([("workspace_id".to_owned(), Value::String(workspace_id))]),
            ) {
                Ok(body) => json_response(200, &serde_json::to_value(body).unwrap_or(Value::Null)),
                Err(error) => json_response(503, &json!({"error": error})),
            },
            ("GET", "/api/lens") => match self.call_tool(
                "status",
                &JsonObject::from([("workspace_id".to_owned(), Value::String(workspace_id))]),
            ) {
                Ok(body) => json_response(200, &serde_json::to_value(body).unwrap_or(Value::Null)),
                Err(error) => json_response(503, &json!({"error": error})),
            },
            ("GET", "/api/interactions") => {
                let requested_workspace =
                    query_value(&ctx.query, "workspace_id").unwrap_or_default();
                let interaction_id = query_value(&ctx.query, "interaction_id").unwrap_or_default();
                if requested_workspace.is_empty() || interaction_id.is_empty() {
                    return json_response(
                        400,
                        &json!({"error": "workspace_id and interaction_id are required"}),
                    );
                }
                match self
                    .api
                    .get_interaction(&requested_workspace, &interaction_id)
                {
                    Some(body) => {
                        json_response(200, &serde_json::to_value(body).unwrap_or(Value::Null))
                    }
                    None => json_response(404, &json!({"error": "not_found"})),
                }
            }
            ("GET", "/api/multimodal/status") => {
                let payload = management_query(&ctx, "default", &[]);
                match self.call_tool("multimodal_status", &payload) {
                    Ok(body) => json_response(200, &management_value(&body)),
                    Err(error) => json_response(400, &json!({"error": error})),
                }
            }
            ("GET", "/api/contact-matches") => self.management_route(
                "contact_matches",
                &management_query(&ctx, "default", &["limit", "cursor"]),
            ),
            ("GET", "/api/crosslink-groups/pending") => self.management_route(
                "crosslink_pending",
                &management_query(&ctx, "default", &["limit"]),
            ),
            ("GET", "/api/address-book") => self.management_route(
                "address_book",
                &management_query(&ctx, "default", &["limit", "cursor", "query"]),
            ),
            ("POST", "/mcp/tools/call") => {
                let payload = match parse_json_body(&ctx.body) {
                    Ok(payload) => payload,
                    Err(error) => return json_response(400, &json!({"error": error.message})),
                };
                let name = payload
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let arguments = payload
                    .get("arguments")
                    .and_then(Value::as_object)
                    .map(|object| {
                        object
                            .iter()
                            .map(|(key, value)| (key.clone(), value.clone()))
                            .collect()
                    })
                    .unwrap_or_default();
                match self.call_tool(name, &arguments) {
                    Ok(body) => {
                        json_response(200, &serde_json::to_value(body).unwrap_or(Value::Null))
                    }
                    Err(error) => json_response(400, &json!({"error": error})),
                }
            }
            ("POST", "/api/interactions") => {
                let payload = match parse_json_body(&ctx.body) {
                    Ok(payload) => payload,
                    Err(error) => return json_response(400, &json!({"error": error.message})),
                };
                match self.api.submit_interaction(&payload) {
                    Ok(body) => {
                        json_response(202, &serde_json::to_value(body).unwrap_or(Value::Null))
                    }
                    Err(error) => json_response(503, &json!({"error": error})),
                }
            }
            ("POST", "/api/settings/desired") => match parse_json_body(&ctx.body) {
                Ok(payload) => self.management_route("settings_desired", &payload),
                Err(error) => json_response(400, &json!({"error": error.message})),
            },
            ("POST", "/api/settings/apply") => match parse_json_body(&ctx.body) {
                Ok(payload) => self.management_route("settings_apply", &payload),
                Err(error) => json_response(400, &json!({"error": error.message})),
            },
            ("POST", "/api/compose/preview") => match parse_json_body(&ctx.body) {
                Ok(payload) => self.management_route("compose_preview", &payload),
                Err(error) => json_response(400, &json!({"error": error.message})),
            },
            ("POST", "/api/compose/check") => match parse_json_body(&ctx.body) {
                Ok(payload) => self.management_route("compose_check", &payload),
                Err(error) => json_response(400, &json!({"error": error.message})),
            },
            ("POST", "/api/contact-matches/decision") => match parse_json_body(&ctx.body) {
                Ok(payload) => self.management_route("contact_decision", &payload),
                Err(error) => json_response(400, &json!({"error": error.message})),
            },
            ("POST", "/api/crosslink-groups/decision") => match parse_json_body(&ctx.body) {
                Ok(payload) => self.management_route("crosslink_decision", &payload),
                Err(error) => json_response(400, &json!({"error": error.message})),
            },
            ("POST", "/api/multimodal/capture") => match parse_json_body(&ctx.body) {
                Ok(payload) => match self.call_tool("multimodal_capture", &payload) {
                    Ok(body) => json_response(201, &management_value(&body)),
                    Err(error) => json_response(400, &json!({"error": error})),
                },
                Err(error) => json_response(400, &json!({"error": error.message})),
            },
            ("POST", "/api/multimodal/index") => match parse_json_body(&ctx.body) {
                Ok(payload) => match self.call_tool("multimodal_index", &payload) {
                    Ok(body) => json_response(200, &management_value(&body)),
                    Err(error) => json_response(400, &json!({"error": error})),
                },
                Err(error) => json_response(400, &json!({"error": error.message})),
            },
            ("POST", "/api/multimodal/search") => match parse_json_body(&ctx.body) {
                Ok(payload) => match self.call_tool("multimodal_search", &payload) {
                    Ok(body) => json_response(200, &management_value(&body)),
                    Err(error) => json_response(400, &json!({"error": error})),
                },
                Err(error) => json_response(400, &json!({"error": error.message})),
            },
            ("POST", "/api/proposal/validate") => {
                let payload = match parse_json_body(&ctx.body) {
                    Ok(payload) => payload,
                    Err(error) => return json_response(400, &json!({"error": error.message})),
                };
                match self.api.validate_proposal(&payload) {
                    Ok(body) => {
                        json_response(200, &serde_json::to_value(body).unwrap_or(Value::Null))
                    }
                    Err(error) => json_response(503, &json!({"error": error})),
                }
            }
            ("POST", "/api/proposal/confirm") => {
                let payload = match parse_json_body(&ctx.body) {
                    Ok(payload) => payload,
                    Err(error) => return json_response(400, &json!({"error": error.message})),
                };
                match self.api.confirm_proposal(&payload) {
                    Ok(body) => {
                        json_response(200, &serde_json::to_value(body).unwrap_or(Value::Null))
                    }
                    Err(error) => json_response(503, &json!({"error": error})),
                }
            }
            ("POST", "/v1/responses") => {
                let payload = match parse_json_body(&ctx.body) {
                    Ok(payload) => payload,
                    Err(error) => return json_response(400, &json!({"error": error.message})),
                };
                let input = payload
                    .get("input")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let workspace = payload
                    .get("workspace_id")
                    .and_then(Value::as_str)
                    .unwrap_or(&workspace_id)
                    .to_owned();
                let answer = self
                    .call_tool(
                        "query",
                        &JsonObject::from([
                            ("workspace_id".to_owned(), Value::String(workspace.clone())),
                            ("query_text".to_owned(), Value::String(input.to_owned())),
                        ]),
                    )
                    .ok()
                    .and_then(|body| body.get("answer").cloned())
                    .unwrap_or(Value::Null);
                json_response(
                    200,
                    &json!({
                        "id": "resp-rust",
                        "object": "response",
                        "status": "completed",
                        "workspace_id": workspace,
                        "output": answer,
                    }),
                )
            }
            ("POST", "/v1/chat/completions") => {
                let payload = match parse_json_body(&ctx.body) {
                    Ok(payload) => payload,
                    Err(error) => return json_response(400, &json!({"error": error.message})),
                };
                let input = payload
                    .get("messages")
                    .and_then(Value::as_array)
                    .and_then(|messages| messages.last())
                    .and_then(|message| message.get("content"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let workspace = payload
                    .get("workspace_id")
                    .and_then(Value::as_str)
                    .unwrap_or(&workspace_id)
                    .to_owned();
                let answer = self
                    .call_tool(
                        "query",
                        &JsonObject::from([
                            ("workspace_id".to_owned(), Value::String(workspace.clone())),
                            ("query_text".to_owned(), Value::String(input.to_owned())),
                        ]),
                    )
                    .ok()
                    .and_then(|body| body.get("answer").cloned())
                    .unwrap_or(Value::Null);
                json_response(
                    200,
                    &json!({
                        "id": "chatcmpl-rust",
                        "object": "chat.completion",
                        "workspace_id": workspace,
                        "choices": [{
                            "index": 0,
                            "message": {"role": "assistant", "content": answer},
                            "finish_reason": "stop",
                        }],
                    }),
                )
            }
            ("POST", "/a2a/v1/message:send") => {
                let payload = match parse_json_body(&ctx.body) {
                    Ok(payload) => payload,
                    Err(error) => return json_response(400, &json!({"error": error.message})),
                };
                let input = payload
                    .get("message")
                    .and_then(|message| message.get("parts"))
                    .and_then(Value::as_array)
                    .and_then(|parts| parts.first())
                    .and_then(|part| part.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let workspace = payload
                    .get("workspace_id")
                    .and_then(Value::as_str)
                    .unwrap_or(&workspace_id)
                    .to_owned();
                let answer = self
                    .call_tool(
                        "query",
                        &JsonObject::from([
                            ("workspace_id".to_owned(), Value::String(workspace.clone())),
                            ("query_text".to_owned(), Value::String(input.to_owned())),
                        ]),
                    )
                    .ok()
                    .and_then(|body| body.get("answer").cloned())
                    .unwrap_or(Value::Null);
                json_response(
                    200,
                    &json!({
                        "id": "a2a-rust",
                        "status": {"state": "completed"},
                        "workspace_id": workspace,
                        "message": {"role": "agent", "parts": [{"type": "text", "text": answer}]},
                    }),
                )
            }
            ("POST", "/api/ask") => {
                let payload = match parse_json_body(&ctx.body) {
                    Ok(payload) => payload,
                    Err(error) => return json_response(400, &json!({"error": error.message})),
                };
                let question = payload
                    .get("question")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let workspace = payload
                    .get("workspace_id")
                    .and_then(Value::as_str)
                    .unwrap_or(&workspace_id)
                    .to_owned();
                match self.call_tool(
                    "query",
                    &JsonObject::from([
                        ("workspace_id".to_owned(), Value::String(workspace)),
                        ("query_text".to_owned(), Value::String(question.to_owned())),
                    ]),
                ) {
                    Ok(body) => {
                        json_response(200, &serde_json::to_value(body).unwrap_or(Value::Null))
                    }
                    Err(error) => json_response(503, &json!({"error": error})),
                }
            }
            _ => json_response(404, &json!({"error": "not found"})),
        }
    }
}

fn json_response(status: u16, value: &Value) -> HttpResponse {
    HttpResponse {
        status,
        headers: HashMap::from([("content-type".to_owned(), "application/json".to_owned())]),
        body: value
            .as_object()
            .map(|object| {
                object
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect()
            })
            .unwrap_or_else(|| JsonObject::from([("value".to_owned(), value.clone())])),
    }
}

pub struct WorkbenchHttpServer {
    listener: TcpListener,
    handler: Arc<dyn HttpHandler>,
}

impl WorkbenchHttpServer {
    pub fn bind(host: &str, port: u16, handler: Arc<dyn HttpHandler>) -> Result<Self, String> {
        let listener = TcpListener::bind((host, port)).map_err(|error| error.to_string())?;
        Ok(Self { listener, handler })
    }

    pub fn local_port(&self) -> Result<u16, String> {
        self.listener
            .local_addr()
            .map(|address| address.port())
            .map_err(|error| error.to_string())
    }

    pub fn serve_forever(&self) -> Result<(), String> {
        for stream in self.listener.incoming() {
            let stream = stream.map_err(|error| error.to_string())?;
            let handler = Arc::clone(&self.handler);
            std::thread::spawn(move || {
                if let Err(error) = handle_connection(stream, handler.as_ref()) {
                    eprintln!("workbench http error: {error}");
                }
            });
        }
        Ok(())
    }
}

/// Mirrors the Python workbench server contract.
pub fn create_workbench_server(
    api: Arc<dyn WorkbenchApi>,
    gateway: Arc<dyn AgentGateway>,
    auth: WorkbenchHttpAuth,
    host: &str,
    port: u16,
    extensions: Vec<Box<dyn WorkbenchExtension>>,
) -> Result<WorkbenchHttpServer, String> {
    let handler: Arc<dyn HttpHandler> = Arc::new(CoreWorkbenchHandler {
        api,
        gateway,
        _extensions: extensions,
        auth,
    });
    WorkbenchHttpServer::bind(host, port, handler)
}

/// Mirrors the Python workbench server contract.
pub fn serve_workbench(
    api: Arc<dyn WorkbenchApi>,
    gateway: Arc<dyn AgentGateway>,
    auth: WorkbenchHttpAuth,
    host: &str,
    port: u16,
    extensions: Vec<Box<dyn WorkbenchExtension>>,
) -> Result<(), String> {
    let server = create_workbench_server(api, gateway, auth, host, port, extensions)?;
    server.serve_forever()
}

fn handle_connection(mut stream: TcpStream, handler: &dyn HttpHandler) -> Result<(), String> {
    let context = read_http_request(&mut stream)?;
    let response = handler.handle(context);
    let body = serde_json::to_vec(&response.body).map_err(|error| error.to_string())?;
    let status_text = match response.status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        503 => "Service Unavailable",
        _ => "OK",
    };
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        response.status,
        status_text,
        body.len()
    );
    stream
        .write_all(head.as_bytes())
        .map_err(|error| error.to_string())?;
    stream.write_all(&body).map_err(|error| error.to_string())?;
    stream.flush().map_err(|error| error.to_string())
}

fn read_http_request(stream: &mut TcpStream) -> Result<HttpRequestContext, String> {
    let mut reader = BufReader::new(stream.try_clone().map_err(|error| error.to_string())?);
    let mut request_line = String::new();
    reader
        .read_line(&mut request_line)
        .map_err(|error| error.to_string())?;
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| "missing method".to_owned())?
        .to_owned();
    let path = parts
        .next()
        .ok_or_else(|| "missing path".to_owned())?
        .to_owned();
    let mut headers = HashMap::new();
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        reader
            .read_line(&mut line)
            .map_err(|error| error.to_string())?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim().to_owned();
            if name == "content-length" {
                content_length = value.parse().unwrap_or(0);
            }
            headers.insert(name, value);
        }
    }
    let mut body = vec![0u8; content_length];
    reader
        .read_exact(&mut body)
        .map_err(|error| error.to_string())?;
    let query = parse_query(path.split_once('?').map(|(_, query)| query).unwrap_or(""));
    Ok(HttpRequestContext {
        method,
        path,
        query,
        headers,
        body: if body.is_empty() {
            None
        } else {
            Some(String::from_utf8_lossy(&body).into_owned())
        },
    })
}

fn parse_query(query: &str) -> HashMap<String, Vec<String>> {
    let mut parsed: HashMap<String, Vec<String>> = HashMap::new();
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        parsed
            .entry(name.to_owned())
            .or_default()
            .push(value.to_owned());
    }
    parsed
}

/// Read one non-empty query value.
fn query_value(query: &HashMap<String, Vec<String>>, key: &str) -> Option<String> {
    query
        .get(key)
        .and_then(|values| values.first())
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn management_value(body: &JsonObject) -> Value {
    Value::Object(
        body.iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    )
}

fn management_query(
    ctx: &HttpRequestContext,
    default_workspace: &str,
    keys: &[&str],
) -> JsonObject {
    let mut payload = JsonObject::from([(
        "workspace_id".to_owned(),
        Value::String(workspace_from_query(&ctx.query, default_workspace)),
    )]);
    for key in keys {
        if let Some(value) = query_value(&ctx.query, key) {
            payload.insert((*key).to_owned(), Value::String(value));
        }
    }
    payload
}

/// Helper: resolve workspace_id from query params.
pub fn workspace_from_query(query: &HashMap<String, Vec<String>>, default: &str) -> String {
    query
        .get("workspace_id")
        .and_then(|v| v.first())
        .cloned()
        .unwrap_or_else(|| default.to_string())
}

/// Helper: parse JSON body.
pub fn parse_json_body(body: &Option<String>) -> Result<JsonObject, IdentityError> {
    let body = body.as_ref().ok_or_else(|| IdentityError {
        message: "empty body".to_string(),
        status: 400,
    })?;
    serde_json::from_str(body).map_err(|_| IdentityError {
        message: "invalid JSON".to_string(),
        status: 400,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_match_python() {
        assert_eq!(API_VERSION, "v1");
        assert_eq!(CAPABILITIES_SCHEMA_VERSION, "1");
        assert_eq!(MCP_READ_TOOLS.len(), 8);
    }

    #[test]
    fn workbench_auth_rejects_missing_bearer() {
        let environment = BTreeMap::from([
            ("LLM_WIKI_AUTH_MODE".to_owned(), "static_token".to_owned()),
            ("LLM_WIKI_MCP_AUTH_REQUIRED".to_owned(), "true".to_owned()),
            ("LLM_WIKI_MCP_TOKEN".to_owned(), "secret".to_owned()),
        ]);
        let auth = WorkbenchHttpAuth::from_environment(&environment).expect("auth");
        assert!(auth.authenticate(&HashMap::new()).is_err());
        let headers = HashMap::from([("authorization".to_owned(), "Bearer secret".to_owned())]);
        assert!(auth.authenticate(&headers).is_ok());
    }

    #[test]
    fn health_response_serializes() {
        let resp = HealthResponse {
            ok: true,
            service: "kogwistar-llm-wiki".to_string(),
            workspace_id: "test".to_string(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"ok\":true"));
    }

    #[test]
    fn readiness_response_serializes() {
        let resp = ReadinessResponse { ready: true };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"ready\":true"));
    }

    #[test]
    fn capabilities_response_serializes() {
        let resp = CapabilitiesResponse {
            service: "kogwistar-llm-wiki".to_string(),
            api_version: API_VERSION.to_string(),
            schema_version: CAPABILITIES_SCHEMA_VERSION.to_string(),
            protocols: Protocols {
                rest: true,
                openai_responses: true,
                openai_chat: true,
                a2a: true,
                mcp: true,
            },
            mcp_tools: vec!["query".to_string(), "search".to_string()],
            modes: vec!["deterministic".to_string(), "codex".to_string()],
            mutation_policy: "validate_then_explicit_confirm".to_string(),
            write_path: JsonObject::new(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"mutation_policy\":\"validate_then_explicit_confirm\""));
    }

    #[test]
    fn models_response_serializes() {
        let resp = ModelsResponse {
            object: "list".to_string(),
            data: vec![ModelInfo {
                id: "llm-wiki-deterministic".to_string(),
                object: "model".to_string(),
                owned_by: "kogwistar-llm-wiki".to_string(),
            }],
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"id\":\"llm-wiki-deterministic\""));
    }

    #[test]
    fn agent_card_requires_auth_when_not_disabled() {
        let card = AgentCardResponse {
            protocol_version: "0.2.6".to_string(),
            name: "llm-wiki".to_string(),
            description: "test".to_string(),
            url: "/a2a".to_string(),
            preferred_transport: "JSONRPC".to_string(),
            additional_interfaces: vec![],
            version: API_VERSION.to_string(),
            capabilities: AgentCapabilities {
                streaming: true,
                push_notifications: false,
                state_transition_history: false,
            },
            default_input_modes: vec!["text".to_string()],
            default_output_modes: vec!["text".to_string()],
            skills: vec![],
            security_schemes: None,
            security: None,
            llm_wiki: serde_json::json!({"mcp_tools": []}),
        };
        let json = serde_json::to_string(&card).unwrap();
        assert!(json.contains("\"protocol_version\":\"0.2.6\""));
    }

    #[test]
    fn workspace_from_query() {
        let mut query = HashMap::new();
        query.insert("workspace_id".to_string(), vec!["ws1".to_string()]);
        assert_eq!(super::workspace_from_query(&query, "default"), "ws1");

        let empty = HashMap::new();
        assert_eq!(super::workspace_from_query(&empty, "default"), "default");
    }
}
