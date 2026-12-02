use std::io::{Read, Write};
use std::net::TcpStream;
use std::thread;

use serde_json::{json, Value};

use kogwistar_llm_wiki_port::mcp_http_server::McpHttpServer;
use kogwistar_llm_wiki_port::mcp_runtime::InMemoryMcpGateway;

struct RawResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Value,
}

fn request(
    port: u16,
    method: &str,
    path: &str,
    body: Option<&Value>,
    headers: &[(&str, &str)],
) -> RawResponse {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let body = body.map(Value::to_string).unwrap_or_default();
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).expect("write head");
    stream.write_all(body.as_bytes()).expect("write body");
    stream.flush().expect("flush");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read");
    let raw = String::from_utf8(raw).expect("utf8");
    let (head, body) = raw.split_once("\r\n\r\n").expect("response split");
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .expect("status")
        .parse()
        .expect("status number");
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let body = if body.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str(body).expect("json body")
    };
    RawResponse {
        status,
        headers,
        body,
    }
}

fn initialize_body(protocol_version: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": protocol_version,
            "capabilities": {},
            "clientInfo": {"name": "rmp-session-test", "version": "1.0.0"},
        }
    })
}

fn header<'a>(response: &'a RawResponse, name: &str) -> Option<&'a str> {
    response
        .headers
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

#[test]
fn initialize_issues_session_and_enforces_session_lifecycle() {
    let gateway = InMemoryMcpGateway::default();
    let mut server = McpHttpServer::new("127.0.0.1", 0);
    let port = server.bind().expect("bind");
    let server_thread = thread::spawn(move || {
        for _ in 0..6 {
            server.serve_one(&gateway).expect("serve");
        }
    });

    let initialize = request(
        port,
        "POST",
        "/mcp",
        Some(&initialize_body("2024-11-05")),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "application/json"),
        ],
    );
    assert_eq!(initialize.status, 200);
    assert_eq!(initialize.body["result"]["protocolVersion"], "2024-11-05");
    let session_id = header(&initialize, "mcp-session-id").expect("session id");
    assert!(!session_id.is_empty());

    let list = request(
        port,
        "POST",
        "/mcp",
        Some(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", session_id),
        ],
    );
    assert_eq!(list.status, 200);
    assert_eq!(
        list.body["result"]["tools"].as_array().map(Vec::len),
        Some(18)
    );

    let missing = request(
        port,
        "POST",
        "/mcp",
        Some(&json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {}})),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "application/json"),
        ],
    );
    assert_eq!(missing.status, 400);

    let wrong = request(
        port,
        "POST",
        "/mcp",
        Some(&json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list", "params": {}})),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", "wrong-session"),
        ],
    );
    assert_eq!(wrong.status, 404);

    let delete = request(
        port,
        "DELETE",
        "/mcp",
        None,
        &[("Mcp-Session-Id", session_id)],
    );
    assert_eq!(delete.status, 200);

    let expired = request(
        port,
        "POST",
        "/mcp",
        Some(&json!({"jsonrpc": "2.0", "id": 5, "method": "tools/list", "params": {}})),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", session_id),
        ],
    );
    assert_eq!(expired.status, 404);
    server_thread.join().expect("server thread");
}

#[test]
fn initialize_negotiates_legacy_and_current_handshake_versions() {
    for (requested, expected) in [
        ("2024-11-05", "2024-11-05"),
        ("2025-03-26", "2025-03-26"),
        ("2025-06-18", "2025-06-18"),
        ("2025-11-25", "2025-11-25"),
        ("unknown-version", "2025-11-25"),
    ] {
        let gateway = InMemoryMcpGateway::default();
        let mut server = McpHttpServer::new("127.0.0.1", 0);
        let port = server.bind().expect("bind");
        let server_thread = thread::spawn(move || {
            server.serve_one(&gateway).expect("serve");
        });
        let response = request(
            port,
            "POST",
            "/mcp",
            Some(&initialize_body(requested)),
            &[
                ("Accept", "application/json, text/event-stream"),
                ("Content-Type", "application/json"),
            ],
        );
        assert_eq!(response.status, 200, "requested {requested}");
        assert_eq!(response.body["result"]["protocolVersion"], expected);
        server_thread.join().expect("server thread");
    }
}

