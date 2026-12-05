# WASM PGlite Proof of Concept - Tutorial

End-to-end Rust/WASM path for kogwistar-llm-wiki: browser HTTP/MCP request to LLM call, all driven by Rust compiled to WebAssembly with PGlite (Postgres compiled to WebAssembly) as the graph store.

## Scope

This tutorial covers the kogwistar-llm-wiki-wasm crate under rust/crates/kogwistar-llm-wiki-wasm/. It is an llm-wiki product crate that:

- binds an in-page PGlite instance via wasm-bindgen,
- runs the shared kogwistar SQL workload against it,
- exposes an in-memory MCP gateway (query, search, source, status, ingest, memory_capture, memory_recall),
- calls an LLM through the browser fetch API.

A separate core-only WASM POC exists in the vendored kogwistar repo at kogwistar/rust/crates/kogwistar-wasm/ (no llm-wiki dependency).

## Prerequisites

- Rust toolchain 1.83+ with wasm32-unknown-unknown target installed:
  rustup target add wasm32-unknown-unknown
- A modern browser (Chrome/Firefox/Edge) with JavaScript enabled.
- A local HTTP server to serve the crate output (browsers block fetch and wasm instantiation from file://).

## Build

The proof crate is a **standalone workspace** at
`rust/crates/kogwistar-llm-wiki-wasm/`. It depends on the vendored kogwistar
checkout, which is not part of this repository, so it cannot be a member of the
application workspace: the Docker build and the application CI would have to
carry the whole kogwistar repository just to load the workspace manifest.

From `rust/crates/kogwistar-llm-wiki-wasm/`:

    cargo build --target wasm32-unknown-unknown --locked

Output lands in `rust/crates/kogwistar-llm-wiki-wasm/target/wasm32-unknown-unknown/debug/`:

- kogwistar_llm_wiki_wasm.wasm - raw compiled WebAssembly module

Generate the JS glue and split wasm with the wasm-bindgen CLI. The pinned
version is 0.2.130; install it once, preferably side by side so another crate
cannot replace it:

    cargo install --root rust/.tools/wasm-bindgen-0.2.130 wasm-bindgen-cli --version 0.2.130

    rust/.tools/wasm-bindgen-0.2.130/bin/wasm-bindgen \
      rust/crates/kogwistar-llm-wiki-wasm/target/wasm32-unknown-unknown/debug/kogwistar_llm_wiki_wasm.wasm \
      --out-dir rust/crates/kogwistar-llm-wiki-wasm/target/wasm32-unknown-unknown/debug --target web

Output lands in the same target directory:

- kogwistar_llm_wiki_wasm.js - wasm-bindgen glue
- kogwistar_llm_wiki_wasm_bg.wasm - compiled WebAssembly module (split by wasm-bindgen)

`rust/test-wasm-poc.ps1` and `rust/test-wasm-poc-tui.ps1` do all of this for
you, and copy the two files next to `browser_test.html`.

## Automated build and proof (TUI)

Two repositories take part in the proof, and each one owns its own crate and
proof page:

| Layer | Crate | Proof page | Repository |
| ----- | ----- | ---------- | ---------- |
| Core | `kogwistar-wasm` | <http://localhost:8000/browser_test.html> | `kogwistar/rust` |
| Application | `kogwistar-llm-wiki-wasm` | <http://localhost:8001/browser_test.html> | `rust/` |

The application crate depends on the vendored core crates, so the dependency
direction stays downstream to upstream. The application repository never copies
core assets: the core proof page is served from the core checkout.

### Application TUI

    powershell -NoProfile -ExecutionPolicy Bypass -File rust/test-wasm-poc-tui.ps1

The menu shows the artifact status of both crates and offers:

| Option | Action |
| ------ | ------ |
| 1 | Build the core crate |
| 2 | Build the application crate |
| 3 | Build both |
| 4 | Copy the artifacts to the serve directories |
| 5 | Serve the core page on 8000 and the application page on 8001 |
| 6 | Open both proof pages |
| 7 | Run the end-to-end proof (`tests/wasm_poc_e2e.py`) |
| 8 | Full pipeline: build both, serve, open |
| 0 | Exit |

### Core TUI

The core repository has its own TUI and never references this repository:

    powershell -NoProfile -ExecutionPolicy Bypass -File kogwistar/rust/test-wasm-poc-tui.ps1

### Build skipping

Both repositories reuse an artifact when it is already current and only rebuild
when a watched source file is newer than the artifact. `-SkipBuild` suppresses
the build entirely and warns instead of failing when the artifacts are missing;
`-ForceBuild` rebuilds even when nothing changed. Each crate installs its own
`wasm-bindgen-cli` version under `rust/.tools/`, so the core pin (0.2.126) and
the application pin (0.2.130) do not overwrite each other.

### End-to-end proof

    python tests/wasm_poc_e2e.py

The script serves both proof pages, drives the four-button sequence in Firefox
headless, and requires every step to report the `pass` result class and the
workload to report `consistent: true`.

## CI gates

Run the same checks CI runs on the workspace:

From `rust/`:

    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets --locked -- -D warnings
    cargo build --target wasm32-unknown-unknown --locked

From `rust/crates/kogwistar-llm-wiki-wasm/`:

    cargo fmt --all -- --check
    cargo clippy --all-targets --locked -- -D warnings
    cargo build --target wasm32-unknown-unknown --locked

The CI job "WASM PGlite proof crate" runs the second set. It checks out the
kogwistar core revision that carries the PGlite crates into `kogwistar/`
first, because the proof crate needs them.

The wasm_bindgen_test integration tests cannot execute on a headless Windows
runner; they require a browser via wasm-bindgen-test-runner (see Running the
wasm-bindgen tests).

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


## Proof of operation

Follow these steps to prove the WASM path is working end to end, from browser
HTTP/MCP request to LLM call, all in Rust compiled to WebAssembly with PGlite
as the graph store.

### 1. Build produces the expected artifacts

From `rust/`:

    cargo build --target wasm32-unknown-unknown -p kogwistar-llm-wiki-wasm

This produces `kogwistar_llm_wiki_wasm.wasm` (raw module). Generate the JS glue
and split wasm with the wasm-bindgen CLI (install once:
cargo install wasm-bindgen-cli --version ^0.2):

    wasm-bindgen rust/target/wasm32-unknown-unknown/debug/kogwistar_llm_wiki_wasm.wasm --out-dir rust/target/wasm32-unknown-unknown/debug --target web

Proof: `rust/target/wasm32-unknown-unknown/debug/` contains both:

- `kogwistar_llm_wiki_wasm.js` — wasm-bindgen glue
- `kogwistar_llm_wiki_wasm_bg.wasm` — compiled WebAssembly module (split by wasm-bindgen)

If either file is missing, the build did not succeed.

### 2. Serve and open the browser harness

Browsers block `fetch` and wasm instantiation from `file://`, so serve the
output directory with any local HTTP server, for example:

    python -m http.server 8000 --directory rust/target/wasm32-unknown-unknown/debug

Then open `http://localhost:8000/` plus the harness path, e.g.:

    http://localhost:8000/kogwistar-llm-wiki-wasm/tests/browser_test.html

(The harness is served from the crate output directory alongside the WASM
artifacts; adjust the path to where you place `browser_test.html`.)

### 3. Four-button proof sequence

Click the buttons in order and confirm each reports `pass`:

| Step | Button | What it proves |
|---|---|---|
| 1 | **Load WASM** | wasm-bindgen module initialises and the .wasm binary instantiates. |
| 2 | **Bind database** | `bind_database` accepts the in-page PGlite instance; `database_bound` becomes true. |
| 3 | **Run workload** | `run_workflow_graph_workload(`pglite_poc`)` runs the shared kogwistar SQL workload against PGlite and returns a `WorkflowGraphSummary`. |
| 4 | **Server version** | `server_version()` issues `SELECT version()` across the wasm-bindgen boundary and returns a non-empty version string. |

Expected `WorkflowGraphSummary` fields (from the **Run workload** button):

- `executed_by` == `rust-wasm`
- `consistent` == `true`
- `nodes_loaded` > 0
- `edges_loaded` > 0
- `endpoints_resolve` == `true`
- `edge_evidence_accepted` == `true`
- `missing_evidence_rejected` == `true`

`consistent: true` is the end-to-end proof: the workflow graph loaded, every edge endpoint resolved to a loaded node, a proposal citing visible edge evidence was accepted, and one citing an unknown id was rejected — all executed by Rust in WASM.

### 4. Inspect with browser DevTools

Open Chrome/Firefox DevTools:

- **Console**: each button logs a `pass`/`fail` line; confirm no red errors.
- **Network**: confirm `kogwistar_llm_wiki_wasm_bg.wasm` is fetched with HTTP 200 (not blocked by `file://`).
- **Application → Storage**: PGlite IndexedDB-backed files are created in the browser origin.

### 5. Run the CI gates locally

    cargo fmt --all -- --check
    cargo clippy --target wasm32-unknown-unknown -p kogwistar-llm-wiki-wasm --all-targets -- -D warnings
    cargo build --target wasm32-unknown-unknown -p kogwistar-llm-wiki-wasm

All three must complete with exit code 0. `cargo test --workspace` also runs in CI but the `wasm_bindgen_test` integration tests require a browser via `wasm-bindgen-test-runner` and cannot execute headless on Windows.

### What constitutes proof

The PGlite POC is proven working when all of the following hold:

- The .js and .wasm artifacts build without errors.
- All four harness buttons report `pass` in the browser.
- `consistent` is `true` in the `WorkflowGraphSummary`.
- `server_version()` returns a non-empty string.
- The three CI gates pass locally.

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
- Core-only WASM POC (vendored kogwistar): kogwistar/rust/crates/kogwistar-wasm/
- Shared workload contract: kogwistar/rust/crates/kogwistar-store-pglite/src/workload.rs

## Commit history

- df63973 feat(wasm): add kogwistar-llm-wiki-wasm PGlite POC crate
- c24e7a2 feat(wasm): add wasm-bindgen tests and browser harness for PGlite POC

## CI reminder

Watch GitHub CI results after every push; do not push and forget. The rust CI job runs cargo fmt --all -- --check, cargo test --workspace --all-targets --locked, and cargo clippy --workspace --all-targets --locked -- -D warnings.
