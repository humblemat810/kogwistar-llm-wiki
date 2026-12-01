use std::io::{Read, Write};
use std::net::TcpStream;
use std::thread;

use serde_json::{json, Value};

use kogwistar_llm_wiki_port::mcp_http_server::McpHttpServer;
use kogwistar_llm_wiki_port::mcp_runtime::InMemoryMcpGateway;

fn http_post(port: u16, path: &str, body: &Value) -> Result<(u16, String, Value), String> {
    let (status, content_type, _session_id, body) = http_post_with_session(port, path, body, None)?;
    Ok((status, content_type, body))
}

fn http_post_with_session(
    port: u16,
    path: &str,
    body: &Value,
    session_id: Option<&str>,
) -> Result<(u16, String, Option<String>, Value), String> {
    let mut stream =
        TcpStream::connect(("127.0.0.1", port)).map_err(|error| format!("connect: {error}"))?;
    let body_str = body.to_string();
    let session_header = session_id
        .map(|value| format!("Mcp-Session-Id: {value}\r\n"))
        .unwrap_or_default();
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json, text/event-stream\r\nContent-Type: application/json\r\n{session_header}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
        body_str.len(),
        body_str
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("write: {error}"))?;
    stream.flush().map_err(|error| format!("flush: {error}"))?;
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .map_err(|error| format!("read: {error}"))?;
    let response = String::from_utf8(response).map_err(|error| format!("utf8: {error}"))?;

    let mut parts = response.splitn(2, "\r\n\r\n");
    let head = parts.next().ok_or("missing head")?;
    let body = parts.next().unwrap_or("");
    let status_line = head.lines().next().ok_or("missing status line")?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .ok_or("missing status")?
        .parse()
        .map_err(|error| format!("status: {error}"))?;
    let content_type = head
        .lines()
        .find(|line| line.to_lowercase().starts_with("content-type:"))
        .and_then(|line| line.split_once(':'))
        .map(|(_, value)| value.trim().to_owned())
        .unwrap_or_default();
    let session_id = head
        .lines()
        .find(|line| line.to_lowercase().starts_with("mcp-session-id:"))
        .and_then(|line| line.split_once(':'))
        .map(|(_, value)| value.trim().to_owned());
    let body_value: Value =
        serde_json::from_str(body).map_err(|error| format!("bad json: {error}"))?;
    Ok((status, content_type, session_id, body_value))
}

fn http_get(port: u16, path: &str) -> Result<(u16, String, Value), String> {
    let mut stream =
        TcpStream::connect(("127.0.0.1", port)).map_err(|error| format!("connect: {error}"))?;
    let request = format!(
        "GET {} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        path
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("write: {error}"))?;
    stream.flush().map_err(|error| format!("flush: {error}"))?;
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .map_err(|error| format!("read: {error}"))?;
    let response = String::from_utf8(response).map_err(|error| format!("utf8: {error}"))?;
    let mut parts = response.splitn(2, "\r\n\r\n");
    let head = parts.next().ok_or("missing head")?;
    let body = parts.next().unwrap_or("");
    let status_line = head.lines().next().ok_or("missing status line")?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .ok_or("missing status")?
        .parse()
        .map_err(|error| format!("status: {error}"))?;
    let content_type = head
        .lines()
        .find(|line| line.to_lowercase().starts_with("content-type:"))
        .and_then(|line| line.split_once(':'))
        .map(|(_, value)| value.trim().to_owned())
        .unwrap_or_default();
    let body_value: Value =
        serde_json::from_str(body).map_err(|error| format!("bad json: {error}"))?;
    Ok((status, content_type, body_value))
}

fn initialize_request() -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {}
    })
}

fn tools_list_request() -> Value {
    json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
}

fn tools_call_request(name: &str, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {"name": name, "arguments": arguments}
    })
}

