# LLM-Wiki 0.7.25

## Release Status

- Release tag: `v0.7.25`
- Version: `0.7.25`
- Release type: patch
- Kogwistar floor: `0.8.11`
- KG Doc Parser range: `0.2.31` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Changes since 0.7.24

### Background maintenance candidate scoping (regression fix)

- `_is_background_knowledge_candidate()` now requires
  `metadata.graph_space == "curated_kg"`, so background cycles no longer pick
  up unscoped or operational entities.
- Three pre-existing tests in `tests/unit/test_adaptive_maintenance.py` kept
  `FakeNode` fixtures without that field and therefore filtered every node
  out (`IndexError` / `assert 0 == 1`). The fixtures now carry
  `graph_space="curated_kg"`; the implementation was correct and is unchanged.
- Rust parity for the same predicate lives in
  `rust/crates/kogwistar-llm-wiki-port/src/maintenance_selection.rs`
  (`is_background_knowledge_candidate()`), mirroring the Python function.

### PyPy 3.12 benchmark leg

- `.github/workflows/slots-benchmark.yml` gains a `pypy312` matrix leg next to
  the existing `pypy311` leg, using the same `warmup_count: 1000` JIT warmup.
- `actions/setup-python` publishes no PyPy 3.12 build, so the leg installs the
  pinned, SHA-256-verified official archive (`pypy3.12-v8.0.1-linux64`) — the
  same interpreter and checksum the gated `pypy-312-ci.yml` lane uses.
- The leg installs the bounded profile
  (`requirements/pypy-3.12-beta.txt` plus
  `kogwistar/constraints-pypy-3.12.txt`) instead of the 3.11 experimental
  profile, and stays on `KOGWISTAR_IMPL_MODE=python` so the benchmark measures
  the Python authority rather than building the extension mid-run.
- The `same-host-benchmark` job intentionally stays on PyPy 3.11. Its contract
  is one identical profile installed into every interpreter for direct
  comparison; PyPy 3.12 needs its own pinned profile and constraints file, so
  including it would compare different dependency sets. This is recorded as a
  comment in the workflow.

### PyPy 3.12 native image

- New `Dockerfile.pypy312-native` and
  `.github/workflows/publish-pypy312-native-dockerhub.yml`, mirroring the
  PyPy 3.11 native pair and publishing
  `kogwistar-llm-wiki:pypy3.12-v<version>` (cache scope `pypy312-native`).
- Unlike `Dockerfile.pypy311-native`, which starts `FROM pypy:3.11`, the 3.12
  image installs the interpreter from the pinned checksum-verified archive on
  `ubuntu:24.04`. The repository does not track a floating official PyPy 3.12
  Docker tag, and every other 3.12 lane already uses this archive, so the
  native ABI gate is measured against the same interpreter the gated CI lane
  measures.
- The build strips only `, "abi3-py312"` from the isolated `rust/Cargo.toml`
  copy (a CPython 3.12 ABI target that PyPy cannot use) and builds with
  `PYO3_PYTHON` pointed at the PyPy interpreter, then asserts `_rust` imports
  and reports `CONTRACT_VERSION == "1.0.0"`.

## Verification

- `python scripts/verify_release_version.py --tag v0.7.25` — tag matches the
  `pyproject.toml` version.
- `pytest tests/unit/test_packaging_dependencies.py
  tests/unit/test_pypy_profile.py tests/unit/test_docker_publishing.py
  tests/unit/test_adaptive_maintenance.py -p no:cacheprovider -q` — passes.
- The PyPy 3.12 benchmark leg and the native 3.12 image are only provable in
  CI; neither can be built on a Windows workspace without Docker.

## Known limits

- The native 3.12 publisher is triggered by `workflow_run` on a successful
  `main` CI, so its first run was also the first measurement of that gate.
  That first run passed: `publish-pypy312-native-dockerhub.yml` run
  `52863477051` built the wheel for the PyPy 3.12 ABI, smoke-tested the
  `_rust` import, and pushed `kogwistar-llm-wiki:pypy3.12-v0.7.25`.
- `doc/pypy_3_12_compatibility_matrix.md` now records that build-and-loader
  result. It still records storage and production-image parity as unclaimed;
  a validation image is not a production support declaration.
