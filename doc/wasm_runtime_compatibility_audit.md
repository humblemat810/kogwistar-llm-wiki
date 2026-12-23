# WASM Runtime and Semantic Compatibility Audit

Scope: the `kogwistar` core workspace (`kogwistar/rust`) and the
`kogwistar-llm-wiki` application Rust workspace.

Status: **audit only**. No production source was modified. Every proposed
change in section H is listed separately and was not applied.

Targets are reported independently:

| Target | Meaning |
|--------|---------|
| native | `x86_64-pc-windows-msvc` (Rust 1.97.1) |
| browser | `wasm32-unknown-unknown` executed in Chromium 151 and Firefox 1543 |
| wasi | `wasm32-wasip1`, compile-checked only. No WASI runtime was executed. |

Browser WASM support is **not** inferred from WASI support, and WASI support is
not inferred from browser support.

---

## A. Crate-by-crate capability matrix

The five levels are independent. A crate that compiles is not thereby
available at runtime, semantically equivalent, or operationally reliable.

Levels: **C** compiles, **A** public API available on the target,
**R** runtime tested in a browser, **S** semantically equivalent to native,
**O** operationally reliable.

### kogwistar core workspace

| Crate | C(browser) | C(wasi) | A | R | S | O | Notes |
|-------|-----------|---------|---|---|---|----|-------|
| `kogwistar-contracts` | yes | yes | yes | yes | yes | yes | 3 delegation + 5 replay checks ran in both browsers |
| `kogwistar-runtime` | yes | yes | yes | yes | yes | yes | Pure: contracts, serde, sha2, hex |
| `kogwistar-store` | yes | yes | yes | yes | yes | yes | Trait surface only; all traits are `Send + Sync` with `impl Future + Send` |
| `kogwistar-store-memory` | yes | yes | yes | yes | yes | yes | 6 checks in both browsers; `Arc<RwLock<State>>` is safe single-threaded |
| `kogwistar-store-sql` | yes | yes | yes | yes | yes | yes | Single source of truth for the graph/event SQL |
| `kogwistar-store-pglite` | yes | yes | yes | yes | **divergent** | no | 13 checks pass in both browsers, but see finding **D-1** |
| `kogwistar-engine` | yes | yes | partial | partial | partial | no | `embedding.rs` gates the HTTP provider behind `cfg(not(target_arch = "wasm32"))`; the shared profile and canonical-embedding logic stays portable |
| `kogwistar-agent` | yes | yes | yes | yes | yes | partial | The harness, delegation and attenuation ran in both browsers; see **D-3** for what is missing |
| `kogwistar-wasm` | yes | yes | yes | yes | yes | partial | Compiles for WASI, but it is a `wasm-bindgen` module and has no WASI entry point |
| `kogwistar-store-sqlite` | **no** | **no** | no | no | n/a | n/a | Browser: `fs2` has no `sys` module. WASI: `libsqlite3-sys` build script needs `clang` for the target |
| `kogwistar-store-postgres` | **no** | **no** | no | no | n/a | n/a | `tokio` `net`/`rt-multi-thread`; `mio` refuses the target |
| `kogwistar-store-chroma` | **no** | **no** | no | no | n/a | n/a | `reqwest`'s browser backend yields `!Send` futures against `+ Send` store traits |
| `kogwistar_store_graph` | **no** | **no** | no | no | n/a | n/a | `pyo3` + `postgres` (sync TCP) |
| `kogwistar-api` | **no** | **no** | no | no | n/a | n/a | `axum`/`tokio` `net`/`signal`/`rt-multi-thread`; `rusqlite` bundled |
| `kogwistar-python` | **no** | **no** | no | no | n/a | n/a | `pyo3` extension module; CPython does not exist in a browser |

### kogwistar-llm-wiki application workspace

| Crate | C(browser) | A | R | S | O | Notes |
|-------|-----------|---|---|---|----|-------|
| `kogwistar-llm-wiki-observability` | yes | yes | no | untested | untested | OTLP HTTP exporter over an injectable transport; browser adapter verified separately in the app proof |
| `kogwistar-llm-wiki-port` | **no** | no | no | n/a | n/a | Blockers: `hostname`, `uuid` without `js`, `reqwest::blocking`, blocking TCP MCP server |
| `kogwistar-llm-wiki-python` | n/a | n/a | n/a | n/a | n/a | PyO3 |
| `kogwistar-wasm-workbench` | yes | yes | yes | yes | partial | The browser workbench layer. It moved to its own repository, `kogwistar-wasm-workbench`, and the proof passes in Chromium and Firefox |

