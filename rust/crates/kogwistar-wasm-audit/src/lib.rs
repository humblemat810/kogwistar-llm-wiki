//! Browser audit surface for the kogwistar Rust workspace.
//!
//! Every export delegates to `scenarios.rs`, which is target-agnostic and
//! calls the shared kogwistar domain crates directly. The native parity test
//! calls the same functions, so a divergence between the browser run and the
//! native run is a semantic difference in the shared code, not a harness
//! artefact.
//!
//! The shared golden fixtures are embedded with `include_str!`, so the native
//! and the browser run consume byte-identical inputs.

use serde_json::Value;
use wasm_bindgen::prelude::*;

pub mod scenarios;
pub mod transport;

use scenarios::{
    agent_scenario, contracts_scenario, delegation_scenario, event_replay_scenario,
    memory_store_scenario, pglite_scenario, reload_probe_scenario, revision_scenario,
    SharedTransport,
};
use transport::PgliteWasmTransport;

/// The shared event replay golden fixture.
const EVENT_REPLAY_FIXTURE: &str =
    include_str!("../../../../kogwistar/contracts/golden/event-replay.json");
/// The shared delegation authority golden fixture.
const DELEGATION_FIXTURE: &str =
    include_str!("../../../../kogwistar/contracts/golden/delegation-authority-v1.json");

/// Bind the in-page PGlite instance used by the database scenarios.
#[wasm_bindgen]
pub fn bind_database(database: JsValue) -> Result<(), JsValue> {
    if !database.is_object() {
        return Err(JsValue::from_str(
            "bind_database expects the PGlite instance object",
        ));
    }
    transport::bind_database(database);
    Ok(())
}

/// Report whether a PGlite database is bound.
#[wasm_bindgen]
pub fn database_bound() -> bool {
    transport::database_is_bound()
}

/// Expose the wasm module to JavaScript as a plain object.
#[wasm_bindgen]
pub fn module_marker() -> String {
    String::from("kogwistar-wasm-audit")
}

/// Run every scenario that needs no database.
#[wasm_bindgen]
pub fn audit_pure() -> Result<String, JsValue> {
    let event_replay: Value = serde_json::from_str(EVENT_REPLAY_FIXTURE)
        .map_err(|error| JsValue::from_str(&format!("event replay fixture: {error}")))?;
    let delegation: Value = serde_json::from_str(DELEGATION_FIXTURE)
        .map_err(|error| JsValue::from_str(&format!("delegation fixture: {error}")))?;
    let report = serde_json::json!({
        "contracts": contracts_scenario(),
        "event_replay": event_replay_scenario(&event_replay),
        "delegation": delegation_scenario(&delegation),
        "revision": revision_scenario(),
    });
    serde_json::to_string(&report).map_err(|error| JsValue::from_str(&error.to_string()))
}

/// Run the in-memory store scenario.
#[wasm_bindgen]
pub async fn audit_memory_store() -> Result<String, JsValue> {
    let report = memory_store_scenario().await;
    serde_json::to_string(&report).map_err(|error| JsValue::from_str(&error.to_string()))
}

/// Run the PGlite transaction, atomicity, revision and tombstone scenario.
#[wasm_bindgen]
pub async fn audit_pglite(schema: String) -> Result<String, JsValue> {
    let report = pglite_scenario(&schema, PgliteWasmTransport::new()).await;
    serde_json::to_string(&report).map_err(|error| JsValue::from_str(&error.to_string()))
}

/// Run the agent orchestration scenario over the browser database.
#[wasm_bindgen]
pub async fn audit_agent(schema: String) -> Result<String, JsValue> {
    let report = agent_scenario(&schema, SharedTransport::new(PgliteWasmTransport::new())).await;
    serde_json::to_string(&report).map_err(|error| JsValue::from_str(&error.to_string()))
}

/// Run every scenario, including the ones that need the bound database.
#[wasm_bindgen]
pub async fn audit_all(schema: String) -> Result<String, JsValue> {
    let event_replay: Value = serde_json::from_str(EVENT_REPLAY_FIXTURE)
        .map_err(|error| JsValue::from_str(&format!("event replay fixture: {error}")))?;
    let delegation: Value = serde_json::from_str(DELEGATION_FIXTURE)
        .map_err(|error| JsValue::from_str(&format!("delegation fixture: {error}")))?;
    let report = serde_json::json!({
        "contracts": contracts_scenario(),
        "event_replay": event_replay_scenario(&event_replay),
        "delegation": delegation_scenario(&delegation),
        "revision": revision_scenario(),
        "memory_store": memory_store_scenario().await,
        "pglite": pglite_scenario(&schema, PgliteWasmTransport::new()).await,
        "agent": agent_scenario(&schema, SharedTransport::new(PgliteWasmTransport::new())).await,
    });
    serde_json::to_string(&report).map_err(|error| JsValue::from_str(&error.to_string()))
}

/// Read back what the database scenarios committed, without writing.
///
/// The driver calls this after a reload and after an abrupt termination to
/// observe what survived in the browser storage.
#[wasm_bindgen]
pub async fn audit_reload_probe(schema: String) -> Result<String, JsValue> {
    let report = reload_probe_scenario(&schema, PgliteWasmTransport::new()).await;
    serde_json::to_string(&report).map_err(|error| JsValue::from_str(&error.to_string()))
}