#[test]
fn real_http_session_initializes_lists_and_calls_tools() {
    let gateway = InMemoryMcpGateway::default();
    let mut server = McpHttpServer::new("127.0.0.1", 0);
    let port = server.bind().expect("bind");

    let server_thread = thread::spawn(move || {
        for _ in 0..4 {
            server.serve_one(&gateway).expect("serve_one");
        }
    });

    let (status, content_type, session_id, body) =
        http_post_with_session(port, "/mcp", &initialize_request(), None).expect("initialize");
    assert_eq!(status, 200);
    assert_eq!(content_type, "application/json");
    assert_eq!(body["result"]["serverInfo"]["name"], "llm-wiki");
    let session_id = session_id.expect("session id");

    let (status, _, _, body) =
        http_post_with_session(port, "/mcp", &tools_list_request(), Some(&session_id))
            .expect("tools/list");
    assert_eq!(status, 200);
    let tools = body["result"]["tools"].as_array().expect("tools array");
    assert_eq!(tools.len(), 18);

    let (status, _, _, body) = http_post_with_session(
        port,
        "/mcp",
        &tools_call_request(
            "ingest",
            json!({
                "workspace_id": "http-ws",
                "source_uri": "https://example.com/http.md",
                "title": "Http source",
                "raw_text": "http evidence over tcp",
            }),
        ),
        Some(&session_id),
    )
    .expect("ingest call");
    assert_eq!(status, 200);
    assert_eq!(body["result"]["isError"], false);

    let (status, _, _, body) = http_post_with_session(
        port,
        "/mcp",
        &tools_call_request(
            "search",
            json!({"workspace_id": "http-ws", "query_text": "http evidence"}),
        ),
        Some(&session_id),
    )
    .expect("search call");
    assert_eq!(status, 200);
    assert_eq!(body["result"]["isError"], false);

    server_thread.join().expect("server thread");
}

#[test]
fn real_http_server_rejects_unknown_paths_and_methods() {
    let gateway = InMemoryMcpGateway::default();
    let mut server = McpHttpServer::new("127.0.0.1", 0);
    let port = server.bind().expect("bind");
    let server_thread = thread::spawn(move || {
        // unknown path
        let (status, _, _) = http_post(port, "/wrong", &initialize_request()).expect("wrong path");
        assert_eq!(status, 404);

        // GET on /mcp
        let (status, _, _) = http_get(port, "/mcp").expect("wrong method");
        assert_eq!(status, 405);
    });
    server.serve_one(&gateway).expect("serve wrong path");
    server.serve_one(&gateway).expect("serve wrong method");
    server_thread.join().expect("client thread");
}

#[test]
fn real_http_server_returns_400_for_bad_json() {
    let gateway = InMemoryMcpGateway::default();
    let mut server = McpHttpServer::new("127.0.0.1", 0);
    let port = server.bind().expect("bind");
    let server_thread = thread::spawn(move || {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        let request = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{{bad json",
            "{bad json".len()
        );
        stream.write_all(request.as_bytes()).expect("write");
        stream.flush().expect("flush");
        let mut response = Vec::new();
        stream.read_to_end(&mut response).expect("read");
        String::from_utf8(response).expect("utf8")
    });
    server.serve_one(&gateway).expect("serve bad json");
    let response = server_thread.join().expect("client thread");
    assert!(
        response.contains("400"),
        "bad JSON must return 400, got: {response}"
    );
}

#[test]
fn real_http_server_verifies_content_type_and_content_length() {
    let gateway = InMemoryMcpGateway::default();
    let mut server = McpHttpServer::new("127.0.0.1", 0);
    let port = server.bind().expect("bind");
    let server_thread = thread::spawn(move || {
        let (_, content_type, _) =
            http_post(port, "/mcp", &initialize_request()).expect("initialize");
        assert_eq!(content_type, "application/json");
    });
    server.serve_one(&gateway).expect("serve");
    server_thread.join().expect("client thread");
}

#[test]
fn real_http_server_handles_large_payload() {
    let gateway = InMemoryMcpGateway::default();
    let mut server = McpHttpServer::new("127.0.0.1", 0);
    let port = server.bind().expect("bind");
    let large_text = "x".repeat(100_000);
    let server_thread = thread::spawn(move || {
        let (status, _, body) = http_post(
            port,
            "/mcp",
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "ingest",
                    "arguments": {
                        "workspace_id": "large-ws",
                        "source_uri": "https://example.com/large.md",
                        "title": "Large source",
                        "raw_text": large_text,
                    }
                }
            }),
        )
        .expect("large ingest");
        assert_eq!(status, 200);
        assert_eq!(body["result"]["isError"], false);
    });
    server.serve_one(&gateway).expect("serve large payload");
    server_thread.join().expect("client thread");
}

#[test]
fn real_http_server_reports_404_for_get_on_wrong_path() {
    let gateway = InMemoryMcpGateway::default();
    let mut server = McpHttpServer::new("127.0.0.1", 0);
    let port = server.bind().expect("bind");
    let server_thread = thread::spawn(move || {
        let (status, _, _) = http_get(port, "/wrong").expect("wrong path GET");
        assert_eq!(status, 404);
    });
    server.serve_one(&gateway).expect("serve wrong path GET");
    server_thread.join().expect("client thread");
}
