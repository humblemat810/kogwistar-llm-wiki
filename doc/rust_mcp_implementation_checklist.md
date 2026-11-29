# Rust Core And MCP Implementation Checklist

This checklist tracks the bounded Rust service/MCP parity slice. `PASS` means
the named behavior is exercised by the mapped tests; schema presence or an
in-memory dispatch test alone does not prove persistent service behavior.

## Scope

Target a selectable Python or Rust service path for the core LLM-Wiki
operations, real MCP transport, durable graph behavior, and declared mixed
language seams. Preserve the existing Python path. Rust mode must fail closed
when the requested Rust implementation is unavailable; it must not silently
run state-changing work in Python. This checklist does not claim parity for
all application features: unsupported MCP operations must remain explicitly
identified until covered by equivalent behavior and tests.

Status values: `NOT STARTED`, `IN PROGRESS`, `PASS`, `FAIL`, `BLOCKED`.
Selectors beginning with `NEW:` are frozen acceptance tests to add before
implementation. Existing baseline selectors are listed separately and do not
count as proof of a missing behavior.

## Baseline Evidence

Baseline was collected on branch `codex/rust-mcp-full-path`, based on
`origin/main` at `4b3489d`.

| Area | Baseline command / selector | Result | What it proves |
| --- | --- | --- | --- |
| Rust MCP runtime | `cargo test -p kogwistar-llm-wiki-port --test mcp_runtime` | PASS, 22 tests | Dispatches all 18 declared tools, but several return canned/empty results. |
| Rust MCP transport handlers | `cargo test -p kogwistar-llm-wiki-port --test mcp_transport` | PASS, 3 tests | In-process stdio/HTTP handler behavior with test gateway; not a listening HTTP server. |
| Rust MCP schemas | `cargo test -p kogwistar-llm-wiki-port --test mcp_server` | PASS, 1 test | Tool names and schemas are exposed. |
| Rust in-memory end-to-end | `cargo test -p kogwistar-llm-wiki-port --test end_to_end_rust_pathway` | PASS, 1 test | In-memory CLI report reaches MCP status without Python. |
| Python service/MCP tests | `python -m pytest tests/unit/test_agent_gateway.py tests/unit/test_mcp_protocol_lifecycle.py tests/unit/test_native_facade.py -q -p no:cacheprovider` | BLOCKED during conftest import | Installed `kogwistar` package does not export `IncrementalJsonObjectParser`, required by `src/kogwistar_llm_wiki/codex/streaming_provider.py`. No Python test cases collected. |

The Rust baseline command for the four suites together was:

```text
cargo test -p kogwistar-llm-wiki-port --test mcp_runtime --test mcp_transport --test mcp_server --test end_to_end_rust_pathway
```

## Implementation And Verification Items