---

## B. Dependency blocker table

Exact paths, from `cargo tree -e features -i <dep> --target wasm32-unknown-unknown`.

| Blocker | Exact path | Affects | Smallest viable fix |
|---------|-----------|---------|--------------------|
| `mio` | `kogwistar-api` -> `tokio` (features `net`, `signal`) -> `mio` (features `net`, `os-ext`, `os-poll`) | api, store-postgres, store-graph | Move HTTP serving behind an adapter; keep `tokio` to `rt`/`time`/`sync` on wasm |
| `tokio` `rt-multi-thread` | `kogwistar-api` -> `tokio` (feature `rt-multi-thread`); `kogwistar-store-pglite` feature `native` -> `tokio` (features `macros`, `rt-multi-thread`) | api, store-pglite `native` feature | The `native` feature is already correctly optional; the api crate must not request it unconditionally |
| `fs2` | `kogwistar-api` -> `fs2` (default); `kogwistar-store-sqlite` -> `fs2` (default) — both **direct** dependencies | store-sqlite, api | Make `fs2` a `cfg(not(target_arch = "wasm32"))` dependency and inject a browser authority-lock adapter |
| `getrandom` 0.4 | `rand` 0.10 -> `getrandom` 0.4; reached from `postgres-protocol` -> `postgres-types` -> `tokio-postgres` -> `deadpool-postgres` -> `kogwistar-store-postgres`, and `postgres` 0.19 -> `kogwistar_store_graph` | store-postgres, store-graph | Native-only crates; no browser fix needed |
| `reqwest` browser backend | `kogwistar-store-chroma` -> `reqwest` (features `json`, `rustls-tls`); browser backend wraps `js_sys::futures::JsFuture` = `Rc<RefCell<...>>` | store-chroma | Add a non-`Send` WASM variant of the store traits, or keep Chroma native-only and use the browser's PGlite vector path |
| `reqwest::blocking` | `kogwistar-llm-wiki-port` -> `reqwest` (feature `blocking`); the module is absent on wasm (`cannot find 'blocking' in 'reqwest'`) | llm-wiki port | Replace blocking calls with the async client plus `wasm_bindgen_futures::spawn_local` |
| `hostname` | `kogwistar-llm-wiki-port` -> `hostname` 0.3 (`Unsupported target OS!`) | llm-wiki port | Inject a host-identity provider; the browser adapter supplies a configured value |
| `uuid` v4 | `kogwistar-llm-wiki-port` -> `uuid` (feature `v4`, no `js`) | llm-wiki port | Add `[target.'cfg(target_arch = "wasm32")'.dependencies] uuid = { features = ["js"] }`, as the core crates already do |
| `pyo3` | `kogwistar-python` -> `pyo3` (`extension-module`, `generate-import-lib`, `abi3-py312`); `kogwistar_store_graph` -> `pyo3` (`abi3`, `auto-initialize`) | python, store-graph | Native-only |
| `libsqlite3-sys` | `rusqlite` (feature `bundled`) -> `libsqlite3-sys` 0.40 build script | store-sqlite, api, python (WASI only) | Browser resolves `rusqlite` to `sqlite-wasm-rs`; WASI needs a target clang |
| `tokio-postgres` / `deadpool-postgres` | `kogwistar-store-postgres` -> `deadpool-postgres` (feature `rt_tokio_1`) -> `tokio-postgres` -> `postgres-protocol` | store-postgres | Native-only |
| `std::thread` | compiles for wasm, **panics at runtime** ("threads are not supported") | any crate spawning OS threads | Avoid; use `current_thread` tokio or `wasm_bindgen_futures::spawn_local` |
| `tokio` `rt-multi-thread` | explicit `compile_error!` on wasm: *"Only features sync,macros,io-util,rt,time are supported on wasm"* | any crate enabling it | `current_thread` only |

### Verified platform behaviour

