use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::cli::{parse_cli_with_env, CliError};
use crate::cli_runtime::{run_cli, CliRuntimeError, InMemoryCliRuntime};
use crate::configuration::resource_authorizer::resource_authorizer_from_env_vars;
use crate::mcp_http_server::{McpHttpAuth, McpHttpServer};
use crate::mcp_runtime::InMemoryMcpGateway;
use crate::mcp_server::{dispatch, handle_stdio_message, tool_specs, McpGateway, McpServerError};
use crate::models::JsonObject;
use crate::workbench::management::ManagementError;
use crate::workbench::workbench_http::{
    serve_workbench, AgentGateway, TelemetrySink, WorkbenchApi, WorkbenchHttpAuth,
};
use crate::workbench::write_path::InMemoryWorkbenchWritePath;

#[derive(Debug)]
pub enum BinaryError {
    Cli(CliError),
    Runtime(CliRuntimeError),
    Mcp(McpServerError),
    Json(serde_json::Error),
    Io(std::io::Error),
}

impl std::fmt::Display for BinaryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cli(error) => write!(formatter, "{error:?}"),
            Self::Runtime(error) => write!(formatter, "{error}"),
            Self::Mcp(error) => write!(formatter, "{error}"),
            Self::Json(error) => write!(formatter, "{error}"),
            Self::Io(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for BinaryError {}

impl From<CliError> for BinaryError {
    fn from(value: CliError) -> Self {
        Self::Cli(value)
    }
}

impl From<CliRuntimeError> for BinaryError {
    fn from(value: CliRuntimeError) -> Self {
        Self::Runtime(value)
    }
}

impl From<McpServerError> for BinaryError {
    fn from(value: McpServerError) -> Self {
        Self::Mcp(value)
    }
}

impl From<serde_json::Error> for BinaryError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

impl From<std::io::Error> for BinaryError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

pub fn environment_from_pairs<I, K, V>(values: I) -> BTreeMap<String, String>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: AsRef<str>,
{
    values
        .into_iter()
        .map(|(key, value)| (key.as_ref().to_owned(), value.as_ref().to_owned()))
        .collect()
}

struct RuntimeWorkbenchApi {
    write_path: InMemoryWorkbenchWritePath,
}

impl Default for RuntimeWorkbenchApi {
    fn default() -> Self {
        Self::new(&BTreeMap::new())
    }
}

impl RuntimeWorkbenchApi {
    fn new(environment: &BTreeMap<String, String>) -> Self {
        Self::new_with_gateway(environment, Arc::new(InMemoryMcpGateway::default()))
    }

    fn new_with_gateway(
        environment: &BTreeMap<String, String>,
        gateway: Arc<InMemoryMcpGateway>,
    ) -> Self {
        let settings_path = environment
            .get("LLM_WIKI_SETTINGS_PATH")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                environment.get("KOGWISTAR_DATA_DIR").map(|path| {
                    std::path::PathBuf::from(path)
                        .join("settings")
                        .join("desired.json")
                })
            });
        let model_catalog = environment
            .get("LLM_WIKI_MODEL_CATALOG_JSON")
            .and_then(|raw| serde_json::from_str(raw).ok());
        Self {
            write_path: InMemoryWorkbenchWritePath::new(gateway.shared_runtime())
                .with_management_config(settings_path, model_catalog)
                .with_management_environment(environment.clone()),
        }
    }
}

impl WorkbenchApi for RuntimeWorkbenchApi {
    fn readiness(&self) -> JsonObject {
        let mut body = self.write_path.readiness();
        body.insert(
            "service".to_owned(),
            Value::String("kogwistar-llm-wiki".to_owned()),
        );
        body
    }

    fn close(&self) {
        self.write_path.close();
    }

    fn submit_interaction(&self, payload: &JsonObject) -> Result<JsonObject, String> {
        self.write_path.submit_interaction(payload)
    }

