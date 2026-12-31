# PyPy 3.12 Compatibility Matrix

This is the evidence ledger for the NumPy-free, Chroma-free
PyPy 3.12 profile. It is not a production-support declaration. The core job in
`kogwistar/.github/workflows/ci.yml` and the gating application workflow in
`.github/workflows/pypy-312-ci.yml` update the probe result and exact
dependency/interpreter evidence before any row is promoted.

```mermaid
flowchart LR
    CPY[CPython 3.12-3.14] --> REQUIRED[Required application CI]
    P311[PyPy 3.11] --> EXP[Experimental full provider-free CI]
    P312[PyPy 3.12] --> GATED[Gated provider-free CI]
    REQUIRED --> REPORT[Comparable reports]
    EXP --> REPORT
    GATED --> REPORT
```

## Experimental PyPy 3.11

The separate `.github/workflows/pypy-311-experimental.yml` lane uses the
official PyPy 3.11 v7.3.20 release archive and verifies its checksum. It is a
Python-authority, NumPy-free control-plane probe only. It does not establish
native Kogwistar extension compatibility and does not publish a PyPy image.

The provider-free control-plane profile is green on Linux/WSL and in the
PyPy CI container. PyPy 3.11.13 imports the application-owned control-plane
modules with NumPy and Chroma excluded, and the focused parser/core selection
passes. The former FastMCP dependency was removed from the candidate
implementation and the shared MCP adapter now uses the official `mcp` SDK.
The provider-free MCP protocol slice also passed in the current clean Linux
run (`35525513959`); native extension, storage, and production-image support
remain experimental, so no production image is published from this result
alone.

The profile is currently validated on Linux/WSL only. A native Windows PyPy
3.11 venv was provisioned successfully, but the bounded dependency resolver
cannot install `mcp`: its Windows dependency path requires `pywin32`, and no
matching PyPy distribution is available. This is a packaging-platform blocker,
not evidence that native Windows PyPy is equivalent to CPython. Do not loosen
the profile or substitute `pywin32-ctypes` without an MCP compatibility test.
The same native venv does pass the dependency-light profile checker with both
NumPy and Chroma absent, plus the Kogwistar PyPy contract and high-cardinality
slot tests. The application-owned slot benchmark cannot yet run there because
the remaining parser path needs `langchain-core`, whose PyYAML dependency does
not currently build/install reliably on this Windows PyPy environment. These
results are useful interpreter/core evidence only and do not authorize an
application image.

| Boundary | Profile requirement | Current state | Evidence or blocking condition |
| --- | --- | --- | --- |
| PyPy interpreter | Python 3.11 release | Automatic experimental probe | v7.3.20 archive is pinned and checksum-verified. |
| Kogwistar Python authority | Provider-free imports/tests | Probe | Runs with `KOGWISTAR_IMPL_MODE=python`; native extension is a separate gate. |
| NumPy/Chroma boundary | Neither importable | Excluded | Dedicated 3.11 requirement profile omits both and the profile checker rejects either. |
| Official MCP SDK on PyPy 3.11 | MCP serving | Provider-free protocol gate passed; production experimental | The shared adapter imports the official `mcp` package instead of standalone FastMCP. Run `35525513959` passed the provider-free application and MCP selection; native extension and production-image gates remain separate. |
| Native Windows dependency resolution | Full PyPy 3.11 profile | Blocked, Windows-only | `mcp` declares `pywin32` only for `sys_platform == 'win32'`, but pip reports no matching PyPy distribution. This does not affect Linux/WSL dependency resolution or Linux container eligibility. |
| Native Windows dependency-light checks | Interpreter/core evidence | Passed | PyPy 3.11.13 profile checker reports NumPy/Chroma absent; Kogwistar contract and high-cardinality slot tests pass. Application imports and benchmark remain outside this result. |
| Native Windows application benchmark | Slots/runtime comparison | Blocked | The parser import path needs `langchain-core`; its PyYAML build dependency did not complete reliably in this PyPy venv. |
| Linux container image | PyPy 3.11 provider-free smoke | Passed, full runtime not claimed | The pinned `Dockerfile.pypy-ci` image builds, creates an in-container virtual environment, and runs the full provider-free application selection including official-MCP gateway tests. MCP startup is still gated on the native-extension, storage, and container-health gates. |
| Native extension and image | Build, loader, storage parity | Not claimed | Requires a separate passing native ABI and packaging gate before publication. |

