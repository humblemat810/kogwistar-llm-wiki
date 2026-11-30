//! Minimal blocking HTTP server that exposes the MCP transport over TCP.
//!
//! Mirrors the Python Streamable HTTP MCP session contract: initialize,
//! tools/list, tools/call over POST /mcp with JSON-RPC bodies.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;

use serde_json::Value;

use crate::mcp_server::{handle_stdio_message, McpGateway};

const SESSION_HEADER: &str = "mcp-session-id";

pub struct HttpServerConfig {
    pub host: String,
    pub port: u16,
}

#[derive(Clone, Debug, PartialEq)]
enum SessionState {
    Inactive,
    Active(String),
    Terminated,
}

pub struct McpHttpServer {
    listener: Option<TcpListener>,
    config: HttpServerConfig,
    session: Mutex<SessionState>,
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
            session: Mutex::new(SessionState::Inactive),
        }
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
                        Ok(request) => Some(handle_http_stateful(&request, gateway, &self.session)),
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
                let response = handle_http_stateful(&request, gateway, &self.session);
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
    let session = Mutex::new(SessionState::Inactive);
    handle_http_stateful(request, gateway, &session)
}

fn handle_http_stateful(
    request: &HttpRequest,
    gateway: &dyn McpGateway,
    session: &Mutex<SessionState>,
) -> HttpResponse {
    if request.path != "/mcp" {
        return HttpResponse::json(404, serde_json::json!({"error": "not found"}));
    }
    if request.method == "DELETE" {
        let mut state = session.lock().expect("session lock poisoned");
        if let Err((status, message)) = validate_session(request, &state) {
            return HttpResponse::json(status, serde_json::json!({"error": message}));
        }
        *state = SessionState::Terminated;
        return HttpResponse::json(200, Value::Null);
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
    let is_initialization = body.get("method").and_then(Value::as_str) == Some("initialize");
    let mut state = session.lock().expect("session lock poisoned");
    if is_initialization {
        match &*state {
            SessionState::Active(current) => {
                if let Some(requested) = request.headers.get(SESSION_HEADER) {
                    if requested != current {
                        return HttpResponse::json(
                            404,
                            serde_json::json!({"error": "invalid or expired session id"}),
                        );
                    }
                }
            }
            SessionState::Inactive | SessionState::Terminated => {
                *state = SessionState::Active(uuid::Uuid::new_v4().to_string());
            }
        }
    } else if let Err((status, message)) = validate_session(request, &state) {
        return HttpResponse::json(status, serde_json::json!({"error": message}));
    }
    let response_session = match &*state {
        SessionState::Active(session) => Some(session.clone()),
        SessionState::Inactive | SessionState::Terminated => None,
    };
    drop(state);

    let response = match handle_stdio_message(&body, gateway) {
        Ok(Some(response)) => HttpResponse::json(200, response),
        Ok(None) => HttpResponse::json(202, serde_json::json!({})),
        Err(error) => HttpResponse::json(500, serde_json::json!({"error": error.to_string()})),
    };
    match response_session {
        Some(session) => response.with_header(SESSION_HEADER, &session),
        None => response,
    }
}

fn validate_session(
    request: &HttpRequest,
    state: &SessionState,
) -> Result<(), (u16, &'static str)> {
    let SessionState::Active(active_session) = state else {
        return if matches!(state, SessionState::Terminated) {
            Err((404, "invalid or expired session id"))
        } else {
            Ok(())
        };
    };
    let Some(requested) = request.headers.get(SESSION_HEADER) else {
        return Err((400, "missing session id"));
    };
    if requested != active_session {
        return Err((404, "invalid or expired session id"));
    }
    Ok(())
}