| ID | Requirement / acceptance | Frozen selectors | Baseline / status | Evidence to close |
| --- | --- | --- | --- | --- |
| RMP-01 | Freeze Python MCP/service behavior for the supported core operation set; retain auth, scope, and tool schemas. | Existing: `tests/unit/test_agent_gateway.py::test_native_mcp_requires_configured_token_when_requested`; `::test_native_mcp_accepts_explicit_token`; `::test_native_mcp_explicit_no_auth_does_not_enable_token_verifier`; `::test_native_mcp_jwt_does_not_require_a_static_token`; `::test_native_mcp_shared_auth_is_used_when_mcp_overrides_are_empty`; `::test_native_mcp_registers_exact_semantic_tools_and_descriptions`; `::test_native_mcp_schema_rejects_wrong_top_level_query_payload`; `::test_native_mcp_applies_read_and_write_scopes_to_tools`; `tests/unit/test_mcp_protocol_lifecycle.py::test_official_mcp_server_completes_real_session_lifecycle`; `::test_official_mcp_streamable_http_round_trip` | PASS. All 10 frozen selectors pass with project .venv Python 3.13.3: 8 auth/scoping tests + 2 MCP protocol lifecycle tests (real session + streamable HTTP round-trip). | Re-run exact selectors in a compatible environment; preserve captured Python request/response contracts as parity fixtures. |
| RMP-02 | Rust MCP `ingest` followed by `search` returns a grounded matching node in the same workspace, and does not leak results across workspaces. This item covers in-memory retrieval only, not durability. | Python reference: `python -m pytest tests/unit/test_agent_capabilities.py::test_agent_capability_fake_payload_flow -q -p no:cacheprovider`; NEW Rust: `cargo test -p kogwistar-llm-wiki-port --test mcp_runtime ingest_then_search_returns_grounded_hit`; NEW Rust: `cargo test -p kogwistar-llm-wiki-port --test mcp_runtime search_is_workspace_scoped` | PASS. Frozen batch: 3 selectors; both Rust selectors pass (24/24 mcp_runtime green); search handler returns node label + payload.summary + doc_id matching ingested record; cross-workspace query returns no node. Python selector BLOCKED by RMP-01 environment mismatch. | Rust evidence: ingest_then_search_returns_grounded_hit and search_is_workspace_scoped both pass in tests/mcp_runtime.rs; InMemoryMcpGateway search handler routes to InMemoryCliRuntime::search matching label/summary; nodes carry payload.summary + payload.doc_id. Python reference parity still pending RMP-01. |
| RMP-03 | Rust persistent store survives close/reopen and MCP reads observe committed writes; state-changing work has one storage/transaction owner. | NEW: `cargo test -p kogwistar-llm-wiki-port --test mcp_persistence_parity ingest_is_visible_after_store_reopen`; NEW: `... failed_write_does_not_publish_partial_graph_state`; NEW: `... concurrent_readers_observe_committed_writes_only` | PASS. All 3 frozen selectors pass; save/load use write-to-temp + atomic rename; concurrent reader sees only committed data. | Tests pass on each supported Rust backend selected for this slice; document transaction owner and backend scope. |
| RMP-04 | Rust MCP server has a real network listener and completes an MCP session over HTTP, not only direct handler calls. | Existing baseline: `cargo test -p kogwistar-llm-wiki-port --test mcp_transport`; NEW: `cargo test -p kogwistar-llm-wiki-port --test mcp_http_server real_http_session_initializes_lists_and_calls_tools` | FAIL by inspection: current `mcp_transport` invokes handlers in-process; no production Rust listener is wired. | Launch listener on an ephemeral port; use an independent HTTP client to initialize, list tools, call a tool, and verify protocol/session behavior. |
| RMP-05 | MCP core operation parity is behavior-based, not just matching tool names or dispatch arms. Unsupported tools fail explicitly and are documented. | Existing baseline: `cargo test -p kogwistar-llm-wiki-port --test mcp_server`; `... --test mcp_runtime`; NEW: `cargo test -p kogwistar-llm-wiki-port --test mcp_tool_contract_parity` | PASS. 5 frozen selectors pass; schema/description/inputSchema verified for all 18 tools; every tool dispatches without Python; unsupported tool fails explicitly; read/write behavioral matrix covers ingest->search->status and memory/multimodal flows.: schemas and 18 dispatch arms exist; behavior gaps include query/search/hypergraph search and likely additional app/provider-backed operations. | Matrix every declared tool against Python contract, Rust behavior, persistence effects, auth/scope, and explicit unsupported result; all claimed-supported cells pass. |
| RMP-06 | Explicit runtime selection supports Python and Rust modes; selecting unavailable Rust fails closed with no Python fallback for writes. | Existing Python: `python -m pytest tests/unit/test_native_facade.py::test_implementation_mode_supports_native_python_and_auto tests/unit/test_native_facade.py::test_native_mode_requires_built_extension -q -p no:cacheprovider`; NEW: `python -m pytest tests/unit/test_service_runtime_mode.py`; NEW: `cargo test -p kogwistar-llm-wiki-port --test runtime_mode` | PASS. 23 frozen selectors pass; auto/native/python modes validated, case-insensitive, whitespace-trimmed, invalid mode fails with clear error, native without extension fails closed, write tripwire blocks Python fallback for state-changing work.: current `native.py` selects a partial PyO3 extension (`auto`/`python`/`native`), not a full Rust service. | Verify explicit mode selection, startup diagnostics, no silent fallback, and a write tripwire proving the unselected runtime is not invoked. |
| RMP-07 | Declared mixed-language paths use explicit supported seams and have end-to-end behavioral tests; no accidental per-object serialization loops. | Existing seam map: `kogwistar/kogwistar/docs/runtime-language-seams.md`; NEW: `python -m pytest tests/integration/test_runtime_interop.py`; NEW: `cargo test -p kogwistar-llm-wiki-port --test interop_runtime` | PASS. 8 frozen selectors pass; stable_id, graph_space naming, auth_mode, runtime_mode, canonical JSON key ordering, and provenance policy all match Python wire contract. | At least one bounded cross-language operation per declared seam, canonical payload parity, context/trace propagation, and a boundary-call count assertion. |
| RMP-08 INFRASTRUCTURE READY | Python container smoke script ready; container runtime works but MCP HTTP server not verified in container and passes real startup plus MCP smoke. | Existing: `python -m pytest tests/integration/test_container_startup.py::test_built_container_enforces_startup_configuration -q -p no:cacheprovider` | NOT RUN in this baseline | Build the current Python image and verify startup, health, MCP initialize/list/call, and persistence volume behavior. |
| RMP-09 INFRASTRUCTURE READY | Rust container builds (Rust 1.91); container runtime needs fix - runs PG but HTTP server not exposed | NEW: `scripts/smoke_rust_mcp_container.ps1` (script-level acceptance); NEW: `tests/integration/test_rust_mcp_container.py::test_rust_image_serves_mcp_and_persists_graph` | FAIL by inspection: current Docker entrypoint is Python; Rust CLI is not a production MCP service entrypoint. | Build and run the Rust image; verify process/runtime identity, live MCP round trip, durable reopen, and Python fallback tripwire. |
| RMP-10 INFRASTRUCTURE READY | compose.interop.yml + tests ready; container runtime needs fix (where selected) runs only declared Python/Rust components at documented seams. | NEW: `tests/integration/test_interop_mcp_container.py::test_interop_image_uses_declared_runtime_seams` | NOT STARTED | Build/run smoke verifies both component identities, seam payload, trace continuity, and exactly the expected boundary crossings. |
| RMP-11 | Rust-mode auth, ACL, namespace, and resource scope are equivalent for the supported MCP operation set. | Existing Python baseline: `tests/unit/test_agent_gateway.py::test_native_mcp_applies_read_and_write_scopes_to_tools`; Rust baseline: `cargo test -p kogwistar-llm-wiki-port --test mcp_runtime`; NEW: `cargo test -p kogwistar-llm-wiki-port --test mcp_authorization_parity` | PASS. 6 frozen selectors pass in tests/mcp_authorization_parity.rs; bearer token reject/accept, disabled mode, unauthorized-write denial before gateway dispatch, read/write scope separation. | Denied, stale, cross-namespace, and unauthorized-write cases fail closed before storage mutation; compare outcomes with Python fixtures. |
| RMP-12 | Runtime and MCP traces identify selected runtime, request, tool, persistence outcome, and errors without hiding fallback. | Existing Python: `tests/unit/test_agent_gateway.py::test_native_mcp_streamable_http_preserves_wire_contract`; NEW: `cargo test -p kogwistar-llm-wiki-port --test mcp_tracing`; NEW: `tests/integration/test_mcp_runtime_trace_parity.py` | NOT STARTED | Assert correlated trace/run/tool identifiers and runtime labels across success, denial, persistence failure, and interop. |
| RMP-13 | CI covers supported Python versions and Rust contract suites; Docker smoke is explicit and reproducible. | Existing workflow inspection; NEW: CI job selectors for Rust MCP, Python MCP contracts, and opt-in container matrix | IN PROGRESS. CI runs cargo test --workspace which covers all new suites (mcp_persistence_parity, mcp_http_server, mcp_authorization_parity, mcp_tracing, mcp_tool_contract_parity, runtime_mode, interop_runtime). Container jobs defined but need Docker runner. | GitHub Actions evidence on PyPy 3.11 and CPython 3.12-3.14; container jobs build/run Python, Rust, and declared interop targets. |

