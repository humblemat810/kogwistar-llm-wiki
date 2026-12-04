# WASM PGlite Proof of Concept - Tutorial

End-to-end Rust/WASM path for kogwistar-llm-wiki: browser HTTP/MCP request to LLM call, all driven by Rust compiled to WebAssembly with PGlite (Postgres compiled to WebAssembly) as the graph store.

## Scope

This tutorial covers the kogwistar-llm-wiki-wasm crate under rust/crates/kogwistar-llm-wiki-wasm/. It is an llm-wiki product crate that:

- binds an in-page PGlite instance via wasm-bindgen,
- runs the shared kogwistar SQL workload against it,
- exposes an in-memory MCP gateway (query, search, source, status, ingest, memory_capture, memory_recall),
- calls an LLM through the browser fetch API.

A separate core-only WASM POC exists in the vendored kogwistar repo at kogwistar/rust/crates/kogwistar-wasm-poc/ (no llm-wiki dependency).

## Prerequisites

- Rust toolchain 1.83+ with wasm32-unknown-unknown target installed:
  rustup target add wasm32-unknown-unknown
- A modern browser (Chrome/Firefox/Edge) with JavaScript enabled.
- A local HTTP server to serve the crate output (browsers block fetch and wasm instantiation from file://).

## Build

From rust/:

    cargo build --target wasm32-unknown-unknown -p kogwistar-llm-wiki-wasm

Output lands in rust/target/wasm32-unknown-unknown/debug/:

- kogwistar_llm_wiki_wasm.js - wasm-bindgen glue
- kogwistar_llm_wiki_wasm_bg.wasm - compiled WebAssembly module

## CI gates

Run the same checks CI runs on the workspace:

    cargo fmt --all -- --check
    cargo clippy --target wasm32-unknown-unknown -p kogwistar-llm-wiki-wasm --all-targets -- -D warnings
    cargo build --target wasm32-unknown-unknown -p kogwistar-llm-wiki-wasm

cargo test --workspace also runs in CI but the wasm_bindgen_test integration tests cannot execute on a headless Windows runner; they require a browser via wasm-bindgen-test-runner (see Running the wasm-bindgen tests).

## JS API reference

All functions are async unless noted. Call them on the module instance returned by wasm-bindgen init.

| Function | Signature | Purpose |
| bind_database | (database: JsValue) -> Result<(), JsValue> | Bind the in-page PGlite instance object. Sync. |
| database_bound | () -> bool | Report whether a PGlite database is bound. Sync. |
| bind_gateway | () -> Result<(), JsValue> | Bind an in-memory MCP gateway for subsequent call_mcp_tool calls. Sync. |
| gateway_bound | () -> bool | Report whether an MCP gateway is bound. Sync. |
| module_marker | () -> String | Return the crate name kogwistar-llm-wiki-wasm. Sync. |
| server_version | () -> Promise<Result<String, JsValue>> | Ask the bound PGlite for its server version (SELECT version()). |
| run_workflow_graph_workload | (schema: String) -> Promise<Result<JsValue, JsValue>> | Load the default workflow graph, read it back, and check graph consistency. Returns a WorkflowGraphSummary object. |
| call_mcp_tool | (name: String, arguments: JsValue) -> Promise<Result<JsValue, JsValue>> | Route an MCP tool call through the in-memory gateway. |
| call_llm | (prompt: String, base_url: String) -> Promise<Result<String, JsValue>> | Call an LLM through the browser fetch API and return the response text. |

### WorkflowGraphSummary fields

Returned by run_workflow_graph_workload, serialized from the shared Rust WorkflowGraphReport:

| Field | Type | Meaning |
| executed_by | rust-wasm | Marker that the workload ran in the Rust/WASM path. |
| workflow_id | string | The loaded workflow graph id. |
| nodes_loaded | number | Node projections written and read back. |
| edges_loaded | number | Edge projections written and read back. |
| node_ids | string[] | Node identifiers read back from the database. |
| edge_id | string | The edge identifier read back. |
| edge_source_ids | string[] | Edge source endpoints read back. |
| edge_target_ids | string[] | Edge target endpoints read back. |
| edge_relation | string | The edge relation read back. |
| endpoints_resolve | boolean | Every edge endpoint resolves to a loaded node. |
| edge_is_hyperedge | boolean | The loaded edge is classified as a hyperedge. |
| edge_evidence_accepted | boolean | A proposal citing the edge as grounding evidence was accepted. |
| missing_evidence_rejected | boolean | A proposal citing an unknown identifier was rejected. |
| consistent | boolean | Every consistency check held (the overall pass flag). |

### MCP tool names

The in-memory gateway exposed by bind_gateway handles these tools via call_mcp_tool:

- query
- search
- source
- status
- ingest
- memory_capture
- memory_recall

## Browser test harness

rust/crates/kogwistar-llm-wiki-wasm/tests/browser_test.html is a self-contained browser harness:

1. Loads PGlite from CDN (https://unpkg.com/@electric-sql/pglite@latest/dist/index.min.js).
2. Creates an in-page PGlite instance and exposes it as mockPglite.
3. Loads the compiled WASM module (kogwistar_llm_wiki_wasm.js / kogwistar_llm_wiki_wasm_bg.wasm).
4. Provides four buttons:
   - Load WASM - initialises the wasm-bindgen module.
   - Bind database - calls bind_database with the PGlite instance.
   - Run workload - calls run_workflow_graph_workload(pglite_poc) and logs the WorkflowGraphSummary.
   - Server version - calls server_version() and logs the version string.
5. Results are printed to the #results div with pass/fail styling.

Serve the crate output directory with a local HTTP server and open browser_test.html. All four buttons should report pass.

## Running the wasm-bindgen tests

The integration tests in tests/workflow_graph_wasm.rs use wasm-bindgen-test and run in a browser via wasm-bindgen-test-runner. They cannot execute on a headless Windows runner.

    wasm-bindgen-test-runner --chrome rust/crates/kogwistar-llm-wiki-wasm/tests

or, for Firefox:

    wasm-bindgen-test-runner --firefox rust/crates/kogwistar-llm-wiki-wasm/tests

The tests assert:

- module_marker returns kogwistar-llm-wiki-wasm.
- database_bound starts false.
- After bind_database with the harness mockPglite, run_workflow_graph_workload returns a summary with consistent true, executed_by rust-wasm, nodes_loaded > 0, edges_loaded > 0, endpoints_resolve true, edge_evidence_accepted true, and missing_evidence_rejected true.
- server_version returns a non-empty version string.

## Python/Rust parity

The WASM path runs the same shared SQL as the native Rust/Postgres backend via kogwistar-store-pglite:

- run_workflow_graph_workload is shared (run_shared_workload) and identical across native Postgres, PGlite, and WASM/PGlite.
- Statement SQL, conflict target, and row decoding are shared; only the transport differs (PgliteWasmTransport sends calls across the wasm-bindgen boundary to the in-page PGlite).
- PgliteTransport trait (query/exec) is the same trait implemented by the native Postgres client and the WASM transport.

There is no Python equivalent of this browser crate; parity is between the WASM/Rust path and the native Rust/Postgres path, both driven by the same kogwistar-store-pglite workload.

## Related links

- Crate: rust/crates/kogwistar-llm-wiki-wasm/
- Browser harness: rust/crates/kogwistar-llm-wiki-wasm/tests/browser_test.html
- Integration tests: rust/crates/kogwistar-llm-wiki-wasm/tests/workflow_graph_wasm.rs
- Core-only WASM POC (vendored kogwistar): kogwistar/rust/crates/kogwistar-wasm-poc/
- Shared workload contract: kogwistar/rust/crates/kogwistar-store-pglite/src/workload.rs

## Commit history

- df63973 feat(wasm): add kogwistar-llm-wiki-wasm PGlite POC crate
- c24e7a2 feat(wasm): add wasm-bindgen tests and browser harness for PGlite POC

## CI reminder

Watch GitHub CI results after every push; do not push and forget. The rust CI job runs cargo fmt --all -- --check, cargo test --workspace --all-targets --locked, and cargo clippy --workspace --all-targets --locked -- -D warnings.