    fn get_interaction(&self, workspace_id: &str, interaction_id: &str) -> Option<JsonObject> {
        self.write_path
            .get_interaction(workspace_id, interaction_id)
    }

    fn validate_proposal(&self, payload: &JsonObject) -> Result<JsonObject, String> {
        self.write_path.validate_proposal(payload)
    }

    fn confirm_proposal(&self, payload: &JsonObject) -> Result<JsonObject, String> {
        self.write_path.confirm_proposal(payload)
    }

    fn write_path_capabilities(&self) -> JsonObject {
        self.write_path.write_path_capabilities()
    }

    fn management(
        &self,
        operation: &str,
        payload: &JsonObject,
    ) -> Result<JsonObject, ManagementError> {
        self.write_path.management(operation, payload)
    }
}

struct RuntimeWorkbenchGateway {
    gateway: Arc<InMemoryMcpGateway>,
}

impl AgentGateway for RuntimeWorkbenchGateway {
    fn mcp_tool_names(&self) -> Vec<String> {
        tool_specs()
            .unwrap_or_default()
            .into_iter()
            .map(|spec| spec.name)
            .collect()
    }

    fn telemetry(&self) -> Arc<dyn TelemetrySink> {
        Arc::new(RuntimeTelemetry)
    }

    fn call_mcp_tool(&self, name: &str, arguments: &JsonObject) -> Result<JsonObject, String> {
        let arguments = serde_json::to_value(arguments).map_err(|error| error.to_string())?;
        let result =
            dispatch(name, &arguments, self.gateway.as_ref()).map_err(|error| error.to_string())?;
        Ok(result
            .as_object()
            .map(|object| {
                object
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect()
            })
            .unwrap_or_default())
    }
}

struct RuntimeTelemetry;

impl TelemetrySink for RuntimeTelemetry {
    fn span(&self, _name: &str, _attributes: HashMap<String, String>) {}
}

fn ensure_resource_authorizer_supported(
    environment: &BTreeMap<String, String>,
) -> Result<(), CliRuntimeError> {
    let configured = resource_authorizer_from_env_vars(environment)
        .map_err(|error| CliRuntimeError::Io(error.to_string()))?;
    if configured.is_some() {
        return Err(CliRuntimeError::Io(
            "LLM_WIKI_RESOURCE_AUTHORIZER requires a Python callback and is unavailable in the pure Rust runtime"
                .to_owned(),
        ));
    }
    Ok(())
}