| Boundary | Profile requirement | Current state | Evidence or blocking condition |
| --- | --- | --- | --- |
| PyPy interpreter | Python 3.12 release | Gated CI lane | `pypy-312-ci.yml` defaults to the official PyPy v8.0.1 `pypy3.12-v8.0.1-linux64.tar.gz` release and verifies its published SHA-256; manual dispatch can select another versioned archive. No local PyPy 3.12 runtime is installed. |
| Kogwistar base | Import and Rust bridge parity | Resolved in Kogwistar 0.8.10; verified by the gated CI lane | The native `_rust` extension builds against PyPy 3.12 with `pyo3` 0.29.3 and has zero undefined `PyPyExc_*`/`PyPyObject_*` references; it imports in PyPy (41 public names) and `canonical_json` executes at runtime. The deterministic SQLite lease release (Rust store plus the `store_sqlite` bridge) fixed the `KOGWISTAR_SQLITE_DATABASE_ENGINE_CONFLICT` failure caused by PyPy lacking refcount finalization. Frozen five-failure CI batch: 5 passed; the core CI `pypy-beta-best-effort` lane is fully green (run `51390450698`). |
| Pydantic core | Application model validation | Resolved; pinned refresh | `pydantic==2.14.4` / `pydantic-core==2.50.5` and `rpds-py==2026.9.1` are built with the fixed PyO3 (0.30.1 / 0.29.3); the binary audit reports zero unresolvable `PyPyObject_*`/`PyPyExc_*` references (only `PyPyObject_LengthHint`, which PyPy exports). Verified on PyPy 3.12 v8.0.0 linux64: source builds, import probes, and the provider-free CI marker batch (1251 passed). The earlier 10-missing-symbol audit applied to the superseded `pydantic==2.12.5` / `pydantic-core==2.41.5` workaround pins. |
| Kogwistar NumPy boundary | Base import without NumPy | Feature fix validated locally; gated CI lane | The pinned core revision is the `0.8.12` revision plus the cross-namespace endpoint-resolution follow-up (`2ccf48ba`, head of the namespace-scoping fix branch), which carries forward the `v0.8.11` release (`bf1a3ba0`) including the `428e15de42ed0fd4d64e0f4549403493108afc93` revision required by parser `main` and the PyPy 3.12 dependency/lease fixes. It retains the NumPy-free base profile; the PyPy-only constraint pins (`pydantic==2.14.4`, `pydantic-core==2.50.5`, `rpds-py==2026.9.1`) remain isolated to CI, and the CPython-only ABI3 feature remains out of the PyPy 3.12 build. |
| Parser text path | Import and fake-provider tests | Probe | `pikepdf` is excluded on PyPy and loaded lazily; PDF splitting remains capability-gated. |
| Official MCP SDK | MCP contract | Covered by the gated lane | The shared adapter is used for CPython and PyPy; the parent branch must pass the same protocol contract on PyPy before promotion. |
| PostgreSQL driver | Transaction/ACL/provenance parity | Probe | `psycopg` is included without the binary extra; pgvector is intentionally excluded. |
| Python pgvector | NumPy-free vector storage | Blocked | The current pgvector path requires NumPy; no replacement adapter is claimed. |
| Chroma | Optional backend | Excluded | Must not be installed or importable in this profile. |
| Torch/vLLM/CUDA | In-process inference | Excluded | Inference remains a separate CPython/CUDA service. |
| LLM-Wiki application | Provider-free control plane and MCP adapter | Passed; production runtime pending | The workflow installs local packages and runs the filtered CI marker with the shared official-MCP adapter. Storage and production-image compatibility remain unclaimed. |
| Native extension image | Build and loader on the PyPy 3.12 ABI | Build and loader passed; storage parity unclaimed | `Dockerfile.pypy312-native` builds the Kogwistar Rust wheel with `PYO3_PYTHON` pointed at the pinned PyPy 3.12 archive interpreter, after stripping only `, "abi3-py312"` (a CPython 3.12 ABI target), installs it, and asserts `_rust` imports with `CONTRACT_VERSION == "1.0.0"`. `publish-pypy312-native-dockerhub.yml` run `52863477051` built, smoke-tested, and pushed `kogwistar-llm-wiki:pypy3.12-v0.7.25`. This is a validation image, not a production application image; storage and production-image parity remain unclaimed. |

## Promotion Rules

- A failed PyPy 3.12 CI lane fails the workflow run and blocks promotion of
  its evidence; it does not alter CPython Docker or release tags.
- The core revision, parser revision, sink revision, interpreter artifact, and
  dependency resolution must be recorded together.
- A successful import probe is not enough: Rust bridge, storage, namespace,
  provenance, MCP, and provider-free test parity are required.
- No NumPy-free PostgreSQL vector claim is allowed until the pgvector boundary
  is replaced or independently proven not to require NumPy.
