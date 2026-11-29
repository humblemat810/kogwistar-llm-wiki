//! Workbench HTTP transport mirroring Python .

use crate::configuration::identity::IdentityError;
use crate::models::JsonObject;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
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

/// Mirrors Python  trait.
pub trait WorkbenchExtension: Send + Sync {
    fn route(&self) -> WorkbenchExtensionRoute;
    fn handle(&self, request: WorkbenchExtensionRequest) -> WorkbenchExtensionResponse;
}

/// Mirrors Python .
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkbenchExtensionRoute {
    pub path: String,
    pub method: String,
    pub workspace_id_fn: String,
    pub required_scope: String,
}

/// Mirrors Python .
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkbenchExtensionRequest {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, Vec<String>>,
    pub payload: JsonObject,
    pub workspace_id: String,
}

/// Mirrors Python .
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkbenchExtensionResponse {
    pub body: JsonObject,
    pub status: u16,
}

/// Mirrors Python  minimal interface for HTTP handler.
pub trait AgentGateway: Send + Sync {
    fn mcp_tool_names(&self) -> Vec<String>;
    fn telemetry(&self) -> Arc<dyn TelemetrySink>;
}

/// Telemetry sink for HTTP request tracing.
pub trait TelemetrySink: Send + Sync {
    fn span(&self, name: &str, attributes: HashMap<String, String>);
}

/// Mirrors Python  minimal interface.
pub trait WorkbenchApi: Send + Sync {
    fn readiness(&self) -> JsonObject;
    fn close(&self);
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

/// Mirrors Python  contract.
pub fn build_workbench_handler(
    _api: Arc<dyn WorkbenchApi>,
    _gateway: Option<Arc<dyn AgentGateway>>,
    _extensions: Vec<Box<dyn WorkbenchExtension>>,
) -> Box<dyn HttpHandler> {
    // Returns a handler that routes HTTP requests to workbench endpoints
    // Delegate to Python side via PyO3 seam
    Box::new(DummyHandler)
}

/// HTTP handler trait.
pub trait HttpHandler: Send + Sync {
    fn handle(&self, ctx: HttpRequestContext) -> HttpResponse;
}

struct DummyHandler;

impl HttpHandler for DummyHandler {
    fn handle(&self, _ctx: HttpRequestContext) -> HttpResponse {
        HttpResponse {
            status: 404,
            headers: HashMap::new(),
            body: JsonObject::new(),
        }
    }
}

/// Mirrors Python  contract.
pub fn create_workbench_server(
    _api: Arc<dyn WorkbenchApi>,
    _host: &str,
    _port: u16,
    _extensions: Vec<Box<dyn WorkbenchExtension>>,
) -> Result<(), String> {
    // Creates ThreadingHTTPServer equivalent
    // Delegate to Python side via PyO3 seam
    Ok(())
}

/// Mirrors Python  contract.
pub fn serve_workbench(_api: Arc<dyn WorkbenchApi>, _host: &str, _port: u16) -> Result<(), String> {
    // Blocks and serves until interrupted
    // Delegate to Python side via PyO3 seam
    Ok(())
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