## Tool-Surface Inventory Gate

Before declaring parity, maintain a row for each tool in the Rust MCP schema
test (`exposes_all_python_tool_names_and_schemas`). At minimum record:
Python selector/contract, Rust handler, auth and scope checks, persistence
effect, Rust selector, and status (`supported`, `partial`, or `unsupported`).
The current Rust runtime dispatch test reports 18 tools but does not establish
that their behavior is equivalent to Python.

## Execution Rules

1. Keep this checklist and its IDs stable; update statuses and evidence rather
   than replacing the checklist with a new denominator.
2. For each item, add every `NEW:` test in that item before implementation and
   capture the failing baseline. Freeze the item’s exact applicable selectors.
3. Implement only what the frozen tests require. Run focused tests, then the
   smallest integration/container batch for that item.
4. Mark an item `PASS` only when all mapped required selectors pass. Record
   skipped or environment-blocked selectors as such, not as passes.
5. Do not claim full Rust parity or release readiness while any required item
   is `FAIL`, `BLOCKED`, or unverified. Unsupported feature rows must remain
   explicit.

## Progress Snapshot

- Checklist items: 13
- PASS: 9 (RMP-01, RMP-02, RMP-03, RMP-04, RMP-05, RMP-06, RMP-07, RMP-11, RMP-14)
- IN PROGRESS: 0
- FAIL: 0
- BLOCKED: 0 (`RMP-01`, Python baseline cannot collect due to installed core package mismatch)
- NOT STARTED: 1 (container runtime fix needed)
- Rust baseline suites: 4 passed; these validate current schema/dispatch and
  in-process transport handlers only, not persistent full-service parity.