pub fn run_cli_binary(
    arguments: &[String],
    environment: &BTreeMap<String, String>,
) -> Result<Value, BinaryError> {
    let invocation = parse_cli_with_env(arguments, environment)?;
    ensure_resource_authorizer_supported(environment)?;
    if invocation.command == crate::cli::CliCommand::Workbench {
        let gateway = Arc::new(build_mcp_gateway(&invocation, environment)?);
        let workbench_gateway = Arc::new(RuntimeWorkbenchGateway {
            gateway: Arc::clone(&gateway),
        });
        let host = invocation.first_argument("host").unwrap_or("127.0.0.1");
        let port: u16 = invocation
            .first_argument("port")
            .unwrap_or("8765")
            .parse()
            .map_err(|_| CliRuntimeError::InvalidChoice("port", "invalid".into()))?;
        serve_workbench(
            Arc::new(RuntimeWorkbenchApi::new_with_gateway(environment, gateway)),
            workbench_gateway,
            WorkbenchHttpAuth::from_environment(environment).map_err(CliRuntimeError::Io)?,
            host,
            port,
            Vec::new(),
        )
        .map_err(CliRuntimeError::Io)?;
        return Ok(json!({"status": "stopped", "command": "workbench"}));
    }
    if invocation.command == crate::cli::CliCommand::Serve {
        let gateway = Arc::new(build_mcp_gateway(&invocation, environment)?);
        let workbench_gateway = Arc::new(RuntimeWorkbenchGateway {
            gateway: Arc::clone(&gateway),
        });
        let host = invocation.first_argument("host").unwrap_or("127.0.0.1");
        let workbench_port: u16 = invocation
            .first_argument("port")
            .unwrap_or("8765")
            .parse()
            .map_err(|_| CliRuntimeError::InvalidChoice("port", "invalid".into()))?;
        let workbench_api = Arc::new(RuntimeWorkbenchApi::new_with_gateway(
            environment,
            Arc::clone(&gateway),
        ));
        let workbench_auth =
            WorkbenchHttpAuth::from_environment(environment).map_err(CliRuntimeError::Io)?;
        let workbench_host = host.to_owned();
        std::thread::spawn(move || {
            if let Err(error) = serve_workbench(
                workbench_api,
                workbench_gateway,
                workbench_auth,
                &workbench_host,
                workbench_port,
                Vec::new(),
            ) {
                eprintln!("workbench server error: {error}");
            }
        });
        let mcp_port: u16 = invocation
            .first_argument("mcp_port")
            .unwrap_or("8780")
            .parse()
            .map_err(|_| CliRuntimeError::InvalidChoice("mcp_port", "invalid".into()))?;
        let auth = McpHttpAuth::from_environment(environment).map_err(CliRuntimeError::Io)?;
        let mut server = McpHttpServer::new(host, mcp_port).with_auth(auth);
        let _bound_port = server.bind().map_err(CliRuntimeError::Io)?;
        let gateway: Arc<dyn McpGateway> = gateway;
        loop {
            if let Err(error) = server.serve_forever_arc(Arc::clone(&gateway)) {
                eprintln!("mcp http server error: {error}");
            }
        }
    }
    if invocation.command == crate::cli::CliCommand::Mcp {
        let transport = invocation.first_argument("transport").unwrap_or("stdio");
        if matches!(transport, "http" | "streamable-http") {
            let host = invocation.first_argument("host").unwrap_or("0.0.0.0");
            let port: u16 = invocation
                .first_argument("port")
                .unwrap_or("8780")
                .parse()
                .map_err(|_| CliRuntimeError::InvalidChoice("port", "invalid".into()))?;
            let auth = McpHttpAuth::from_environment(environment).map_err(CliRuntimeError::Io)?;
            let mut server = McpHttpServer::new(host, port).with_auth(auth);
            let _bound_port = server.bind().map_err(CliRuntimeError::Io)?;
            let gateway: Arc<dyn McpGateway> =
                Arc::new(build_mcp_gateway(&invocation, environment)?);
            loop {
                if let Err(error) = server.serve_forever_arc(Arc::clone(&gateway)) {
                    eprintln!("mcp http server error: {error}");
                }
            }
        }
        if transport != "stdio" {
            return Err(CliRuntimeError::InvalidChoice("transport", transport.to_owned()).into());
        }
        let mut stdin = std::io::stdin().lock();
        let mut stdout = std::io::stdout();
        let gateway = build_mcp_gateway(&invocation, environment)?;
        let requests = run_mcp_stdio_lines_with_gateway(&mut stdin, &mut stdout, &gateway)?;
        return Ok(json!({"requests": requests, "transport": "stdio"}));
    }
    let mut runtime = InMemoryCliRuntime::default();
    Ok(run_cli(&invocation, &mut runtime)?)
}

fn build_mcp_gateway(
    invocation: &crate::cli::CliInvocation,
    environment: &BTreeMap<String, String>,
) -> Result<InMemoryMcpGateway, CliRuntimeError> {
    let data_dir = invocation
        .settings
        .data_dir
        .clone()
        .or_else(|| environment.get("KOGWISTAR_DATA_DIR").cloned())
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let Some(data_dir) = data_dir else {
        return Ok(InMemoryMcpGateway::default());
    };
    let data_dir = PathBuf::from(data_dir);
    std::fs::create_dir_all(&data_dir).map_err(|error| CliRuntimeError::Io(error.to_string()))?;
    InMemoryMcpGateway::persistent(&data_dir.join("llm-wiki-rust-store.json"))
}

