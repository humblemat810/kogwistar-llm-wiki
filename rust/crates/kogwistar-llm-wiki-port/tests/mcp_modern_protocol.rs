use std::io::{Read, Write};
use std::net::TcpStream;
use std::thread;

use serde_json::{json, Value};

use kogwistar_llm_wiki_port::mcp_http_server::McpHttpServer;
use kogwistar_llm_wiki_port::mcp_runtime::InMemoryMcpGateway;

fn request(port: u16, body: Value) -> (u16, Value) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let body = body.to_string();
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json, text/event-stream\r\nContent-Type: application/json\r\nMCP-Protocol-Version: 2026-07-28\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    stream.write_all(request.as_bytes()).expect("write request");
    stream.flush().expect("flush");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read");
    let raw = String::from_utf8(raw).expect("utf8");
    let (head, body) = raw.split_once("\r\n\r\n").expect("response split");
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .expect("status")
        .parse()
        .expect("status number");
    let body = serde_json::from_str(body).expect("json body");
    (status, body)
}

#[test]
fn modern_discover_and_stateless_tools_are_supported() {
    let gateway = InMemoryMcpGateway::default();
    let mut server = McpHttpServer::new("127.0.0.1", 0);
    let port = server.bind().expect("bind");
    let server_thread = thread::spawn(move || {
        for _ in 0..3 {
            server.serve_one(&gateway).expect("serve");
        }
    });

    let (status, discover) = request(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "server/discover",
            "params": {
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": {},
                    "io.modelcontextprotocol/clientInfo": {
                        "name": "modern-test",
                        "version": "1.0.0",
                    },
                },
            },
        }),
    );
    assert_eq!(status, 200);
    assert_eq!(
        discover["result"]["supportedVersions"],
        json!(["2026-07-28"])
    );
    assert!(discover["result"]["capabilities"]["tools"].is_object());

    let (status, tools) = request(
        port,
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
    );
    assert_eq!(status, 200);
    assert_eq!(tools["result"]["tools"].as_array().map(Vec::len), Some(18));

    let (status, called) = request(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {"name": "status", "arguments": {"workspace_id": "modern-ws"}},
        }),
    );
    assert_eq!(status, 200);
    assert_eq!(called["result"]["isError"], false);
    assert_eq!(called["result"]["structuredContent"]["runtime"], "rust");
    server_thread.join().expect("server thread");
}
