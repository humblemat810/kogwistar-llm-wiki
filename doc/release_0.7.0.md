# LLM-Wiki 0.7.0

## Release Status

- Version: `0.7.0`
- Release type: minor
- Python package: `kogwistar-llm-wiki`
- Python support: CPython 3.12-3.14; PyPy 3.11 remains a supported CI profile
- Runtime floor: `kogwistar>=0.8.4`
- Parser range: `graph-knowledge-doc-parser>=0.2.22,<0.3`
- Obsidian sink range: `kogwistar-obsidian-sink>=0.2.4,<0.3`
- Browser workbench owner: sibling repository `kogwistar-wasm-workbench`

The Rust crates remain internal implementation crates and are not published as
separate PyPI distributions. The user-facing release version is the Python
package version in `pyproject.toml`.

Dependency metadata follow-up: version 0.7.1 raises the parser and sink lower
bounds after their matching Kogwistar 0.8.4 releases were published. The 0.7.0
runtime behavior is unchanged.

## Highlights

### Rust Workbench parity

- Closes M13 at 7/7 with the durable interaction queue, proposal validation and
  confirmation, edge/hyperedge lens grounding, management routes, provider
  settings, Compose projection, source-map-aware multimodal capture, and live
  CLI/container HTTP wiring.
- Keeps the Python authority path supported while reusing the same graph,
  identity, ACL, provenance, lifecycle, event, and transaction semantics.
- Keeps unconfigured write and management adapters fail-closed; no silent
  Python fallback or stub success is introduced.

### Trace and provenance

- Carries W3C `traceparent` and `tracestate` across the browser/Python API/Rust
  Core boundary while retaining the existing `X-Trace-Id` compatibility path.
- Adds shared Rust tracing and OTLP/HTTP instrumentation for native and
  browser-compatible execution paths.
- Adds safe provenance projection views. Public derived-artifact visibility is
  separate from source disclosure, and projection does not fetch remote data.

### Portable Rust boundaries

- Extracts the memory service into `kogwistar-llm-wiki-memory` and telemetry
  into `kogwistar-llm-wiki-observability` without duplicating graph semantics.
- Records the native/WASM dependency audit in
  `doc/wasm_runtime_compatibility_audit.md` and the frozen memory acceptance
  set in `doc/wasm_memory_crate_checklist.md`.
- Keeps the browser workbench application and its CI in
  `kogwistar-wasm-workbench`; browser execution and WASI compilation are
  reported separately.

### CI and packaging

- Aligns all workflows with the published Kogwistar 0.8.4 release and the
  parser revision matching the 0.8.4 contract stack.
- Keeps the interop MCP/trace gate independent of Docker Compose service
  output order while retaining the exact two-service contract.
- Preserves CPython 3.12-3.14 and PyPy 3.11 CI profiles and the trusted PyPI
  publication workflow.

## Verification

The frozen release batch is:

```text
python scripts/verify_release_version.py --tag v0.7.0
python -m pytest tests/unit/test_pypi_release.py tests/unit/test_packaging_dependencies.py -q -p no:cacheprovider --tb=short
python -m build --sdist --wheel
python -m twine check dist/*
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --all-targets --locked
```

Baseline evidence before the version edit:

- Version gate failed as expected because `pyproject.toml` still reported
  `0.6.0`.
- Release metadata tests passed 7/7.
- Pre-release baseline PR #68 CI run `49092789567` passed all 12 jobs,
  including the 10-test interop MCP/trace container gate and the Rust format,
  Clippy, and test job.
- Release PR #69 CI run `49100170731` passed all 12 jobs, including the
  PGlite browser proof and every Python, Rust, MCP container, interop, lint,
  and resource-report gate.

Post-change local evidence:

- `verify_release_version.py --tag v0.7.0` passed.
- Release metadata tests passed 7/7.
- The `0.7.0` sdist and wheel built successfully and both passed
  `twine check`; wheel metadata reports version `0.7.0` and the expected
  runtime dependency ranges.
- Rust formatting and Clippy passed; the locked Rust workspace test run passed
  759/759 tests.

The build currently emits setuptools deprecation warnings for the legacy
`project.license` table and license classifier. They do not block the 0.7.0
artifacts; migrate to SPDX license metadata in a separately compatible release
change before the upstream 2027 removal deadline.

The release PR must be green before the tag is created. The tag then runs the
PyPI and Docker Hub publication workflows.

## Publication Artifacts

- PyPI source distribution and wheel for `kogwistar-llm-wiki==0.7.0`
- Docker Hub `kogwistar-llm-wiki:v0.7.0`, `v0.7`, and `latest`
- Docker Hub `kogwistar-llm-wiki:all-v0.7.0`, `all-v0.7`, and `all`
- GitHub release `v0.7.0` with this document and the changelog entry

## Known Boundaries

- The browser workbench is a separate application repository. This repository
  provides the reusable Rust crates and the audited application contracts, not
  a second browser graph implementation.
- A committed SQL transaction is not by itself proof of browser-storage
  durability. Browser persistence and abrupt-termination behavior remain
  properties of the owning browser proof.
- PostgreSQL, Chroma, filesystem locks, process supervision, and native
  PyO3 extension loading remain native concerns. Browser adapters do not
  replace those implementations with stubs.