| Behaviour | wasm32-unknown-unknown | wasm32-wasip1 |
|-----------|------------------------|----------------|
| `tokio` `current_thread` | compiles and runs | compiles |
| `tokio` `rt-multi-thread` | compile error | compile error |
| `std::thread::spawn` | compiles, panics at runtime | compiles |
| `reqwest::blocking` | module absent | module absent |

---

## C. Public APIs that compile but are unusable at runtime

- `kogwistar-wasm` compiles for `wasm32-wasip1`, but it is a `wasm-bindgen`
  module: there is no WASI entry point and no way to load it without a JS
  host. Compiles, not usable.
- `kogwistar-engine`'s HTTP embedding provider is compiled out on wasm by
  `#[cfg(not(target_arch = "wasm32"))]`. The shared `EmbeddingProfile`,
  provider identity and dimension checks remain available; the network
  provider does not.
- `kogwistar-agent`'s `AgentHarness` and `AsyncAgentHarness` are available on
  wasm, but `WorkflowRuntimeLike` has **no production implementation** in the
  core workspace — only `kogwistar-agent/tests/agent_surface.rs` defines a
  `FakeRuntime`. A browser or native host must supply one.
- `PgliteStore::upsert_graph_projection_record` compiles everywhere and is
  the documented trait path, but it only works on a database that happens to
  have the pgvector extension installed. See **D-1**.

---

## D. Runtime-tested functionality

Commands, targets, and environments. Everything below was **executed**.

### Native parity run

```
cd ../kogwistar-wasm-workbench/crates/kogwistar-wasm-audit
cargo test --test native_parity -- --nocapture
```

Result: **45/45 shared checks pass**, native `x86_64-pc-windows-msvc`, Rust
1.97.1, against a real PGlite 0.6.1 server over the Postgres wire protocol.

| Scenario | Checks | Covers |
|----------|--------|--------|
| `contracts` | 4 | `canonical_json`, `stable_id`, `stable_id_from_json` |
| `event_replay` | 5 | shared golden fixture `contracts/golden/event-replay.json`: replay, ordering, supersession, tombstone |
| `delegation` | 7 | shared golden fixture `contracts/golden/delegation-authority-v1.json`: authority, attenuation, child state, bounded output |
| `revision` | 5 | redirect resolution, as-of resolution, edge redirect, tombstone |
| `memory_store` | 6 | graph write, graph read, vector query, event append, event replay, vector collection |
| `pglite` | 13 | schema, committed group, rollback, revision, tombstone delete, error propagation |
| `agent` | 5 | harness construction, capability attenuation, workflow run, authority propagation, checkpoint resume |

### Browser runs

```
cd rust/crates/kogwistar-wasm-audit
cargo build --target wasm32-unknown-unknown
rust/.tools/wasm-bindgen-0.2.130/bin/wasm-bindgen.exe \
  target/wasm32-unknown-unknown/debug/kogwistar_wasm_audit.wasm \
  --out-dir browser/pkg --target web
$env:PLAYWRIGHT_MODULE="file:///.../frontend/node_modules/playwright/index.mjs"
node browser/audit_e2e.mjs --browser chromium
node browser/audit_e2e.mjs --browser firefox
```

Result: **Chromium 10/10 driver checks, Firefox 10/10 driver checks**, both
running **45/45 shared scenario checks**, and both agreeing with the native
run check by check (same scenario, same check name, same outcome, same count).

Browser-specific checks that are *not* part of the 45:

- the committed node survived the browser reload
- the committed event survived the browser reload
- the committed node survived the abrupt page termination

All three passed in both browsers.

### The existing core and application proofs

- Core: `kogwistar/scripts/pglite/browser/proof_e2e.mjs` -> **16/16 checks
  pass** in Chromium (workflow load, inspection, ACL grant/deny, vector query,
  commit, reload persistence).
- Application: the browser workbench proof in `kogwistar-wasm-workbench` ->
  **7/7 checks pass** in Chromium and Firefox (load wasm, bind database, run
  workload, server version, no page errors, browser selected).

### What was compile-checked but never executed

- Every `wasm32-wasip1` result in this document is a **compile check**. No WASI
  runtime was started.
- `cargo test --no-run` was used only to compile the native parity test; it
  was then executed with `cargo test`.

### CI evidence for this audit

Pull request 64, commit `000df2b`. All four workflows completed with
`success`:

