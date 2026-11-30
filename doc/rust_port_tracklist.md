# Rust Port Tracklist — kogwistar-llm-wiki

Root repo: C:\Users\chanh\Documents\kogwistar-llm-wiki (branch fix/update-parser-sink-pins)
Rust workspace: rust/
Scope: root repo rust port only. Do NOT touch vendored kogwistar/, kg-doc-parser/, obsidian source/sink, email-plugin.

CI baseline (from rust/): cargo fmt --all -- --check, cargo clippy --workspace --all-targets -- -D warnings, cargo test --workspace all pass.

Python fallback contracts live in src/kogwistar_llm_wiki/. Each Rust slice mirrors a Python contract and adds a Rust test before expanding the next module.

## Coarse worklist

| Milestone | Scope | Status |
|-----------|-------|--------|
| M1 | Commit existing PyO3 seam + maintenance_patch_validation (graph_space_match, patch validation, port lib.rs/README wiring) | done |
| M2 | Maintenance worker graph-patch strategy inputs & accepted-candidate replacement contracts (Rust + tests mirroring Python) | done |
| M3 | Recovery isolation: checkpoint fallback, service-health repair actions, workspace-filtered run-history contracts | done |
| M4 | Workbench: bounded lens projections, semantic-lens snapshots, cockpit action/patch proposal validation, review artifacts | done |
| M5 | Larger parity slices: embedding adapters, runtime contracts, multimodal projections, grounding, source-unit handling, archive restore/event-chain, disambiguation, service ops, reconciliation, patch policy, codex bridge, structured runner, compose TUI, project-memory APIs, daemon/projection/maintenance lifecycle loops | done |
| M6 | Full rust parity audit + CI gates (fmt/clippy/test green) | open | RMP-04 no production Rust HTTP listener; RMP-09 Docker entrypoint runs Postgres not MCP server; RMP-10 not started; RMP-12 PASS; RMP-13 in progress
| M7 | Version bump + publish new package to PyPI so downstream can pip install | done |
| M9 | End-to-end Rust CLI + MCP server pathway: command parser, dispatch contracts, MCP tool registry/auth/transport, daemon/longrun/otel support | done |
| M11 | Remaining Python-only contracts: parsing durable I/O, maintenance migration, daemons supervision, workbench HTTP/API/background, embeddings remote I/O, configuration bearer/JWT, cli runtime, agent host + MCP server, container entrypoint, otel, projections worker_impl | done |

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


### M12 � container + tracing + CI closure (open)

- T12.1 | container entrypoint serves MCP HTTP server on port 8780 | container_entrypoint.rs, mcp_http_server.rs | scripts/smoke_rust_mcp_container.ps1, tests/integration/test_rust_mcp_container.py | open
- T12.2 | MCP tracing parity: correlated trace/run/tool IDs across success/denial/failure/interop | mcp_tracing.rs | tests/mcp_tracing.rs, tests/integration/test_mcp_runtime_trace_parity.py | Rust PASS (mcp_tracing); Python parity test added
- T12.3 | CI Docker matrix: Python/Rust/interop container build+smoke | .github/workflows/ | Docker runner jobs | in progress

## Coarse worklist (addition)

| M12 | Container MCP server, tracing parity, CI Docker matrix | open |
