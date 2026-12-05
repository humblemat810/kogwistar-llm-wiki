//! Native parity run of the audit scenarios.
//!
//! This test calls the exact same `scenarios` functions the browser WASM
//! export calls, with the exact same embedded golden fixtures. It writes the
//! report to `target/native-audit-report.json` so the browser report can be
//! compared against it check by check.

use kogwistar_wasm_audit::scenarios::{
    agent_scenario, contracts_scenario, delegation_scenario, event_replay_scenario,
    memory_store_scenario, pglite_scenario, revision_scenario, SharedTransport,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const EVENT_REPLAY_FIXTURE: &str =
    include_str!("../../../../kogwistar/contracts/golden/event-replay.json");
const DELEGATION_FIXTURE: &str =
    include_str!("../../../../kogwistar/contracts/golden/delegation-authority-v1.json");

const NATIVE_PORT: u16 = 18997;

/// The PGlite socket server used by the native parity run.
struct PgliteServer {
    child: Child,
}

impl PgliteServer {
    fn start(data_dir: &Path, port: u16) -> Option<Self> {
        if !server_script().exists() || !server_dependencies().exists() {
            return None;
        }
        let child = Command::new("node")
            .arg(server_script())
            .current_dir(script_directory())
            .env("PGLITE_DATA_DIR", data_dir)
            .env("PGLITE_PORT", port.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let server = Self { child };
        server.wait_until_ready(port);
        Some(server)
    }

    fn wait_until_ready(&self, port: u16) {
        let deadline = Instant::now() + Duration::from_secs(90);
        while Instant::now() < deadline {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn stop(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("repository root")
        .to_path_buf()
}

fn script_directory() -> PathBuf {
    repository_root()
        .join("kogwistar")
        .join("scripts")
        .join("pglite")
}

fn server_script() -> PathBuf {
    script_directory().join("server.mjs")
}

fn server_dependencies() -> PathBuf {
    script_directory().join("node_modules")
}

fn temporary_data_dir(label: &str) -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or_default();
    let path = std::env::temp_dir().join(format!("pglite-audit-{label}-{unique}"));
    std::fs::create_dir_all(&path).expect("temporary data directory");
    path
}

/// Assert that every check in a scenario report passed.
fn assert_all_ok(report: &Value, scenario: &str) {
    let checks = report["checks"].as_array().unwrap_or_else(|| {
        panic!("{scenario}: the report has no checks");
    });
    let failures: Vec<String> = checks
        .iter()
        .filter(|entry| entry["ok"] != json!(true))
        .map(|entry| {
            format!(
                "{}: {}",
                entry["name"].as_str().unwrap_or("unnamed"),
                entry["detail"]
            )
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{scenario}: {} check(s) failed: {}",
        failures.len(),
        failures.join(" | ")
    );
    println!("{scenario}: {} checks passed", checks.len());
}

/// Write the report so the browser run can be compared against it.
fn write_report(report: &Value) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("native-audit-report.json");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("report directory");
    }
    std::fs::write(
        &path,
        serde_json::to_string_pretty(report).expect("report json"),
    )
    .expect("report file");
    println!("native report written to {}", path.display());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_native_audit_scenarios_pass() {
    let event_replay: Value =
        serde_json::from_str(EVENT_REPLAY_FIXTURE).expect("event replay fixture");
    let delegation: Value = serde_json::from_str(DELEGATION_FIXTURE).expect("delegation fixture");

    let contracts = contracts_scenario();
    let replay = event_replay_scenario(&event_replay);
    let delegation_report = delegation_scenario(&delegation);
    let revision = revision_scenario();
    let memory = memory_store_scenario().await;

    assert_all_ok(&contracts, "contracts");
    assert_all_ok(&replay, "event_replay");
    assert_all_ok(&delegation_report, "delegation");
    assert_all_ok(&revision, "revision");
    assert_all_ok(&memory, "memory_store");

    let data_dir = temporary_data_dir("native");
    let server = PgliteServer::start(&data_dir, NATIVE_PORT);
    assert!(
        server.is_some(),
        "the native PGlite server could not start; its node dependencies must be installed"
    );
    let server = server.expect("native pglite server");

    let dsn = format!(
        "host=127.0.0.1 port={NATIVE_PORT} user=postgres password=postgres dbname=postgres"
    );
    let transport = kogwistar_store_pglite::transport::tcp::PgliteTcpTransport::connect(&dsn)
        .await
        .expect("native pglite transport");

    let shared = SharedTransport::new(transport);
    let pglite = pglite_scenario("audit_schema", shared.clone()).await;
    let agent = agent_scenario("audit_schema", shared).await;

    assert_all_ok(&pglite, "pglite");
    assert_all_ok(&agent, "agent");

    let report = json!({
        "target": "native",
        "contracts": contracts,
        "event_replay": replay,
        "delegation": delegation_report,
        "revision": revision,
        "memory_store": memory,
        "pglite": pglite,
        "agent": agent,
    });
    write_report(&report);

    server.stop();
}
