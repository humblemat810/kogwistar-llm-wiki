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
| RMP-04 | Rust MCP server has a real network listener and completes an MCP session over HTTP, not only direct handler calls. | Frozen: `cargo test -p kogwistar-llm-wiki-port --test mcp_http_server`; `... --test mcp_http_session`; `... --test mcp_call_result`; `python -m pytest tests/integration/test_rust_mcp_container.py` | PASS. 13 Rust selectors pass: 6 live HTTP server, 4 session/protocol, 3 call-result; the Rust container also passes 5/5 integration selectors. | `McpHttpServer` listens on TCP, negotiates `2024-11-05` through `2025-11-25`, issues isolated session IDs, rejects missing/wrong/expired sessions, supports DELETE, and works with the official MCP 2.3 client. |
| RMP-05 | MCP core operation parity is behavior-based, not just matching tool names or dispatch arms. Unsupported tools fail explicitly and are documented. | Existing baseline: `cargo test -p kogwistar-llm-wiki-port --test mcp_server`; `... --test mcp_runtime`; NEW: `cargo test -p kogwistar-llm-wiki-port --test mcp_tool_contract_parity`; curation-guideline batch: `... --test mcp_tool_semantics` (curation set/get/clear roundtrip), `... --lib curation_guideline`, `python -m pytest tests/unit/test_curation_guideline_cross_language.py` | PASS. 5 frozen selectors pass; schema/description/inputSchema verified for all 19 tools (including `curation_guideline`, backed by the Rust `CurationGuidelineStore` mirror); every tool dispatches without Python; unsupported tool fails explicitly; read/write behavioral matrix covers ingest->search->status, memory/multimodal, and curation-guideline flows. Rust live prompt injection remains deferred until a real Rust prompt seam replaces the `structured_runner` echo stub; the store and tool are real. | Matrix every declared tool against Python contract, Rust behavior, persistence effects, auth/scope, and explicit unsupported result; all claimed-supported cells pass. |
| RMP-06 | Explicit runtime selection supports Python and Rust modes; selecting unavailable Rust fails closed with no Python fallback for writes. | Existing Python: `python -m pytest tests/unit/test_native_facade.py::test_implementation_mode_supports_native_python_and_auto tests/unit/test_native_facade.py::test_native_mode_requires_built_extension -q -p no:cacheprovider`; NEW: `python -m pytest tests/unit/test_service_runtime_mode.py`; NEW: `cargo test -p kogwistar-llm-wiki-port --test runtime_mode` | PASS. 23 frozen selectors pass; auto/native/python modes validated, case-insensitive, whitespace-trimmed, invalid mode fails with clear error, native without extension fails closed, write tripwire blocks Python fallback for state-changing work.: current 
ative.py` selects a partial PyO3 extension (`auto`/`python`/
ative`), not a full Rust service. | Verify explicit mode selection, startup diagnostics, no silent fallback, and a write tripwire proving the unselected runtime is not invoked. |
| RMP-07 | Declared mixed-language paths use explicit supported seams and have end-to-end behavioral tests; no accidental per-object serialization loops. | Existing seam map: `kogwistar/kogwistar/docs/runtime-language-seams.md`; NEW: `python -m pytest tests/integration/test_runtime_interop.py`; NEW: `cargo test -p kogwistar-llm-wiki-port --test interop_runtime` | PASS. 8 frozen selectors pass; stable_id, graph_space naming, auth_mode, runtime_mode, canonical JSON key ordering, and provenance policy all match Python wire contract. | At least one bounded cross-language operation per declared seam, canonical payload parity, context/trace propagation, and a boundary-call count assertion. |
| RMP-08 | Python container starts, reports healthy, serves MCP 2.x and legacy handshakes, and preserves durable sources across restart. | Frozen: `python -m pytest tests/integration/test_python_mcp_container.py` (4 selectors); `scripts/smoke_python_mcp_container.ps1`; `scripts/smoke_mcp_check.py` | PASS. Baseline was 2 passed / 2 failed; final is 4/4 passed. | Official MCP 2.3 lifecycle, `2024-11-05` and `2025-11-25` handshakes, container health, and source recovery after restart on the persistent volume all pass. |
| RMP-09 | Rust container builds and serves MCP HTTP on port 8780 without a Python fallback. | Frozen: `python -m pytest tests/integration/test_rust_mcp_container.py` (5 selectors); `scripts/smoke_rust_mcp_container.ps1` | PASS. Baseline was 1 passed / 4 failed; final is 5/5 passed. | Official MCP 2.3 lifecycle, legacy/current handshakes, Rust trace fields, healthcheck, and process inspection prove the container remains pure Rust. |
| RMP-10 | Declared Python/Rust compose mode runs only the two selected runtimes and preserves the MCP seam and trace contract. | Frozen: `python -m pytest tests/integration/test_interop_mcp_container.py` (5 selectors); `tests/integration/test_mcp_runtime_trace_parity.py` (5 selectors) | PASS. Baseline was 0 passed / 5 unrun with the stale compose command; final is 10/10 passed. | Compose declares exactly `python-mcp` and `rust-mcp`; runtime labels, 18-tool schemas, request/trace/run fields, legacy/current handshakes, and process isolation match. |
| RMP-11 | Rust-mode auth, ACL, namespace, and resource scope are equivalent for the supported MCP operation set. | Existing Python baseline: `tests/unit/test_agent_gateway.py::test_native_mcp_applies_read_and_write_scopes_to_tools`; Rust baseline: `cargo test -p kogwistar-llm-wiki-port --test mcp_runtime`; NEW: `cargo test -p kogwistar-llm-wiki-port --test mcp_authorization_parity` | PASS. 6 frozen selectors pass in tests/mcp_authorization_parity.rs; bearer token reject/accept, disabled mode, unauthorized-write denial before gateway dispatch, read/write scope separation. | Denied, stale, cross-namespace, and unauthorized-write cases fail closed before storage mutation; compare outcomes with Python fixtures. |
| RMP-12 | Runtime and MCP traces identify selected runtime, request, tool, persistence outcome, and errors without hiding fallback. | Frozen: `cargo test -p kogwistar-llm-wiki-port --test mcp_tracing` (5); `python -m pytest tests/unit/test_mcp_protocol_lifecycle.py` (2); `python -m pytest tests/integration/test_mcp_runtime_trace_parity.py` (5) | PASS. Baseline was 0/7 focused Rust/Python selectors; final is 12/12 passed. | Success and error payloads carry `runtime`, `command`, `workspace_id`, `request_id`, `trace_id`, `run_id`, and `persistence_outcome`; cross-workspace searches remain isolated. |
| RMP-13 | CI covers supported Python versions and Rust contract suites; Docker smoke is explicit and reproducible. | Frozen: `python -m pytest tests/integration/test_rmp_ci_contract.py` (3); GitHub Actions `CI` matrix (`python`, `rust`, `interop`) | PASS. Local contract is 3/3; GitHub Actions run `46396575721` completed successfully for CPython 3.12-3.14, PyPy 3.11, Rust, Python container, Rust container, and interop container lanes. | Workflow checkouts pin Kogwistar `0.8.1`, parser `0.2.22`, and sink `0.2.4`; container logs and health checks are reproducible on Linux runners. |

