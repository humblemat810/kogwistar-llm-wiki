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
use crate::workbench::workbench_http::{
    serve_workbench, AgentGateway, TelemetrySink, WorkbenchApi, WorkbenchHttpAuth,
};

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

struct RuntimeWorkbenchApi;

impl WorkbenchApi for RuntimeWorkbenchApi {
    fn readiness(&self) -> JsonObject {
        JsonObject::from([
            ("ready".to_owned(), Value::Bool(true)),
            (
                "service".to_owned(),
                Value::String("kogwistar-llm-wiki".to_owned()),
            ),
        ])
    }

    fn close(&self) {}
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
        let workbench_gateway = Arc::new(RuntimeWorkbenchGateway { gateway });
        let host = invocation.first_argument("host").unwrap_or("127.0.0.1");
        let port: u16 = invocation
            .first_argument("port")
            .unwrap_or("8765")
            .parse()
            .map_err(|_| CliRuntimeError::InvalidChoice("port", "invalid".into()))?;
        serve_workbench(
            Arc::new(RuntimeWorkbenchApi),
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
        let workbench_api = Arc::new(RuntimeWorkbenchApi);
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
    use std::io::Cursor;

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
}
