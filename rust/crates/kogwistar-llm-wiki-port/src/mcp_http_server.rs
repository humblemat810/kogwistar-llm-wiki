//! Minimal blocking HTTP server that exposes the MCP transport over TCP.
//!
//! Mirrors the Python Streamable HTTP MCP session contract: initialize,
//! tools/list, tools/call over POST /mcp with JSON-RPC bodies.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};

use serde_json::Value;

use crate::mcp_auth::{auth_mode, authenticate_bearer, build_mcp_auth, McpAuthSettings};
use crate::mcp_server::{handle_stdio_message_with_context, McpCallContext, McpGateway};

const SESSION_HEADER: &str = "mcp-session-id";

pub struct HttpServerConfig {
    pub host: String,
    pub port: u16,
}

#[derive(Clone, Debug, Default)]
pub struct McpHttpAuth {
    settings: Option<McpAuthSettings>,
    environment: BTreeMap<String, String>,
}

impl McpHttpAuth {
    pub fn from_environment(environment: &BTreeMap<String, String>) -> Result<Self, String> {
        let settings = build_mcp_auth(environment).map_err(|error| error.to_string())?;
        Ok(Self {
            settings,
            environment: environment.clone(),
        })
    }

    fn authenticate(&self, headers: &BTreeMap<String, String>) -> Result<McpCallContext, String> {
        let Some(_) = self.settings.as_ref() else {
            return Ok(McpCallContext::default());
        };
        let authorization = headers.get("authorization").map(String::as_str);
        let identity = authenticate_bearer(authorization, &self.environment)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "bearer token is required".to_owned())?;
        let mode = auth_mode(&self.environment);
        Ok(McpCallContext {
            identity: Some(identity.into_llm_wiki_identity(&mode)),
            trace_id: None,
            trace_context: None,
        })
    }
}

#[derive(Debug, Default)]
struct SessionRegistry {
    active: HashSet<String>,
    initialized: bool,
}

pub struct McpHttpServer {
    listener: Option<TcpListener>,
    config: HttpServerConfig,
    sessions: Arc<Mutex<SessionRegistry>>,
    auth: McpHttpAuth,
    legacy_sessions: Arc<Mutex<HashMap<String, Sender<String>>>>,
}

#[derive(Debug, PartialEq)]
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

#[derive(Debug, PartialEq)]
pub struct HttpResponse {
    pub status: u16,
    pub content_type: &'static str,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl HttpResponse {
    pub fn json(status: u16, body: Value) -> Self {
        Self {
            status,
            content_type: "application/json",
            headers: Vec::new(),
            body: body.to_string(),
        }
    }

    fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
}