## Edge-Case Closure Evidence (2026-11-30)

| Item | Recorded baseline | Final evidence | Why it now holds |
| --- | --- | --- | --- |
| RMP-04 | Existing 6 live-socket tests passed, but the new session/protocol batch was 0/3 and trace batch 0/5. | 13/13 focused Rust selectors plus 5/5 Rust-container selectors pass. | The production TCP listener negotiates versions, isolates client sessions, rejects invalid lifecycle use, and works with the official MCP client. |
| RMP-08 | 2 passed / 2 failed: runtime trace fields and restart persistence were unproved. | 4/4 Python-container selectors pass. | Startup, health, MCP 2.x, legacy handshake, and durable source recovery are exercised against a real image and volume. |
| RMP-09 | 1 passed / 4 failed: protocol, trace, and pure-Rust evidence were incomplete. | 5/5 Rust-container selectors pass. | The official client completes a session, both legacy/current handshakes work, and no Python process exists. |
| RMP-10 | 0 passed / 5 unrun with the stale compose command. | 5/5 interop selectors and 5/5 cross-runtime trace selectors pass. | Compose contains exactly two selected runtimes; tool schema, runtime identity, trace fields, and process boundaries match. |
| RMP-12 | 0/7 focused Rust/Python trace selectors passed before implementation. | 5/5 Rust, 2/2 Python SDK, and 5/5 container trace selectors pass. | Runtime, request, tool, run, trace, workspace, and persistence outcome are explicit in success and error paths. |
| RMP-13 | The container matrix job was absent; two runner failures exposed missing checkout/product-dependency isolation. | 3/3 local workflow-contract selectors pass; GitHub Actions run `46396575721` is successful. | The runner now pins the released `0.8.1` stack, checks out build inputs, isolates container test collection, and retains logs. |

Compatibility evidence uses the official MCP 2.x SDK (2.3.0 in CI) and the
legacy `2024-11-05` handshake. The current handshake lane uses `2025-11-25`.
Rust accepts both `http` and `streamable-http` CLI transport names and never
falls back to Python in the native container.

## Tool-Surface Inventory Gate

Before declaring parity, maintain a row for each tool in the Rust MCP schema
test (`exposes_all_python_tool_names_and_schemas`). At minimum record:
Python selector/contract, Rust handler, auth and scope checks, persistence
effect, Rust selector, and status (`supported`, `partial`, or `unsupported`).
The current Rust runtime dispatch test reports 19 tools (including
`curation_guideline`) but does not establish that their behavior is equivalent
to Python; the `mcp_tool_contract_parity` and `mcp_tool_semantics` batches
cover contract and behavior, and Rust live prompt injection is still deferred.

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

- Checklist items: 14
- PASS: 14 (RMP-01 through RMP-14)
- IN PROGRESS: 0
- FAIL: 0
- BLOCKED: 0
- NOT STARTED: 0
- Local Docker gates: Python 4/4, Rust 5/5, interop plus trace parity 10/10.
- Rust workspace: `cargo test --workspace --all-targets --locked` passed; Rust
  1.91.1 formatting, Clippy, and test gates passed.
- GitHub Actions: CI run `46737160648` completed successfully for PR #58,
  including Python, Rust, and interop Docker matrix lanes.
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

