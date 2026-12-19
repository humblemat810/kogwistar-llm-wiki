# Changelog

## [0.7.3] - 2026-12-20

### Changed
- Bumped version from 0.7.2 to 0.7.3 (patch: downstream dependency alignment and maintenance ACL hardening).
- Updated the Kogwistar floor to `0.8.6`, KG Doc Parser to `0.2.26`, and Obsidian Sink to `0.2.7`.
- Adopted the Kogwistar 0.8.6 ACL scope-matching fix for unset and exact workspace and graph-space values.
- Enforced workspace ACL for direct agent maintenance calls and the Rust MCP maintenance queue, including cross-workspace source-document rejection.

### Verification
- Kogwistar 0.8.6, KG Doc Parser 0.2.26, and Obsidian Sink 0.2.7 have been published.
- Focused ACL verification passed: 23 Python capability tests and 17 Rust maintenance/durable-store tests.
- Packaging dependency, release metadata, and PyPy profile tests were updated for the aligned dependency chain.

[0.7.3]: https://github.com/humblemat810/kogwistar-llm-wiki/releases/tag/v0.7.3

## [0.7.2] - 2026-12-14

### Changed
- Bumped version from 0.7.1 to 0.7.2 (patch: container-backed CI and dependency-floor correction; runtime behavior is otherwise unchanged).
- Updated the Kogwistar floor to `0.8.5` and every CI/container checkout pin to the published Core 0.8.5 merge commit.
- Made the daily full suite provision a real PostgreSQL/pgvector service, run the Docker-backed and live-vector gates explicitly, and keep each selected test in exactly one gate.

### Fixed
- Marked the long-run workflow module with `longrun` so opt-in probes no longer leak into the daily deterministic full suite.
- Corrected daemon and lane-message tests to use the durable `ws:<workspace>:conv:bg` namespace instead of the legacy `"conversation"` namespace.
- Corrected the knowledge-derivation regression to claim maintenance jobs through the production `jobs.claim` API so the worker receives the real queued payload.
- Isolated PostgreSQL lane-message tests with a unique schema per test to prevent completed rows from contaminating later runs.
- Required Core 0.8.5, which restores the Python SQLite/PostgreSQL lane-message projection primitives used by idempotent sends.

### CI / Verification
- The Docker-backed integration gate passed 24/24.
- The live PostgreSQL/pgvector gate passed 3/3 after enabling the `vector` extension and probing a real vector distance.
- The previously failing daemon, knowledge-derivation, and lane-message regression set passed 11/11.
- Real-provider tests remain excluded by `llm_real`; fake-provider and attached fake-payload tests remain included in the daily full suite.

[0.7.2]: https://github.com/humblemat810/kogwistar-llm-wiki/releases/tag/v0.7.2

## [0.7.1] - 2026-12-13

### Changed
- Bumped version from 0.7.0 to 0.7.1 (patch: dependency metadata correction; runtime behavior is unchanged).
- Raised the published dependency floors to `graph-knowledge-doc-parser>=0.2.25,<0.3` and `kogwistar-obsidian-sink>=0.2.6,<0.3`.
- Published the matching sibling releases: KG Doc Parser 0.2.25 and Kogwistar Obsidian Sink 0.2.6, both aligned with Kogwistar 0.8.5.

### Fixed
- Prevented dependency resolvers from selecting older parser or sink releases that pin Kogwistar 0.8.1/0.8.2/0.8.4 while LLM-Wiki requires Kogwistar 0.8.5.
- Made fresh-index installation deterministic across the Core, parser, sink, and LLM-Wiki package set.

### Verification
- Release metadata tests passed 15/15, the 0.7.2 sdist and wheel passed `twine check`, and a fresh-index resolver selected Kogwistar 0.8.5, KG Doc Parser 0.2.25, and Obsidian Sink 0.2.6.

[0.7.1]: https://github.com/humblemat810/kogwistar-llm-wiki/releases/tag/v0.7.1

## [0.7.0] - 2026-12-13

### Added
- Complete the Rust Workbench HTTP parity milestone (M13, 7/7): durable interaction queue, proposal validation/confirmation, edge and hyperedge lens grounding, durable management decisions, provider settings, Compose projection, source-map-aware multimodal capture, and live CLI/container HTTP wiring.
- Propagate W3C trace context across the Python API, MCP boundary, and Rust runtime while retaining the existing `X-Trace-Id` compatibility path.
- Add shared Rust observability and portable memory crates, including an OTLP/HTTP exporter usable from native and browser-compatible runtimes.
- Add safe provenance projection views that separate visible derived-artifact metadata from source disclosure and relationship properties.
- Restore the Workbench ADR pack with diagrams and UI references, and record the native/WASM runtime compatibility audit in `doc/wasm_runtime_compatibility_audit.md`.

### Changed
- Bumped version from 0.6.0 to 0.7.0 (minor: additive runtime and workbench capabilities; the Python authority path remains supported).
- Moved the browser workbench application layer to the sibling `kogwistar-wasm-workbench` repository while retaining the reusable Rust memory and observability crates in this repository.
- Aligned CI with the published Kogwistar 0.8.4 release and the parser revision that matches the 0.8.4 contract stack.
- Made the interop Compose service assertion independent of Docker Compose output ordering without weakening the exact service-set contract.

### Compatibility
- Python remains the default authority path; Rust MCP and Workbench paths reuse the same graph, ACL, provenance, lifecycle, event, and transaction semantics.
- Rust Workbench now exposes live management and write routes, including edge/hyperedge-grounded proposals; unconfigured adapters still fail closed.
- Browser execution is owned by `kogwistar-wasm-workbench`. WASI compilation and browser execution remain separate claims, and no duplicate browser graph implementation is shipped here.

### CI / Verification
- Pre-release baseline CI run `49092789567` passed all 12 jobs, including Rust format/clippy/tests, CPython 3.12-3.14, PyPy 3.11, Python lint, MCP Python/Rust containers, and the 10-test interop MCP/trace gate.
- Release PR #69 CI run `49100170731` passed all 12 jobs with the same Rust, Python, PyPy, lint, MCP container, interop, and PGlite browser-proof gates.
- Rust Workbench M13 is closed at 7/7 with the Rust, Python, container, management, and interop gates green.
- Release metadata unit baseline: `tests/unit/test_pypi_release.py` and `tests/unit/test_packaging_dependencies.py` passed 7/7 before the version edit.
- Post-change local release gate: version verification passed, release metadata tests passed 7/7, the sdist and wheel passed `twine check`, and Rust fmt/Clippy plus 759/759 workspace tests passed.

[0.7.0]: https://github.com/humblemat810/kogwistar-llm-wiki/releases/tag/v0.7.0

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