impl McpHttpServer {
    pub fn new(host: &str, port: u16) -> Self {
        Self {
            listener: None,
            config: HttpServerConfig {
                host: host.to_owned(),
                port,
            },
            sessions: Arc::new(Mutex::new(SessionRegistry::default())),
            auth: McpHttpAuth::default(),
            legacy_sessions: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn with_auth(mut self, auth: McpHttpAuth) -> Self {
        self.auth = auth;
        self
    }

    pub fn bind(&mut self) -> Result<u16, String> {
        let addr = format!("{}:{}", self.config.host, self.config.port);
        let listener = TcpListener::bind(&addr).map_err(|error| error.to_string())?;
        let port = listener
            .local_addr()
            .map_err(|error| error.to_string())?
            .port();
        self.listener = Some(listener);
        Ok(port)
    }

    /// Accept and handle HTTP connections indefinitely.
    /// Each connection is handled sequentially; the gateway persists across connections.
    pub fn serve_forever(&self, gateway: &dyn McpGateway) -> Result<(), String> {
        let listener = self
            .listener
            .as_ref()
            .ok_or_else(|| "listener not bound".to_owned())?;
        loop {
            match listener.accept() {
                Ok((stream, _peer)) => {
                    let request = read_request(&stream);
                    let response = match request {
                        Ok(request) => Some(handle_http_stateful(
                            &request,
                            gateway,
                            &self.sessions,
                            &self.auth,
                        )),
                        Err(error) => {
                            eprintln!("mcp http request error: {error}");
                            None
                        }
                    };
                    if let Some(response) = response {
                        let _ = write_response(&stream, &response);
                    }
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                }
                Err(error) => {
                    eprintln!("mcp http accept error: {error}");
                }
            }
        }
    }

    pub fn serve_forever_arc(&self, gateway: Arc<dyn McpGateway>) -> Result<(), String> {
        let listener = self
            .listener
            .as_ref()
            .ok_or_else(|| "listener not bound".to_owned())?;
        loop {
            let (stream, _peer) = listener
                .accept()
                .map_err(|error| format!("accept failed: {error}"))?;
            let gateway = Arc::clone(&gateway);
            let sessions = Arc::clone(&self.sessions);
            let auth = self.auth.clone();
            let legacy_sessions = Arc::clone(&self.legacy_sessions);
            std::thread::spawn(move || {
                if let Err(error) =
                    serve_connection_arc(stream, gateway, sessions, auth, legacy_sessions)
                {
                    eprintln!("mcp http connection error: {error}");
                }
            });
        }
    }

    pub fn port(&self) -> Option<u16> {
        self.listener
            .as_ref()
            .and_then(|listener| listener.local_addr().ok())
            .map(|addr| addr.port())
    }

    /// Serve exactly one connection and return the response body Value
    /// (if any) so tests can assert behavior without a full client.
    pub fn serve_one(&self, gateway: &dyn McpGateway) -> Result<Option<Value>, String> {
        let listener = self
            .listener
            .as_ref()
            .ok_or_else(|| "listener not bound".to_owned())?;
        let (stream, _peer) = listener
            .accept()
            .map_err(|error| format!("accept failed: {error}"))?;
        let request = read_request(&stream);
        let result = match request {
            Ok(request) => {
                let response = handle_http_stateful(&request, gateway, &self.sessions, &self.auth);
                let parsed = if response.body.is_empty() {
                    Ok(None)
                } else {
                    serde_json::from_str(&response.body)
                        .map(Some)
                        .map_err(|error| format!("bad json: {error}"))
                };
                let _ = write_response(&stream, &response);
                let _ = stream.shutdown(std::net::Shutdown::Both);
                parsed
            }
            Err(error) => {
                let _ = stream.shutdown(std::net::Shutdown::Both);
                Err(error)
            }
        };
        result
    }
}

pub fn read_request(stream: &TcpStream) -> Result<HttpRequest, String> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    reader
        .read_line(&mut request_line)
        .map_err(|error| format!("read request line: {error}"))?;
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| "missing method".to_owned())?
        .to_owned();
    let path = parts
        .next()
        .ok_or_else(|| "missing path".to_owned())?
        .to_owned();

    let mut content_length = 0usize;
    let mut headers = BTreeMap::new();
    loop {
        let mut line = String::new();
        reader
            .read_line(&mut line)
            .map_err(|error| format!("read header: {error}"))?;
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
        .map_err(|error| format!("read body: {error}"))?;
    let body = String::from_utf8(body).map_err(|error| format!("utf8 body: {error}"))?;

    Ok(HttpRequest {
        method,
        path,
        headers,
        body,
    })
}

pub fn write_response(stream: &TcpStream, response: &HttpResponse) -> Result<(), String> {
    let status_text = match response.status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        415 => "Unsupported Media Type",
        _ => "OK",
    };
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        response.status,
        status_text,
        response.content_type,
        response.body.len()
    );
    for (name, value) in &response.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let mut stream = stream;
    stream
        .write_all(head.as_bytes())
        .map_err(|error| format!("write head: {error}"))?;
    stream
        .write_all(response.body.as_bytes())
        .map_err(|error| format!("write body: {error}"))?;
    stream.flush().map_err(|error| format!("flush: {error}"))?;
    Ok(())
}

/// Route an MCP HTTP request to the stdio handler and wrap the JSON-RPC
/// response in an HTTP response.
pub fn handle_http(request: &HttpRequest, gateway: &dyn McpGateway) -> HttpResponse {
    let sessions = Mutex::new(SessionRegistry::default());
    handle_http_stateful(request, gateway, &sessions, &McpHttpAuth::default())
}

