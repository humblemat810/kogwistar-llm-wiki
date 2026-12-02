use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::thread;

use serde_json::{json, Value};

use kogwistar_llm_wiki_port::models::JsonObject;
use kogwistar_llm_wiki_port::workbench::workbench_http::{
    create_workbench_server, AgentGateway, TelemetrySink, WorkbenchApi, WorkbenchHttpAuth,
};

struct FakeApi;

impl WorkbenchApi for FakeApi {
    fn readiness(&self) -> JsonObject {
        JsonObject::from([("ready".to_owned(), Value::Bool(true))])
    }

    fn close(&self) {}
}

struct FakeGateway;

impl AgentGateway for FakeGateway {
    fn mcp_tool_names(&self) -> Vec<String> {
        vec!["status".to_owned()]
    }

    fn telemetry(&self) -> Arc<dyn TelemetrySink> {
        Arc::new(FakeTelemetry)
    }

    fn call_mcp_tool(&self, name: &str, arguments: &JsonObject) -> Result<JsonObject, String> {
        Ok(JsonObject::from([
            ("command".to_owned(), Value::String(name.to_owned())),
            (
                "workspace_id".to_owned(),
                arguments
                    .get("workspace_id")
                    .cloned()
                    .unwrap_or(Value::Null),
            ),
        ]))
    }
}

struct FakeTelemetry;

impl TelemetrySink for FakeTelemetry {
    fn span(&self, _name: &str, _attributes: HashMap<String, String>) {}
}

fn request(port: u16, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let body = body.map(|value| value.to_string()).unwrap_or_default();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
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
fn workbench_server_serves_health_capabilities_and_tool_calls() {
    let server = create_workbench_server(
        Arc::new(FakeApi),
        Arc::new(FakeGateway),
        WorkbenchHttpAuth::default(),
        "127.0.0.1",
        0,
        Vec::new(),
    )
    .expect("bind workbench");
    let port = server.local_port().expect("local port");
    let server_thread = thread::spawn(move || {
        server.serve_forever().expect("serve workbench");
    });

    let (status, health) = request(port, "GET", "/healthz", None);
    assert_eq!(status, 200);
    assert_eq!(health["ok"], true);

    let (status, capabilities) = request(port, "GET", "/api/capabilities", None);
    assert_eq!(status, 200);
    assert_eq!(capabilities["mcp_tools"], json!(["status"]));

    let (status, called) = request(
        port,
        "POST",
        "/mcp/tools/call",
        Some(json!({
            "name": "status",
            "arguments": {"workspace_id": "cli-ws"},
        })),
    );
    assert_eq!(status, 200);
    assert_eq!(called["command"], "status");
    assert_eq!(called["workspace_id"], "cli-ws");
    drop(server_thread);
}
