# Rust Port Tracklist — kogwistar-llm-wiki

Root repo: C:\Users\chanh\Documents\kogwistar-llm-wiki (branch fix/update-parser-sink-pins)
Rust workspace: rust/
Scope: root repo rust port only. Do NOT touch vendored kogwistar/, kg-doc-parser/, obsidian source/sink, or source-specific plugins.

CI baseline (from rust/): `cargo fmt --all -- --check`, Rust 1.91.1 `cargo clippy --workspace --all-targets --locked -- -D warnings`, and `cargo test --workspace --all-targets --locked` all pass. GitHub Actions CI run `46396575721` also passes the Python/Rust/interop Docker matrix.

Python fallback contracts live in src/kogwistar_llm_wiki/. Each Rust slice mirrors a Python contract and adds a Rust test before expanding the next module.

## Coarse worklist

| Milestone | Scope | Status |
|-----------|-------|--------|
| M1 | Commit existing PyO3 seam + maintenance_patch_validation (graph_space_match, patch validation, port lib.rs/README wiring) | done |
| M2 | Maintenance worker graph-patch strategy inputs & accepted-candidate replacement contracts (Rust + tests mirroring Python) | done |
| M3 | Recovery isolation: checkpoint fallback, service-health repair actions, workspace-filtered run-history contracts | done |
| M4 | Workbench: bounded lens projections, semantic-lens snapshots, cockpit action/patch proposal validation, review artifacts | done |
| M5 | Larger parity slices: embedding adapters, runtime contracts, multimodal projections, grounding, source-unit handling, archive restore/event-chain, disambiguation, service ops, reconciliation, patch policy, codex bridge, structured runner, compose TUI, project-memory APIs, daemon/projection/maintenance lifecycle loops | done |
| M6 | Full rust parity audit + CI gates (fmt/clippy/test green) | done | RMP-04/08/09/10/12/13 closed with live TCP, official MCP 2.x, Python/Rust containers, compose interop, trace parity, and successful GitHub Actions run `46396575721`. |
| M7 | Version bump + publish new package to PyPI so downstream can pip install | done |
| M9 | End-to-end Rust CLI + MCP server pathway: command parser, dispatch contracts, MCP tool registry/auth/transport, daemon/longrun/otel support | done |
| M11 | Remaining Python-only contracts: parsing durable I/O, maintenance migration, daemons supervision, workbench HTTP/API/background, embeddings remote I/O, configuration bearer/JWT, cli runtime, agent host + MCP server, container entrypoint, otel, projections worker_impl | done |
| M13 | Rust workbench HTTP route parity: durable interaction queue and proposal write path | done | T13.1-T13.7 done; CI run `49044284869` passes all management, MCP, Python, Rust, and interop gates. |

## Fine working tracklist

Each tasklet: ID | description | Rust file(s) | test gate | status

### M11 — remaining Python-only contracts (done)