#[test]
fn streamable_http_rejects_invalid_content_type_and_accepts_notifications() {
    let gateway = InMemoryMcpGateway::default();
    let mut server = McpHttpServer::new("127.0.0.1", 0);
    let port = server.bind().expect("bind");
    let server_thread = thread::spawn(move || {
        for _ in 0..2 {
            server.serve_one(&gateway).expect("serve");
        }
    });

    let wrong_type = request(
        port,
        "POST",
        "/mcp",
        Some(&initialize_body("2025-11-25")),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "text/plain"),
        ],
    );
    assert_eq!(wrong_type.status, 415);

    let notification = request(
        port,
        "POST",
        "/mcp",
        Some(&json!({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}})),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "application/json"),
        ],
    );
    assert_eq!(notification.status, 202);
    server_thread.join().expect("server thread");
}

#[test]
fn independent_clients_receive_independent_sessions() {
    let gateway = InMemoryMcpGateway::default();
    let mut server = McpHttpServer::new("127.0.0.1", 0);
    let port = server.bind().expect("bind");
    let server_thread = thread::spawn(move || {
        for _ in 0..7 {
            server.serve_one(&gateway).expect("serve");
        }
    });

    let first_init = request(
        port,
        "POST",
        "/mcp",
        Some(&initialize_body("2025-11-25")),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "application/json"),
        ],
    );
    let second_init = request(
        port,
        "POST",
        "/mcp",
        Some(&initialize_body("2025-11-25")),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "application/json"),
        ],
    );
    let first_session = header(&first_init, "mcp-session-id").expect("first session");
    let second_session = header(&second_init, "mcp-session-id").expect("second session");
    assert_ne!(first_session, second_session);

    let first_list = request(
        port,
        "POST",
        "/mcp",
        Some(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", first_session),
        ],
    );
    assert_eq!(first_list.status, 200);

    let second_list = request(
        port,
        "POST",
        "/mcp",
        Some(&json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {}})),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", second_session),
        ],
    );
    assert_eq!(second_list.status, 200);

    let delete = request(
        port,
        "DELETE",
        "/mcp",
        None,
        &[("Mcp-Session-Id", first_session)],
    );
    assert_eq!(delete.status, 200);

    let expired_first = request(
        port,
        "POST",
        "/mcp",
        Some(&json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list", "params": {}})),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", first_session),
        ],
    );
    assert_eq!(expired_first.status, 404);

    let live_second = request(
        port,
        "POST",
        "/mcp",
        Some(&json!({"jsonrpc": "2.0", "id": 5, "method": "tools/list", "params": {}})),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", second_session),
        ],
    );
    assert_eq!(live_second.status, 200);
    server_thread.join().expect("server thread");
}

#[test]
fn incoming_trace_id_is_preserved_in_tool_result() {
    let gateway = InMemoryMcpGateway::default();
    let mut server = McpHttpServer::new("127.0.0.1", 0);
    let port = server.bind().expect("bind");
    let server_thread = thread::spawn(move || {
        for _ in 0..2 {
            server.serve_one(&gateway).expect("serve");
        }
    });

    let initialize = request(
        port,
        "POST",
        "/mcp",
        Some(&initialize_body("2025-11-25")),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "application/json"),
        ],
    );
    let session_id = header(&initialize, "mcp-session-id").expect("session id");
    let response = request(
        port,
        "POST",
        "/mcp",
        Some(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {"name": "status", "arguments": {"workspace_id": "trace-ws"}},
        })),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", session_id),
            ("X-Trace-Id", "incoming-trace-id"),
        ],
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.body["result"]["structuredContent"]["trace_id"],
        "incoming-trace-id"
    );
    server_thread.join().expect("server thread");
}
