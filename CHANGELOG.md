# Changelog

## [0.6.0] - 2026-12-03

### Added
- Full Rust port of kogwistar-llm-wiki (milestones M1-M12): CLI, MCP server, container entrypoint, daemon loops, workbench HTTP API, embeddings remote I/O, parsing durable I/O, maintenance migration, agent host, OpenTelemetry, projections worker_impl
- Rust end-to-end container pathway: container entrypoint serves MCP HTTP server on port 8780, fail-closed when Rust implementation unavailable
- kogwistar>=0.8.2 runtime dependency (published wheel with IncrementalJsonObjectParser and corrected bridge_messages multimodal content-part preservation)
- _kogwistar_llm_wiki_rust.pyd package data for Rust/Python interop

### Changed
- Bumped version from 0.5.18 to 0.6.0 (minor: new feature surface, Python path preserved, no breaking changes)
- Dependency pins aligned with published sibling packages: kogwistar 0.8.2, graph-knowledge-doc-parser 0.2.23, kogwistar-obsidian-sink 0.2.4

### CI / Verification
- Rust workspace: cargo test --workspace --all-targets --locked passes; fmt/clippy green
- MCP implementation checklist: all 14 items PASS (RMP-01 through RMP-14)
- Docker matrix: Python 4/4, Rust 5/5, interop + trace parity 10/10
- GitHub Actions CI run 46737160648 successful (PR #58)
- Python unit tests: tests/unit/test_codex_bridge_provider.py 11 passed

[0.6.0]: https://github.com/humblemat810/kogwistar-llm-wiki/releases/tag/v0.6.0
