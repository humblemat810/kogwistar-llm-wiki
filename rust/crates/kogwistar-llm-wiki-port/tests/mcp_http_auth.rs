use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::thread;

use serde_json::{json, Value};

use kogwistar_llm_wiki_port::mcp_http_server::{McpHttpAuth, McpHttpServer};
use kogwistar_llm_wiki_port::mcp_runtime::InMemoryMcpGateway;

struct RawResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Value,
}

fn request(port: u16, method: &str, body: Option<&Value>, headers: &[(&str, &str)]) -> RawResponse {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let body = body.map(Value::to_string).unwrap_or_default();
    let mut head = format!(
        "{method} /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n",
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

fn header<'a>(response: &'a RawResponse, name: &str) -> Option<&'a str> {
    response
        .headers
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn initialize(port: u16) -> String {
    let response = request(
        port,
        "POST",
        Some(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "rmp-auth-test", "version": "1.0.0"},
            },
        })),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "application/json"),
        ],
    );
    assert_eq!(response.status, 200);
    header(&response, "mcp-session-id")
        .expect("session id")
        .to_owned()
}

fn static_environment(scopes: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("LLM_WIKI_AUTH_MODE".to_owned(), "static_token".to_owned()),
        ("LLM_WIKI_MCP_AUTH_REQUIRED".to_owned(), "true".to_owned()),
        ("LLM_WIKI_MCP_TOKEN".to_owned(), "expected-token".to_owned()),
        ("LLM_WIKI_MCP_TOKEN_SCOPES".to_owned(), scopes.to_owned()),
    ])
}

#[test]
fn missing_and_wrong_bearer_are_rejected_before_tool_dispatch() {
    let auth = McpHttpAuth::from_environment(&static_environment("read,write")).expect("auth");
    let gateway = InMemoryMcpGateway::default();
    let mut server = McpHttpServer::new("127.0.0.1", 0).with_auth(auth);
    let port = server.bind().expect("bind");
    let server_thread = thread::spawn(move || {
        for _ in 0..4 {
            server.serve_one(&gateway).expect("serve");
        }
    });

    let session_id = initialize(port);
    let missing = request(
        port,
        "POST",
        Some(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", &session_id),
        ],
    );
    assert_eq!(missing.status, 401);
    assert_eq!(missing.body["error"]["code"], -32001);

    let wrong = request(
        port,
        "POST",
        Some(&json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {}})),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", &session_id),
            ("Authorization", "Bearer wrong-token"),
        ],
    );
    assert_eq!(wrong.status, 401);
    assert_eq!(wrong.body["error"]["code"], -32001);

    let valid = request(
        port,
        "POST",
        Some(&json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list", "params": {}})),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", &session_id),
            ("Authorization", "Bearer expected-token"),
        ],
    );
    assert_eq!(valid.status, 200);
    assert_eq!(
        valid.body["result"]["tools"].as_array().map(Vec::len),
        Some(18)
    );
    server_thread.join().expect("server thread");
}

#[test]
fn read_only_identity_rejects_write_before_mutation() {
    let auth = McpHttpAuth::from_environment(&static_environment("read")).expect("auth");
    let gateway = InMemoryMcpGateway::default();
    let mut server = McpHttpServer::new("127.0.0.1", 0).with_auth(auth);
    let port = server.bind().expect("bind");
    let server_thread = thread::spawn(move || {
        for _ in 0..3 {
            server.serve_one(&gateway).expect("serve");
        }
    });

    let session_id = initialize(port);
    let write = request(
        port,
        "POST",
        Some(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "ingest",
                "arguments": {
                    "workspace_id": "ws-a",
                    "source_uri": "https://example.com/denied.md",
                    "raw_text": "must not persist",
                },
            },
        })),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", &session_id),
            ("Authorization", "Bearer expected-token"),
        ],
    );
    assert_eq!(write.status, 200);
    assert_eq!(write.body["result"]["isError"], true);
    assert!(write.body["result"]["structuredContent"]["error"]
        .as_str()
        .is_some_and(|message| message.contains("forbidden")));

    let status = request(
        port,
        "POST",
        Some(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {"name": "status", "arguments": {"workspace_id": "ws-a"}},
        })),
        &[
            ("Accept", "application/json, text/event-stream"),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", &session_id),
            ("Authorization", "Bearer expected-token"),
        ],
    );
    assert_eq!(status.status, 200);
    assert_eq!(
        status.body["result"]["structuredContent"]["graph_spaces"][0]["node_count"],
        0
    );
    server_thread.join().expect("server thread");
}