- T11.1 | auth module: bearer/JWT | mcp_auth.rs | tests/mcp_auth.rs | done
- T11.2 | daemons process supervision: maintenance_daemon, projection_daemon, runtime_support | daemons/*.rs | Rust test: daemon start/stop/bounded pass | done
- T11.3 | daemon_loop procedural supervision loop boundaries | daemon_loop.rs | Rust test: loop start/stop/max-iterations | done
- T11.4 | workbench HTTP API surface | workbench/workbench_http.rs | Rust test: health/readiness/capabilities/auth | done
- T11.5 | workbench background worker | workbench/workbench_background.rs | Rust test: in-memory store + enqueue | done
- T11.6 | embeddings multimodal remote I/O | embeddings/, multimodal_projection.rs | tests/embeddings_remote.rs | done
- T11.7 | embeddings vLLM remote I/O | embeddings/vllm_remote.rs | tests/embeddings_remote.rs | done
- T11.8 | parsing durable-store I/O (generation + session store) | parsing.rs, runtime_store.rs | tests/parse_generation_store.rs, tests/session_store.rs | done
- T11.9 | parsing parse_views layer | parsing.rs | tests/parsing.rs | done
- T11.10 | maintenance migration | maintenance/ | tests/maintenance_*.rs | done
- T11.11 | cli argument parser + subcommands + runtime | cli.rs, cli_runtime.rs | tests/cli.rs, tests/cli_runtime.rs | done
- T11.12 | agent host protocol (SourceDocumentRecord + AgentGatewayHost trait) | host.rs | unit tests in host.rs | done
- T11.13 | container entrypoint | container_entrypoint.rs | tests in container_entrypoint.rs | done
- T11.14 | otel expansion | otel.rs | tests/otel.rs | done
- T11.15 | projections worker_impl (manifest/status/claim contracts) | worker_impl.rs | unit tests in worker_impl.rs | done
- T11.16 | commit M11 mini-milestones; fmt/clippy/test green | git | cargo fmt + clippy + test all pass | done
- T11.17 | agent MCP server (SDK adapter transport dispatch) | mcp_server.rs, mcp_runtime.rs | tests/mcp_*.rs | done


### M12 — container + tracing + CI closure (done)

- T12.1 | container entrypoint serves MCP HTTP server on port 8780 | container_entrypoint.rs, mcp_http_server.rs | scripts/smoke_rust_mcp_container.ps1, tests/integration/test_rust_mcp_container.py | done — 5/5 Rust-container selectors pass; official MCP 2.x lifecycle and legacy/current handshakes pass
- T12.2 | MCP tracing parity: correlated trace/run/tool IDs across success/denial/failure/interop | mcp_server.rs, mcp_tracing.rs | tests/mcp_tracing.rs, tests/integration/test_mcp_runtime_trace_parity.py | done — 5/5 Rust, 2/2 Python SDK, and 5/5 container trace selectors pass
- T12.3 | CI Docker matrix: Python/Rust/interop container build+smoke | .github/workflows/ci.yml | tests/integration/test_rmp_ci_contract.py, GitHub Actions run `46396575721` | done — local contract 3/3; all Python, Rust, and interop runner lanes pass

## Coarse worklist (addition)

| M12 | Container MCP server, tracing parity, CI Docker matrix | done |

### M13 — Rust workbench HTTP route parity (done)

- T13.1 | durable interaction queue: `POST /api/interactions` (202) and `GET /api/interactions` (200/404/400) | workbench/write_path.rs, workbench/workbench_http.rs | Rust test: `workbench::write_path::tests::http_interaction_routes_round_trip`, `::http_interaction_route_requires_query_parameters`, `::http_interaction_route_reports_not_found` | done
- T13.2 | proposal write path: `POST /api/proposal/validate` and `POST /api/proposal/confirm` with Python-shaped accepted/requires_confirmation/reason/lens_id bodies | workbench/write_path.rs | Rust test: `::validate_proposal_rejects_invalid_request`, `::validate_proposal_rejects_stale_lens_id`, `::validate_proposal_accepts_no_change_for_the_current_lens`, `::confirm_proposal_requires_an_interaction_id`, `::confirm_proposal_rejects_an_unknown_interaction`, `::confirm_proposal_marks_the_interaction_confirmed` | done
- T13.3 | fail-closed defaults so a Rust runtime without a write path never mutates or silently falls back | workbench/workbench_http.rs | Rust test: `::http_write_path_routes_fail_closed_without_a_write_path` | done
- T13.4 | write-path capability reporting so clients can distinguish "out of scope" from "this runtime cannot represent that evidence" | workbench/workbench_http.rs, workbench/write_path.rs | Rust test: `::write_path_capabilities_report_node_only_grounding`; `/api/capabilities` carries `write_path` on both Python and Rust | done
- T13.5 | edge/hyperedge lens producer so a grounded Rust proposal can cite edge evidence | lens_projection.rs, cli_runtime.rs, workbench/write_path.rs | `::validate_proposal_accepts_edge_evidence_for_an_ingested_edge`, `::validate_proposal_accepts_hyperedge_evidence_for_an_ingested_hyperedge`, `::write_path_capabilities_report_edge_grounding`, and `--test cli_runtime lens_edges_survive_the_runtime_snapshot_round_trip` | done — edges use the Python 80/12 edge/hyperedge budgets and survive snapshot reopen |
- T13.6 | remaining management routes: staged/redacted settings and health, model discovery, Compose preview/check, address book and contact decisions, crosslink review, and multimodal capture/index/status/search | workbench/management.rs, workbench/workbench_http.rs, binary.rs | `--test workbench_management` 6/6 including fail-closed defaults, cursor/version checks, `management_decisions_survive_a_reload`, authorized multimodal lifecycle, and `multimodal_capture_fails_closed_without_an_authoritative_source_map`; Docker `::test_management_routes_are_live` | done — durable decisions, effective provider settings, full Compose structure, source-map ACL/provenance, and fail-closed unconfigured capture are wired through CLI/container |
- T13.7 | wire the Rust workbench HTTP listener into the Rust CLI and container entrypoint | binary.rs, Dockerfile.rust | `binary::tests::workbench_binary_serves_the_real_write_path`, `::workbench_api_shares_the_mcp_graph_runtime`, and `::settings_snapshot_uses_the_injected_provider_environment`; Docker `tests/integration/test_rust_mcp_container.py` including `::test_workbench_write_path_routes_are_live` | done — MCP and workbench share one graph runtime; `workbench`/`serve` use the real write path and the Rust container exposes 8765 alongside MCP 8780 |

### M14 — Maintenance control channel + call pacing parity (done)

- T14.1 | Rust parity for the maintenance daemon control state: `maintenance_call_interval_ms`, `maintenance_job_cooldown_ms`, `poll_interval_seconds`, `background_interval_seconds` with env keys `LLM_WIKI_MAINTENANCE_CALL_INTERVAL_MS`/`LLM_WIKI_MAINTENANCE_JOB_COOLDOWN_MS`, ms values clamped to >= 0, interval-seconds fail closed on <= 0 | maintenance_control.rs | tests/maintenance_control.rs (4 new + 4 existing) | done — 8/8 pass
- T14.2 | `IntervalGate` pacing core (debt-carrying, injected clock via `enforce_at(now_ms)`) mirroring Python `IntervalProviderCallPacer` | call_pacing.rs | 8 unit tests in call_pacing.rs | done
- T14.3 | job cooldown gate mirroring the worker claim-batch cooldown (`new_job_cooldown`, re-baselines at check time) | call_pacing.rs | same frozen unit batch | done
- T14.4 | native blocking `enforce()` wrappers gated `#[cfg(not(target_arch = "wasm32"))]`; browser hosts inject their own timer through `enforce_at`, so pacing semantics are shared, not duplicated | call_pacing.rs | unit batch + `cargo clippy --all-targets -D warnings` compile gate | done
- T14.5 | workspace green after M14: focused batch 8/8, lib 259/259, `cargo test --workspace` all suites ok, fmt + clippy clean | cargo | `cargo test --workspace` | done
