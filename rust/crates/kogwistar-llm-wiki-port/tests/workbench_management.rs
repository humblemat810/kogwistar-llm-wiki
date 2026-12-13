use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use kogwistar_llm_wiki_port::cli_runtime::InMemoryCliRuntime;
use kogwistar_llm_wiki_port::mcp_runtime::InMemoryMcpGateway;
use kogwistar_llm_wiki_port::mcp_server::dispatch;
use kogwistar_llm_wiki_port::models::JsonObject;
use kogwistar_llm_wiki_port::workbench::workbench_http::{
    create_workbench_server, AgentGateway, TelemetrySink, WorkbenchApi, WorkbenchHttpAuth,
};
use kogwistar_llm_wiki_port::workbench::write_path::InMemoryWorkbenchWritePath;

struct Gateway {
    inner: Arc<InMemoryMcpGateway>,
}

impl AgentGateway for Gateway {
    fn mcp_tool_names(&self) -> Vec<String> {
        Vec::new()
    }

    fn telemetry(&self) -> Arc<dyn TelemetrySink> {
        Arc::new(Telemetry)
    }

    fn call_mcp_tool(&self, name: &str, arguments: &JsonObject) -> Result<JsonObject, String> {
        let result = dispatch(
            name,
            &Value::Object(arguments.clone().into_iter().collect()),
            self.inner.as_ref(),
        )
        .map_err(|error| error.to_string())?;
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

struct Telemetry;
impl TelemetrySink for Telemetry {
    fn span(&self, _name: &str, _attributes: HashMap<String, String>) {}
}

fn request(port: u16, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let body = body.map(|value| value.to_string()).unwrap_or_default();
    let request = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
    stream.write_all(request.as_bytes()).expect("write");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read");
    let raw = String::from_utf8(raw).expect("utf8");
    let (head, body) = raw.split_once("\r\n\r\n").expect("response");
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .expect("status")
        .parse()
        .expect("status number");
    (status, serde_json::from_str(body).expect("json"))
}

fn api(settings_path: std::path::PathBuf) -> InMemoryWorkbenchWritePath {
    InMemoryWorkbenchWritePath::new(Arc::new(Mutex::new(InMemoryCliRuntime::default())))
        .with_management_config(Some(settings_path), Some(json!({"parser": ["gpt-test"]})))
}

fn object(value: Value) -> JsonObject {
    value
        .as_object()
        .map(|items| {
            items
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default()
}

fn serve(api: InMemoryWorkbenchWritePath) -> u16 {
    serve_with_gateway(api, Arc::new(InMemoryMcpGateway::default()))
}

fn serve_with_gateway(api: InMemoryWorkbenchWritePath, gateway: Arc<InMemoryMcpGateway>) -> u16 {
    let server = create_workbench_server(
        Arc::new(api),
        Arc::new(Gateway { inner: gateway }),
        WorkbenchHttpAuth::default(),
        "127.0.0.1",
        0,
        Vec::new(),
    )
    .expect("bind");
    let port = server.local_port().expect("port");
    thread::spawn(move || server.serve_forever().expect("serve"));
    port
}

#[test]
fn settings_models_and_compose_routes_are_live() {
    let temp = tempfile::tempdir().unwrap();
    let port = serve(api(temp.path().join("desired.json")));
    let (status, snapshot) = request(port, "GET", "/api/settings?workspace_id=ws", None);
    assert_eq!(status, 200);
    assert_eq!(snapshot["effective"]["workspace_id"], "ws");

    let (status, updated) = request(
        port,
        "POST",
        "/api/settings/desired",
        Some(json!({"workspace_id": "ws", "settings": {"parser_model": "gpt-5-mini"}})),
    );
    assert_eq!(status, 200);
    assert_eq!(updated["desired"]["parser_model"], "gpt-5-mini");
    assert_eq!(updated["restart_required"], true);
    let (status, health) = request(port, "GET", "/api/settings/health?workspace_id=ws", None);
    assert_eq!(status, 200);
    assert_eq!(health["state"], "up");
    let (status, confirmation) = request(
        port,
        "POST",
        "/api/settings/apply",
        Some(json!({"workspace_id": "ws", "confirmed": false})),
    );
    assert_eq!(status, 200);
    assert_eq!(confirmation["status"], "confirmation_required");
    let (status, staged) = request(
        port,
        "POST",
        "/api/settings/apply",
        Some(json!({"workspace_id": "ws", "confirmed": true})),
    );
    assert_eq!(status, 200);
    assert_eq!(staged["status"], "staged");
    let (status, rejected) = request(
        port,
        "POST",
        "/api/settings/desired",
        Some(json!({"workspace_id": "ws", "settings": {"api_token": "never-return-this"}})),
    );
    assert_eq!(status, 400);
    assert!(!rejected.to_string().contains("never-return-this"));

    let (status, models) = request(port, "GET", "/api/models?role=parser", None);
    assert_eq!(status, 200);
    assert_eq!(models["models"], json!(["gpt-test"]));
    let (status, preview) = request(
        port,
        "GET",
        "/api/compose/preview?workspace_id=ws&mode=text-only",
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(preview["valid"], true);
    let yaml = preview["yaml"].as_str().expect("yaml").to_owned();
    for required in [
        "app-data-init:",
        "KOGWISTAR_DATA_DIR",
        "LLM_WIKI_AUTH_MODE",
        "POSTGRES_PASSWORD",
        "postgres_data:",
    ] {
        assert!(yaml.contains(required), "missing {required}");
    }
    let (status, checked) = request(
        port,
        "POST",
        "/api/compose/check",
        Some(json!({"yaml": yaml})),
    );
    assert_eq!(status, 200);
    assert_eq!(checked["valid"], true);
    let (status, optional) = request(
        port,
        "POST",
        "/api/compose/preview",
        Some(
            json!({"workspace_id": "ws", "mode": "text-only", "with_otel": true, "with_oauth": true}),
        ),
    );
    assert_eq!(status, 200);
    assert!(optional["yaml"].as_str().unwrap().contains("grafana:"));
    assert!(optional["yaml"].as_str().unwrap().contains("oauth:"));
}

#[test]
fn contact_and_crosslink_routes_enforce_confirmation_and_versions() {
    let temp = tempfile::tempdir().unwrap();
    let api = api(temp.path().join("desired.json"));
    api.seed_management(
        "address_entry",
        json!({"entity_ids": ["a", "b"], "display_names": ["Person"], "contact_points": []}),
    )
    .unwrap();
    api.seed_management(
        "address_entry",
        json!({"entity_ids": ["c"], "display_names": ["Second"], "contact_points": []}),
    )
    .unwrap();
    api.seed_management("contact_candidate", json!({"candidate_key": "contact-match:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "entity_ids": ["a", "b"], "evidence_snapshot_id": "snapshot-1", "last_reconciled_evidence_version": 1})).unwrap();
    api.seed_management("crosslink_group", json!({"artifact_id": "group-1", "label": "Group", "summary": "Review", "metadata": {"version": 1}})).unwrap();
    let port = serve(api);

    let (status, address) = request(
        port,
        "GET",
        "/api/address-book?workspace_id=ws&limit=1",
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(address["results"].as_array().unwrap().len(), 1);
    let cursor = address["next_cursor"].as_str().expect("second page");
    let (status, second) = request(
        port,
        "GET",
        &format!("/api/address-book?workspace_id=ws&limit=1&cursor={cursor}"),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(second["results"].as_array().unwrap().len(), 1);
    assert!(second["next_cursor"].is_null());
    let (status, _) = request(
        port,
        "GET",
        &format!("/api/address-book?workspace_id=ws&limit=1&query=Second&cursor={cursor}"),
        None,
    );
    assert_eq!(status, 400);
    let (status, matches) = request(port, "GET", "/api/contact-matches?workspace_id=ws", None);
    assert_eq!(status, 200);
    assert_eq!(matches["results"].as_array().unwrap().len(), 1);
    let decision = json!({"workspace_id": "ws", "candidate_key": "contact-match:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "evidence_snapshot_id": "snapshot-1", "expected_evidence_version": 1, "decision": "same_entity", "confirmed": true});
    let (status, _) = request(
        port,
        "POST",
        "/api/contact-matches/decision",
        Some(
            json!({"workspace_id": "ws", "candidate_key": "contact-match:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "evidence_snapshot_id": "snapshot-1", "expected_evidence_version": 1, "decision": "same_entity", "confirmed": false}),
        ),
    );
    assert_eq!(status, 400);
    let (status, recorded) = request(
        port,
        "POST",
        "/api/contact-matches/decision",
        Some(decision),
    );
    assert_eq!(status, 200);
    assert_eq!(recorded["status"], "recorded");
    assert_eq!(recorded["graph_patch_status"], "not_applied");

    let (status, pending) = request(
        port,
        "GET",
        "/api/crosslink-groups/pending?workspace_id=ws",
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(pending["groups"].as_array().unwrap().len(), 1);
    let (status, reviewed) = request(
        port,
        "POST",
        "/api/crosslink-groups/decision",
        Some(
            json!({"workspace_id": "ws", "actor_id": "reviewer", "decisions": [{"artifact_id": "group-1", "decision": "approve", "expected_version": 1}]}),
        ),
    );
    assert_eq!(status, 200);
    assert_eq!(reviewed["results"][0]["status"], "decided");
    let (_, pending) = request(
        port,
        "GET",
        "/api/crosslink-groups/pending?workspace_id=ws",
        None,
    );
    assert_eq!(pending["groups"].as_array().unwrap().len(), 0);
}

#[test]
fn multimodal_routes_reuse_the_gateway_projection_store() {
    let temp = tempfile::tempdir().unwrap();
    let gateway = Arc::new(InMemoryMcpGateway::default());
    gateway
        .register_multimodal_source_map(multimodal_source_map())
        .expect("source map");
    let port = serve_with_gateway(api(temp.path().join("desired.json")), gateway);
    let (status, captured) = request(
        port,
        "POST",
        "/api/multimodal/capture",
        Some(json!({"workspace_id": "ws", "units": [multimodal_unit()]})),
    );
    assert_eq!(status, 201);
    assert_eq!(captured["status"], "captured");
    assert_eq!(captured["stage_counts"]["pending_stage2"], 1);
    let (status, indexed) = request(
        port,
        "POST",
        "/api/multimodal/index",
        Some(json!({"workspace_id": "ws", "batch_size": 8})),
    );
    assert_eq!(status, 200);
    assert_eq!(indexed["status"], "indexed");
    assert_eq!(indexed["embedded_count"], 1);
    assert_eq!(indexed["stage_counts"]["pending_stage2"], 0);
    let (status, health) = request(port, "GET", "/api/multimodal/status?workspace_id=ws", None);
    assert_eq!(status, 200);
    assert_eq!(health["status"], "ready");
    assert_eq!(health["stage_counts"]["stage2"], 1);
    let (status, found) = request(
        port,
        "POST",
        "/api/multimodal/search",
        Some(json!({"workspace_id": "ws", "query_text": "evidence", "limit": 10})),
    );
    assert_eq!(status, 200);
    assert!(found["hits"].is_array());
    assert_eq!(found["hits"][0]["source_revision_id"], "source-1@rev-1");
    assert_eq!(found["hits"][0]["dereference_status"], "unresolved");
}

fn multimodal_unit() -> Value {
    json!({
        "view_id": "view-1",
        "workspace_id": "ws",
        "source_id": "source-1",
        "source_revision_id": "source-1@rev-1",
        "source_namespace": "ws",
        "modality": "text",
        "locator": {"kind": "text_range", "start_char": 0, "end_char": 21},
        "text": "a rabbit in a lecture"
    })
}

fn multimodal_source_map() -> Value {
    json!({
        "workspace_id": "ws",
        "source_namespace": "ws",
        "source_id": "source-1",
        "source_revision_id": "source-1@rev-1",
        "raw_text": "a rabbit in a lecture",
        "source_digest": format!("{:x}", Sha256::digest(b"a rabbit in a lecture")),
        "content_ref": Value::Null,
        "asset_sha256": Value::Null
    })
}

#[test]
fn multimodal_capture_fails_closed_without_an_authoritative_source_map() {
    let temp = tempfile::tempdir().unwrap();
    let port = serve(api(temp.path().join("desired.json")));
    let (status, _) = request(
        port,
        "POST",
        "/api/multimodal/capture",
        Some(json!({"workspace_id": "ws", "units": [multimodal_unit()]})),
    );
    assert_eq!(status, 400);
}

#[test]
fn management_decisions_survive_a_reload() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("desired.json");
    let first = api(path.clone());
    first.seed_management("contact_candidate", json!({"candidate_key": "contact-match:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "entity_ids": ["a", "b"], "evidence_snapshot_id": "snapshot-1", "last_reconciled_evidence_version": 1})).unwrap();
    first.seed_management("crosslink_group", json!({"artifact_id": "group-1", "label": "Group", "summary": "Review", "metadata": {"version": 1}})).unwrap();
    first.management("contact_decision", &object(json!({"workspace_id": "ws", "candidate_key": "contact-match:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "evidence_snapshot_id": "snapshot-1", "expected_evidence_version": 1, "decision": "same_entity", "confirmed": true}))).unwrap();
    first.management("crosslink_decision", &object(json!({"workspace_id": "ws", "decisions": [{"artifact_id": "group-1", "decision": "approve", "expected_version": 1}]}))).unwrap();
    drop(first);

    let second = api(path);
    assert_eq!(
        second
            .management("contact_matches", &object(json!({"workspace_id": "ws"})))
            .unwrap()["results"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        second
            .management("crosslink_pending", &object(json!({"workspace_id": "ws"})))
            .unwrap()["groups"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn management_routes_fail_closed_without_a_management_adapter() {
    struct Minimal;
    impl kogwistar_llm_wiki_port::workbench::workbench_http::WorkbenchApi for Minimal {
        fn readiness(&self) -> JsonObject {
            JsonObject::new()
        }
        fn close(&self) {}
    }
    let server = create_workbench_server(
        Arc::new(Minimal),
        Arc::new(Gateway {
            inner: Arc::new(InMemoryMcpGateway::default()),
        }),
        WorkbenchHttpAuth::default(),
        "127.0.0.1",
        0,
        Vec::new(),
    )
    .unwrap();
    let port = server.local_port().unwrap();
    thread::spawn(move || server.serve_forever().unwrap());
    let (status, _) = request(port, "GET", "/api/settings?workspace_id=ws", None);
    assert_eq!(status, 503);
}