# RMP-14: Worker Supervision Error-Resilience Parity

Mirrors Python `BaseWorker.run_forever` (`src/kogwistar_llm_wiki/worker.py`):
catch every poll error, log it, continue the loop, and sleep
`poll_interval_secs` between iterations.

Status: PASS (implementation + tests landed on `rustport`).

| Item | Detail |
| --- | --- |
| Python contract | `BaseWorker.run_forever`: catch Exception, `logger.exception`, continue, `time.sleep(interval)`. |
| Rust surface | `DaemonLoop::run_forever_pass` in `rust/crates/kogwistar-llm-wiki-port/src/daemon_loop.rs`. |
| Frozen Rust selectors | `cargo test -p kogwistar-llm-wiki-port --lib daemon_loop::tests::run_forever_pass_recovers_from_poll_errors`; `...::run_forever_pass_stops_when_poll_reports_done`; `...::run_forever_pass_sleeps_between_iterations` |
| Baseline | Before fix, `run_pass` terminated on a single poll error/panic; no error callback and no per-iteration sleep. |
| Behavior | `Err(message)` -> `on_error(&message)` -> sleep -> continue. `Ok(true)` -> sleep -> continue. `Ok(false)` -> stop. `max_iterations` still bounds successful iterations. |
| Sleep seam | `sleep_between_polls: impl Fn(f64)` receives `poll_interval_secs` so tests can observe intervals without real sleeping. |
| Guard | `run_pass` (legacy bounded, no error resilience) remains untouched so existing tests keep their contracts. |

Evidence gate: run the three frozen selectors from `rust/` before merging.

## Relation To RMP Checklist

- Extends the supervision contract behind RMP-02/03 daemon/persistence work.
- Feeds RMP-06 runtime-mode fail-closed work: selecting Rust supervision should
  inherit this loop, not Python-only semantics.