fn handle_http_stateful(
    request: &HttpRequest,
    gateway: &dyn McpGateway,
    sessions: &Mutex<SessionRegistry>,
    auth: &McpHttpAuth,
) -> HttpResponse {
    if request.path != "/mcp" {
        return HttpResponse::json(404, serde_json::json!({"error": "not found"}));
    }
    if request.method == "DELETE" {
        let mut registry = sessions.lock().expect("session lock poisoned");
        if !registry.initialized {
            return HttpResponse::json(
                405,
                serde_json::json!({"error": "session termination not supported"}),
            );
        }
        let Some(requested) = request.headers.get(SESSION_HEADER) else {
            return HttpResponse::json(400, serde_json::json!({"error": "missing session id"}));
        };
        if !registry.active.remove(requested) {
            return HttpResponse::json(
                404,
                serde_json::json!({"error": "invalid or expired session id"}),
            );
        }
        return HttpResponse::json(200, Value::Null).with_header(SESSION_HEADER, requested);
    }
    if request.method != "POST" {
        return HttpResponse::json(405, serde_json::json!({"error": "method not allowed"}))
            .with_header("Allow", "POST, DELETE");
    }
    if let Some(content_type) = request.headers.get("content-type") {
        if !content_type
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .eq_ignore_ascii_case("application/json")
        {
            return HttpResponse::json(
                415,
                serde_json::json!({"error": "content type must be application/json"}),
            );
        }
    }
    if let Some(accept) = request.headers.get("accept") {
        let accepts_json = accept
            .split(',')
            .map(|value| value.split(';').next().unwrap_or_default().trim())
            .any(|value| {
                value.eq_ignore_ascii_case("application/json")
                    || value == "application/*"
                    || value == "*/*"
            });
        if !accepts_json {
            return HttpResponse::json(
                406,
                serde_json::json!({"error": "client must accept application/json"}),
            );
        }
    }
    let body: Value = match serde_json::from_str(&request.body) {
        Ok(value) => value,
        Err(error) => {
            return HttpResponse::json(
                400,
                serde_json::json!({"error": format!("bad json: {error}")}),
            )
        }
    };
    let method = body
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let is_initialization = method == "initialize";
    let is_modern = request
        .headers
        .get("mcp-protocol-version")
        .is_some_and(|version| version == "2026-07-28");
    let mut registry = sessions.lock().expect("session lock poisoned");
    let response_session = if is_modern {
        None
    } else if is_initialization {
        let session = match request.headers.get(SESSION_HEADER) {
            Some(requested) => {
                if !registry.active.contains(requested) {
                    return HttpResponse::json(
                        404,
                        serde_json::json!({"error": "invalid or expired session id"}),
                    );
                }
                requested.to_owned()
            }
            None => {
                let created = uuid::Uuid::new_v4().to_string();
                registry.active.insert(created.clone());
                created
            }
        };
        registry.initialized = true;
        Some(session)
    } else {
        match validate_session(&registry, request.headers.get(SESSION_HEADER)) {
            Ok(session) => session,
            Err((status, message)) => {
                return HttpResponse::json(status, serde_json::json!({"error": message}));
            }
        }
    };
    drop(registry);

    let mut context = if matches!(method, "tools/list" | "tools/call") {
        match auth.authenticate(&request.headers) {
            Ok(context) => context,
            Err(message) => {
                let mut response = HttpResponse::json(
                    401,
                    serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": body.get("id").cloned().unwrap_or(Value::Null),
                        "error": {"code": -32001, "message": message},
                    }),
                );
                if let Some(session) = response_session.as_ref() {
                    response = response.with_header(SESSION_HEADER, session);
                }
                return response;
            }
        }
    } else {
        McpCallContext::default()
    };
    context.trace_id = request.headers.get("x-trace-id").cloned();
    // The legacy x-trace-id identifier stays authoritative; the W3C context is
    // additive and is ignored when the headers are malformed.
    context.trace_context = crate::w3c_trace::parse_trace_context_headers(
        &request
            .headers
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<Vec<_>>(),
    );

    let response = match handle_stdio_message_with_context(&body, gateway, &context) {
        Ok(Some(response)) => HttpResponse::json(200, response),
        Ok(None) => HttpResponse::json(202, serde_json::json!({})),
        Err(error) => HttpResponse::json(500, serde_json::json!({"error": error.to_string()})),
    };
    match response_session {
        Some(session) => response.with_header(SESSION_HEADER, &session),
        None => response,
    }
}

