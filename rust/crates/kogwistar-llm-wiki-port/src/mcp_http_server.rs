//! Minimal blocking HTTP server that exposes the MCP transport over TCP.
//!
//! Mirrors the Python streamable-HTTP MCP session contract: initialize,
//! tools/list, tools/call over POST /mcp with JSON-RPC bodies.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};

use serde_json::Value;

use crate::mcp_server::{handle_stdio_message, McpGateway};

pub struct HttpServerConfig {
    pub host: String,
    pub port: u16,
}

pub struct McpHttpServer {
    listener: Option<TcpListener>,
    config: HttpServerConfig,
}

#[derive(Debug, PartialEq)]
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub body: String,
}

#[derive(Debug, PartialEq)]
pub struct HttpResponse {
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
}

impl HttpResponse {
    pub fn json(status: u16, body: Value) -> Self {
        Self {
            status,
            content_type: "application/json",
            body: body.to_string(),
        }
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
                    match request {
                        Ok(request) => {
                            let response = handle_http(&request, gateway);
                            let _ = write_response(&stream, &response);
                        }
                        Err(error) => {
                            eprintln!("mcp http read error: {error}");
                        }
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
                let response = handle_http(&request, gateway);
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
            if name.trim().eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse().unwrap_or(0);
            }
        }
    }

    let mut body = vec![0u8; content_length];
    reader
        .read_exact(&mut body)
        .map_err(|error| format!("read body: {error}"))?;
    let body = String::from_utf8(body).map_err(|error| format!("utf8 body: {error}"))?;

    Ok(HttpRequest { method, path, body })
}

pub fn write_response(stream: &TcpStream, response: &HttpResponse) -> Result<(), String> {
    let status_text = match response.status {
        200 => "OK",
        202 => "Accepted",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "OK",
    };
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        response.status,
        status_text,
        response.content_type,
        response.body.len()
    );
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
    if request.path != "/mcp" {
        return HttpResponse::json(404, serde_json::json!({"error": "not found"}));
    }
    if request.method != "POST" {
        return HttpResponse::json(405, serde_json::json!({"error": "method not allowed"}));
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
    match handle_stdio_message(&body, gateway) {
        Ok(Some(response)) => HttpResponse::json(200, response),
        Ok(None) => HttpResponse::json(202, serde_json::json!({})),
        Err(error) => HttpResponse::json(500, serde_json::json!({"error": error.to_string()})),
    }
}