| Workflow | Conclusion |
|----------|------------|
| CI | success |
| Slot and runtime benchmarks | success |
| Experimental PyPy 3.12 beta | success |
| PyPy 3.11 CI container smoke | success |

Within `CI`, the `Root Rust port checks` and `WASM PGlite proof crate` jobs
both passed, together with `Python lint`, `MCP container smoke (interop)`,
`Obsidian source contract`, the three `Provider-free Python tests` matrix
cells and `Compare Python resource reports`.

The audit crate's own native and browser gate is **not** yet a CI job. It is
listed as item H.2 #8 and is deliberately left out of this audit, because
adding it needs a browser-capable runner and the PGlite vendor assets in CI.

---

## E. Native/browser semantic parity report

The native run and the browser run execute the **same Rust functions** from
`src/scenarios.rs` against the **same embedded golden fixtures** (embedded
with `include_str!`, so the bytes are identical). The driver compares them
check by check.

**Result: no semantic difference on the 45 shared checks.**

### Divergences found

**D-1 — `PgliteStore` trait upsert hard-codes a pgvector cast.**
Classification: **shared implementation defect**, not a WASM limitation.

- `PgliteStore::ensure_schema` calls
  `ensure_graph_schema_sql(schema, dim, use_pgvector = false)`, which creates
  `embedding TEXT` and issues
  `ALTER TABLE ... ALTER COLUMN embedding TYPE TEXT USING embedding::TEXT`.
- `PgliteStore::upsert_graph_projection_record` inlines
  `$4::TEXT::vector` instead of calling
  `upsert_graph_projection_statement(..., use_pgvector = false)`.
- The shared statement builder is correct: it emits `$4` when pgvector is off
  and `$4::TEXT::vector` when it is on.
- Native measurement: the PGlite server installs pgvector
  (`CREATE EXTENSION IF NOT EXISTS vector`), so the cast resolves, Postgres
  converts `vector` to `text` by I/O, and the stored value is `[1,0,0]`.
- Browser measurement: the in-page PGlite has no pgvector, so the statement
  fails with `type "vector" does not exist`.
- The two forms store **byte-identical values**. Measured on the native
  server: `$4::TEXT::vector` stored `[1,0,0]`; plain `$4` stored `[1,0,0]`.
- Therefore replacing the inline cast with the shared builder call is
  semantically neutral natively and unblocks the browser. This is the root
  cause of the earlier `extension vector is not available` report.

**D-2 — a projection record with its own workspace/graph-space scope cannot be
deleted.** Classification: **shared implementation**, identical on both
targets.

`delete_graph_projection_record` matches on a namespace-only scope, while
`upsert_graph_projection_record` writes the record's own scope. A record whose
metadata carries `workspace_id` or `graph_space` never matches the delete
predicate. The audit uses the namespace-only scope that the PGlite projection
store actually supports, and records this as an observation.

**D-3 — the agent call chain has no production runtime.** Classification:
**shared interface only**. `WorkflowRuntimeLike` has only a test
implementation in the core. The audit supplies one over the shared
`PgliteTransport`; both browsers ran the real `AgentHarness` through it.

---

## F. Features that must remain native-only

| Feature | Reason |
|---------|--------|
| `kogwistar-store-postgres` | TCP sockets through `tokio-postgres`; no browser equivalent |
| `kogwistar-store-graph` | `pyo3` + synchronous `postgres` TCP client |
| `kogwistar-api` (axum HTTP server) | `tokio` `net`/`signal`; browsers cannot listen on TCP |
| `kogwistar-python` | CPython extension module |
| `llm-wiki` MCP HTTP/stdio server (`mcp_http_server.rs`) | blocking TCP listener |
| `llm-wiki` `llm_client.rs`, `configuration/auth.rs`, `embeddings/vllm_remote.rs` | `reqwest::blocking` |
| `llm-wiki` daemon and maintenance supervisors | OS process supervision and background loops |
| `llm-wiki` `runtime_support.rs` host identity | `hostname::get()` |
| `llm-wiki` SQLite metadata store | `fs2` advisory file locks |
| Chroma HTTP store in the current trait shape | the `+ Send` store traits reject the browser `reqwest` futures |
| ~~llm-wiki call pacing + maintenance pacing state~~ | **now shared** (M14 note below) |


---

## G. Minimal proposed browser architecture