fn serve_connection_arc(
    mut stream: TcpStream,
    gateway: Arc<dyn McpGateway>,
    sessions: Arc<Mutex<SessionRegistry>>,
    auth: McpHttpAuth,
    legacy_sessions: Arc<Mutex<HashMap<String, Sender<String>>>>,
) -> Result<(), String> {
    let request = read_request(&stream)?;
    if request.method == "GET" && request.path == "/sse" {
        return serve_legacy_sse(stream, legacy_sessions);
    }
    if request.method == "POST"
        && (request.path == "/messages" || request.path.starts_with("/messages?"))
    {
        let response = handle_legacy_message(&request, gateway.as_ref(), &auth, &legacy_sessions)?;
        write_http_response(&mut stream, &response)?;
        return Ok(());
    }
    let response = handle_http_stateful(&request, gateway.as_ref(), sessions.as_ref(), &auth);
    write_http_response(&mut stream, &response)
}

fn serve_legacy_sse(
    mut stream: TcpStream,
    sessions: Arc<Mutex<HashMap<String, Sender<String>>>>,
) -> Result<(), String> {
    let session_id = uuid::Uuid::new_v4().to_string();
    let (sender, receiver) = mpsc::channel::<String>();
    sessions
        .lock()
        .expect("legacy session lock poisoned")
        .insert(session_id.clone(), sender);
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\nevent: endpoint\ndata: /messages?session_id={session_id}\n\n"
    );
    stream
        .write_all(head.as_bytes())
        .map_err(|error| error.to_string())?;
    stream.flush().map_err(|error| error.to_string())?;
    while let Ok(message) = receiver.recv() {
        let event = format!("event: message\ndata: {message}\n\n");
        if stream
            .write_all(event.as_bytes())
            .and_then(|_| stream.flush())
            .is_err()
        {
            break;
        }
    }
    sessions
        .lock()
        .expect("legacy session lock poisoned")
        .remove(&session_id);
    Ok(())
}

fn handle_legacy_message(
    request: &HttpRequest,
    gateway: &dyn McpGateway,
    auth: &McpHttpAuth,
    sessions: &Mutex<HashMap<String, Sender<String>>>,
) -> Result<HttpResponse, String> {
    let session_id = request
        .path
        .split_once('?')
        .and_then(|(_, query)| {
            query.split('&').find_map(|pair| {
                let (name, value) = pair.split_once('=')?;
                (name == "session_id").then_some(value.to_owned())
            })
        })
        .ok_or_else(|| "missing legacy session id".to_owned())?;
    let sender = sessions
        .lock()
        .expect("legacy session lock poisoned")
        .get(&session_id)
        .cloned()
        .ok_or_else(|| "invalid or expired legacy session id".to_owned())?;
    let body: Value =
        serde_json::from_str(&request.body).map_err(|error| format!("bad json: {error}"))?;
    let method = body
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut context = if matches!(method, "tools/list" | "tools/call") {
        auth.authenticate(&request.headers)
            .map_err(|error| error.to_string())?
    } else {
        McpCallContext::default()
    };
    context.trace_id = request.headers.get("x-trace-id").cloned();
    if let Some(response) = handle_stdio_message_with_context(&body, gateway, &context)
        .map_err(|error| error.to_string())?
    {
        sender
            .send(response.to_string())
            .map_err(|_| "legacy SSE session closed".to_owned())?;
    }
    Ok(HttpResponse::json(202, serde_json::json!({})))
}

fn write_http_response(stream: &mut TcpStream, response: &HttpResponse) -> Result<(), String> {
    write_response(stream, response)
}

fn validate_session(
    registry: &SessionRegistry,
    requested: Option<&String>,
) -> Result<Option<String>, (u16, &'static str)> {
    if !registry.initialized {
        return match requested {
            Some(_) => Err((404, "invalid or expired session id")),
            None => Ok(None),
        };
    }
    if registry.active.is_empty() {
        return Err((404, "invalid or expired session id"));
    }
    let Some(requested) = requested else {
        return Err((400, "missing session id"));
    };
    if !registry.active.contains(requested) {
        return Err((404, "invalid or expired session id"));
    }
    Ok(Some(requested.to_owned()))
}
