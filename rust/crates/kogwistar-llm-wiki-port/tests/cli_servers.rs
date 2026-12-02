use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

struct ChildGuard(Child);

impl ChildGuard {
    fn new(mut command: Command) -> Self {
        let child = command.spawn().expect("spawn server");
        Self(child)
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind free port");
    listener.local_addr().expect("local addr").port()
}

fn request(port: u16, method: &str, path: &str, body: Option<Value>) -> Option<Value> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    let body = body.map(|value| value.to_string()).unwrap_or_default();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    stream.write_all(request.as_bytes()).ok()?;
    stream.flush().ok()?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).ok()?;
    let raw = String::from_utf8(raw).ok()?;
    let (_, body) = raw.split_once("\r\n\r\n")?;
    serde_json::from_str(body).ok()
}

fn wait_for(port: u16, method: &str, path: &str, body: Option<Value>) -> Value {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if let Some(value) = request(port, method, path, body.clone()) {
            return value;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("server did not listen on port {port}");
}

#[test]
fn workbench_command_starts_a_real_http_server() {
    let port = free_port();
    let mut command = Command::new(env!("CARGO_BIN_EXE_kogwistar-llm-wiki-port"));
    command.args([
        "workbench",
        "--workspace",
        "cli-ws",
        "--host",
        "127.0.0.1",
        "--port",
        &port.to_string(),
    ]);
    let _child = ChildGuard::new(command);
    let health = wait_for(port, "GET", "/healthz", None);
    assert_eq!(health["ok"], true);
}

#[test]
fn serve_command_starts_rest_and_mcp_servers() {
    let rest_port = free_port();
    let mcp_port = free_port();
    let mut command = Command::new(env!("CARGO_BIN_EXE_kogwistar-llm-wiki-port"));
    command.args([
        "serve",
        "--workspace",
        "cli-ws",
        "--host",
        "127.0.0.1",
        "--port",
        &rest_port.to_string(),
        "--mcp-port",
        &mcp_port.to_string(),
    ]);
    let _child = ChildGuard::new(command);
    let health = wait_for(rest_port, "GET", "/healthz", None);
    assert_eq!(health["ok"], true);
    let initialize = wait_for(
        mcp_port,
        "POST",
        "/mcp",
        Some(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "cli-test", "version": "1.0.0"},
            },
        })),
    );
    assert_eq!(initialize["result"]["serverInfo"]["name"], "llm-wiki");
}
