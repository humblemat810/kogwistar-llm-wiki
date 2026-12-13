# LLM-Wiki 0.7.1

Release tag: `v0.7.1`

## Release Status

- Version: `0.7.1`
- Release type: patch
- Runtime behavior: unchanged from 0.7.0
- Python package: `kogwistar-llm-wiki`
- Runtime floor: `kogwistar>=0.8.4`
- Parser range: `graph-knowledge-doc-parser>=0.2.24,<0.3`
- Obsidian sink range: `kogwistar-obsidian-sink>=0.2.5,<0.3`

## Purpose

This patch release makes the published dependency set explicit and
deterministic after the 0.7.0 release verification found that older published
sibling releases pin incompatible Kogwistar versions:

| Package | Older published version | Core pin | Compatible release |
| --- | --- | --- | --- |
| KG Doc Parser | 0.2.22 | `kogwistar==0.8.1` | 0.2.24 pins `kogwistar==0.8.4` |
| KG Doc Parser | 0.2.23 | `kogwistar==0.8.2` | 0.2.24 pins `kogwistar==0.8.4` |
| Obsidian Sink | 0.2.4 | `kogwistar==0.8.1` | 0.2.5 pins `kogwistar==0.8.4` |

Version 0.7.0 remains functionally equivalent, but 0.7.1 prevents a resolver
from backtracking into sibling releases whose Core pins conflict with
LLM-Wiki's Kogwistar 0.8.4 requirement.

## Included Changes

- Raise the parser lower bound to 0.2.24 and the sink lower bound to 0.2.5.
- Add a release metadata contract test for the package version and release
  note.
- Keep all Rust Workbench, W3C trace, provenance, telemetry, memory, MCP,
  Python-authority, and container behavior from 0.7.0 unchanged.

## Verification

The frozen release batch is:

```text
python scripts/verify_release_version.py --tag v0.7.1
python -m pytest tests/unit/test_pypi_release.py tests/unit/test_packaging_dependencies.py -q -p no:cacheprovider --tb=short
python -m build --sdist --wheel
python -m twine check dist/*
pip install --dry-run --no-cache-dir kogwistar-llm-wiki==0.7.1
```

Local release evidence:

- The version gate passed for `v0.7.1`.
- Release metadata tests passed 8/8.
- The `0.7.1` sdist and wheel built successfully and both passed
  `twine check`.
- Wheel metadata reports version `0.7.1`, `kogwistar>=0.8.4`,
  `graph-knowledge-doc-parser>=0.2.24,<0.3`, and
  `kogwistar-obsidian-sink>=0.2.5,<0.3`.
- A fresh-index resolver selected Kogwistar 0.8.4, KG Doc Parser 0.2.24, and
  Obsidian Sink 0.2.5 without a dependency conflict.

The fresh-index resolver check is intentional. A stale local pip HTTP cache
can hide newly published `pydantic-extension` or sibling releases and report
a false dependency conflict even though PyPI already contains the required
artifacts.

## Publication Artifacts

- PyPI source distribution and wheel for `kogwistar-llm-wiki==0.7.1`
- Docker Hub `kogwistar-llm-wiki:v0.7.1`, `v0.7`, and `latest`
- Docker Hub `kogwistar-llm-wiki:all-v0.7.1`, `all-v0.7`, and `all`
- GitHub release `v0.7.1` with this document and the changelog entry

## Compatibility Boundary

This release changes dependency metadata only. It does not alter graph
identity, ACL, provenance, lifecycle, event, transaction, vector-search,
Python/Rust selection, or browser/native execution semantics.