#[allow(clippy::unused_io_amount)]
pub fn run_mcp_stdio() -> Result<Value, BinaryError> {
    let mut stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    let requests = run_mcp_stdio_lines(&mut stdin, &mut stdout)?;
    Ok(json!({"requests": requests, "transport": "stdio"}))
}

pub fn run_mcp_stdio_lines<R, W>(input: &mut R, output: &mut W) -> Result<usize, BinaryError>
where
    R: BufRead,
    W: Write,
{
    let gateway = InMemoryMcpGateway::default();
    run_mcp_stdio_lines_with_gateway(input, output, &gateway)
}

pub fn run_mcp_stdio_lines_with_gateway<R, W>(
    input: &mut R,
    output: &mut W,
    gateway: &InMemoryMcpGateway,
) -> Result<usize, BinaryError>
where
    R: BufRead,
    W: Write,
{
    let mut count = 0usize;
    loop {
        let mut line = String::new();
        let bytes = input.read_line(&mut line)?;
        if bytes == 0 {
            break;
        }
        if line.trim().is_empty() {
            continue;
        }
        let message: Value = serde_json::from_str(line.trim())?;
        if let Some(response) = handle_stdio_message(&message, gateway)? {
            writeln!(output, "{response}")?;
        }
        count += 1;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lens_projection::{lens_id, RetrievalMode, SemanticLensRequest};
    use crate::workbench::workbench_http::create_workbench_server;
    use crate::workbench::write_path::lens_node;
    use std::io::{Cursor, Read, Write};
    use std::net::TcpStream;
    use std::thread;

    fn workbench_request(port: u16, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        let body = body.map(|value| value.to_string()).unwrap_or_default();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(request.as_bytes()).expect("write");
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).expect("read");
        let raw = String::from_utf8(raw).expect("utf8");
        let (head, body) = raw.split_once("\r\n\r\n").expect("response");
        let status = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .expect("status")
            .parse()
            .expect("status number");
        (status, serde_json::from_str(body).expect("json"))
    }

    #[test]
    fn cli_binary_runs_demo_without_python() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.md");
        std::fs::write(&source, "alpha beta").unwrap();
        let arguments = vec![
            "--data-dir".to_owned(),
            "data".to_owned(),
            "demo".to_owned(),
            "--workspace".to_owned(),
            "ws".to_owned(),
            "--source".to_owned(),
            source.to_string_lossy().replace('\\', "/"),
            "--vault".to_owned(),
            temp.path()
                .join("vault")
                .to_string_lossy()
                .replace('\\', "/"),
        ];
        let value = run_cli_binary(&arguments, &BTreeMap::new()).unwrap();
        assert_eq!(value["mode"], "demo-memory-single-process");
    }

    #[test]
    fn configured_python_resource_authorizer_fails_closed_in_pure_rust() {
        let environment = BTreeMap::from([(
            "LLM_WIKI_RESOURCE_AUTHORIZER".to_owned(),
            "example_resource:authorize".to_owned(),
        )]);
        let error =
            ensure_resource_authorizer_supported(&environment).expect_err("must fail closed");
        assert!(error
            .to_string()
            .contains("unavailable in the pure Rust runtime"));
    }

    #[test]
    fn mcp_binary_handles_initialize() {
        let mut input = Cursor::new(r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#.to_owned());
        let mut output = Vec::new();
        let count = run_mcp_stdio_lines(&mut input, &mut output).unwrap();
        let response: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(count, 1);
        assert_eq!(response["result"]["serverInfo"]["name"], "llm-wiki");
    }

    #[test]
    fn workbench_binary_serves_the_real_write_path() {
        let gateway = Arc::new(RuntimeWorkbenchGateway {
            gateway: Arc::new(InMemoryMcpGateway::default()),
        });
        let server = create_workbench_server(
            Arc::new(RuntimeWorkbenchApi::default()),
            gateway,
            WorkbenchHttpAuth::default(),
            "127.0.0.1",
            0,
            Vec::new(),
        )
        .expect("bind");
        let port = server.local_port().expect("port");
        thread::spawn(move || server.serve_forever().expect("serve"));

        let (status, capabilities) = workbench_request(port, "GET", "/api/capabilities", None);
        assert_eq!(status, 200);
        assert_eq!(capabilities["write_path"]["available"], true);
        assert_eq!(capabilities["write_path"]["edge_grounding"], true);

        let (status, interaction) = workbench_request(
            port,
            "POST",
            "/api/interactions",
            Some(json!({"workspace_id": "ws", "query_text": "hello"})),
        );
        assert_eq!(status, 202);
        let interaction_id = interaction["interaction_id"].as_str().expect("id");
        let (status, stored) = workbench_request(
            port,
            "GET",
            &format!("/api/interactions?workspace_id=ws&interaction_id={interaction_id}"),
            None,
        );
        assert_eq!(status, 200);
        assert_eq!(stored["status"], "pending");
    }

    #[test]
    fn workbench_api_shares_the_mcp_graph_runtime() {
        let gateway = Arc::new(InMemoryMcpGateway::default());
        let api = RuntimeWorkbenchApi::new_with_gateway(&BTreeMap::new(), Arc::clone(&gateway));
        dispatch(
            "ingest",
            &json!({"workspace_id": "shared", "source_uri": "https://example.com/shared.md", "title": "Shared", "raw_text": "shared evidence"}),
            gateway.as_ref(),
        )
        .expect("ingest");
        let documents = gateway
            .shared_runtime()
            .lock()
            .unwrap()
            .workspace_documents("shared");
        let node_id = lens_node(&documents[0].node, "shared").unwrap().id;
        let mut lens_request = SemanticLensRequest::new(
            "shared",
            ["default"],
            RetrievalMode::Auto,
            40,
            None,
            false,
            1,
            Vec::new(),
            Value::Null,
            None,
        )
        .unwrap();
        lens_request.max_edges = 80;
        lens_request.max_hyperedges = 12;
        let payload: JsonObject = serde_json::from_value(json!({
            "request": {"workspace_id": "shared"},
            "proposal": {"lens_id": lens_id(&lens_request), "source_watermark": Value::Null, "operation": "update", "target_ids": [node_id.clone()], "evidence_ids": [node_id]}
        })).unwrap();
        assert_eq!(api.validate_proposal(&payload).unwrap()["accepted"], true);
    }

    #[test]
    fn settings_snapshot_uses_the_injected_provider_environment() {
        let environment = BTreeMap::from([
            ("KOGWISTAR_PARSER_PROVIDER".to_owned(), "ollama".to_owned()),
            (
                "KOGWISTAR_PARSER_MODEL".to_owned(),
                "configured-model".to_owned(),
            ),
            (
                "KOGWISTAR_PARSER_BASE_URL".to_owned(),
                "https://user:secret@example.com/models?token=secret".to_owned(),
            ),
            ("LLM_WIKI_OTEL_ENABLED".to_owned(), "true".to_owned()),
        ]);
        let api = RuntimeWorkbenchApi::new(&environment);
        let snapshot = api
            .management(
                "settings",
                &JsonObject::from([("workspace_id".to_owned(), Value::String("ws".to_owned()))]),
            )
            .unwrap();
        assert_eq!(snapshot["effective"]["parser"]["provider"], "ollama");
        assert_eq!(snapshot["effective"]["parser"]["model"], "configured-model");
        assert_eq!(
            snapshot["effective"]["parser"]["base_url"],
            "https://example.com/models"
        );
        assert_eq!(snapshot["effective"]["otel"]["enabled"], true);
        assert!(!serde_json::to_string(&snapshot).unwrap().contains("secret"));
    }
}