Native concurrency guarantees are preserved. Nothing requires removing `Send`
or `Sync` from a shared trait.

**1. Keep the shared domain crates unchanged.**
`kogwistar-contracts`, `kogwistar-runtime`, `kogwistar-store`,
`kogwistar-store-memory`, `kogwistar-store-sql`, `kogwistar-store-pglite`,
`kogwistar-engine` and `kogwistar-agent` stay exactly as they are, including
their `Send + Sync` trait bounds and their `impl Future + Send` signatures.

**2. Move only the `!Send` JavaScript work behind a local task.**
This is the pattern the existing core browser transport already uses and the
audit proves it works end to end:

- the browser transport is zero-sized; the `JsValue` database handle lives in
  a thread-local, not in the transport;
- the `!Send` promise await runs inside `wasm_bindgen_futures::spawn_local`;
- the `Send` future the shared trait sees only awaits a `Send`
  `futures_channel::oneshot` receiver.

Result: `PgliteTransport: Send + Sync` holds in the browser, and so does
`WorkflowRuntimeLike: Send + Sync` over it. The agent harness therefore runs
in the browser **without weakening a single native bound**.

**3. Platform adapters, one per concern.**

| Concern | Native adapter | Browser adapter |
|---------|---------------|-----------------|
| Database transport | `PgliteTcpTransport` | `PgliteWasmTransport` (spawn_local + oneshot) |
| HTTP | `reqwest` async over TLS | `reqwest` browser backend over `fetch` (already used by the OTLP exporter) |
| Randomness | `getrandom` | `uuid` `js` feature, or `crypto.getRandomValues` |
| Host identity | `hostname::get()` | an injected configured value |
| Storage lock | `fs2` file lock | an OPFS/IndexedDB authority adapter |
| Timers | `tokio::time` | `tokio` `current_thread` or `setTimeout` |

**4. One shared semantics, three execution models.**
Domain semantics live in the shared crates and are executed by the native
tests, the browser WASM module and (later) a WASI build from the same source.
Only the adapters differ.

---

## H. Prioritized code changes

Nothing below was applied during this audit.

### H.1 Required for browser execution

| # | Change | Where | Why | State |
|---|--------|-------|-----|-------|
| 1 | Replace the inlined `$4::TEXT::vector` in `PgliteStore::upsert_graph_projection_record` with `upsert_graph_projection_statement(..., use_pgvector = false)` | `kogwistar-store-pglite/src/store.rs` | Fixes D-1. Neutral natively, unblocks the browser | **DONE**, `kogwistar` PR 92 |
| 2 | Add `[target.'cfg(target_arch = "wasm32")'.dependencies] uuid = { workspace = true, features = ["js"] }` | `kogwistar-llm-wiki-port/Cargo.toml` | `uuid::Uuid::new_v4()` does not compile on wasm without a randomness source | **DONE** |
| 3 | Replace `hostname::get()` with an injected host-identity provider | `kogwistar-llm-wiki-port/src/daemons/runtime_support.rs` | `hostname` does not compile on wasm | **DONE** |
| 4 | Replace `reqwest::blocking` with the async client | `kogwistar-llm-wiki-port/src/{http_client.rs,llm_client.rs,configuration/auth.rs,otel.rs,embeddings/vllm_remote.rs}` | `reqwest::blocking` does not exist on wasm | **DONE** |
| 5 | Make `fs2` a non-wasm dependency and add a browser authority-lock adapter | `kogwistar-store-sqlite` | `fs2` has no wasm `sys` module | **DONE**, `kogwistar` PR 92. The browser authority is the origin itself: a browser database lives in the origin's own storage, so no second process can reach it. `kogwistar-api` keeps `fs2`: it is a native crate, and the axum server and the tokio `net` runtime cannot exist in a browser |

### H.2 Required for semantic parity

| # | Change | Where | Why | State |
|---|--------|-------|-----|-------|
| 6 | Make `delete_graph_projection_record` match the scope it wrote | `kogwistar-store-pglite/src/store.rs` | Fixes D-2 | **DONE**, `kogwistar` PR 92 |
| 7 | Provide a production `WorkflowRuntimeLike` implementation over `PgliteTransport` | `kogwistar-agent-pglite` | Today only a test fake exists | **DONE**, `kogwistar` PR 92 |
| 8 | Add the shared audit crate to CI as a native + browser gate | `kogwistar-wasm-workbench/.github/workflows/ci.yml` | The 45-check parity run must not regress | **DONE**, in the new browser-layer repository |

### H.5 The browser layer moved to its own repository

The browser workbench runtime, the parity gate, the browser CI job, the build
and serve scripts and the tutorial now live in `kogwistar-wasm-workbench`, a
sibling of the core and the product. The product and the core do not carry a
browser build.

The product's Rust crate stays a native crate. After H.1 items 2, 3 and 4 the
measured remaining blockers for `wasm32-unknown-unknown` are:

| Remaining blocker | Source | Why it stays native |
|-------------------|--------|--------------------|
| `ring` | `jsonwebtoken` | The JWT verification path uses ring's RSA directly. A browser would need a WebCrypto adapter. |
| `tokio` `net` | the MCP and workbench HTTP servers | A browser cannot listen on a TCP socket. |

Both are listed in section F as native-only features. The browser's own LLM
call and authentication live in the browser layer, over `fetch`.

### H.3 Required for production reliability

| # | Change | Where | Why |
|---|--------|-------|-----|
| 9 | Declare a browser-storage durability contract distinct from SQL transaction atomicity | `kogwistar-store-pglite` docs | A committed transaction is not a durable browser write |
| 10 | Add an OPFS/IndexedDB quota-exceeded and quota-exhausted test | browser audit | Storage failures are currently untested |
| 11 | Add CORS/CSP failure coverage for the OTLP browser exporter | `kogwistar-llm-wiki-observability` | Exporter delivery limits are documented but untested |
| 12 | Add a background-tab throttle and page-shutdown flush test | browser audit | Periodic flush and `visibilitychange` are unverified under throttling |

### H.4 Optional improvements

| # | Change | Where | Why |
|---|--------|-------|-----|
| 13 | Add a `wasm32-wasip1` runtime gate with a WASI host | CI | WASI is currently compile-checked only |
| 14 | Add a non-`Send` store trait variant for Chroma in the browser | `kogwistar-store` | Would let the browser talk to a Chroma server directly |
| 15 | Add `wasm-bindgen-test` integration to the audit crate | `kogwistar-wasm-workbench/crates/kogwistar-wasm-audit` | Would give per-test browser reporting inside `cargo test` |

---

## Reproduction

```
# native
cd rust/crates/kogwistar-wasm-audit
cargo test --test native_parity -- --nocapture

# browser
cargo build --target wasm32-unknown-unknown
rust/.tools/wasm-bindgen-0.2.130/bin/wasm-bindgen.exe \
  target/wasm32-unknown-unknown/debug/kogwistar_wasm_audit.wasm \
  --out-dir browser/pkg --target web
$env:PLAYWRIGHT_MODULE="file:///C:/Users/chanh/Documents/kogwistar-llm-wiki/frontend/node_modules/playwright/index.mjs"
node browser/audit_e2e.mjs --browser chromium
node browser/audit_e2e.mjs --browser firefox
```

Reports are written to
`../kogwistar-wasm-workbench/crates/kogwistar-wasm-audit/target/native-audit-report.json`
and
`../kogwistar-wasm-workbench/crates/kogwistar-wasm-audit/target/browser-audit-report.json`.

The audit crate and the browser workbench runtime moved to the
`kogwistar-wasm-workbench` repository, which owns the browser layer and its CI
gate. The core and the product repositories do not carry a browser build.

The audit crate is a standalone workspace. It depends on the vendored core
crates by path, so it never joins the core workspace manifest and never
changes a production crate's public API.

> **M14 pacing parity note** (2026-12-23): the maintenance daemon pacing knobs
> (`maintenance_call_interval_ms`, `maintenance_job_cooldown_ms`, poll/background
> interval seconds) and the provider call pacer now have Rust implementations in
> `call_pacing.rs` / `maintenance_control.rs`. The blocking `enforce()` path stays
> native-only (`#[cfg(not(target_arch = "wasm32"))]`); browser hosts reuse the same
> domain logic by injecting their own clock via `IntervalGate::enforce_at(now_ms)`,
> matching the Python `IntervalProviderCallPacer` debt-carry semantics. Only the OS
> process supervision layer of the daemon remains native-only.
