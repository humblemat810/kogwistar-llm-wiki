# LLM-Wiki 0.7.30

## Release Status

- Release tag: `v0.7.30`
- Version: `0.7.30`
- Release type: patch
- Kogwistar floor: `0.8.15`
- KG Doc Parser range: `0.2.34` to `<0.3`
- Obsidian Sink range: `0.2.10` to `<0.3`

## Changes since 0.7.29

### WASM port-contracts shim

Add a wasm-safe port-contracts shim crate that reuses the existing port
sources through a Cargo path dependency. This keeps the browser-facing
contract surface separate from native-only runtime adapters without rewriting
domain logic or weakening native concurrency guarantees.

### Repository cleanup

Remove the machine-specific slots benchmark artifact and update documentation
references to use the repeatable slots-benchmark workflow.

## Verification

- Frozen version batch passes locally:
  `tests/unit/test_packaging_dependencies.py`,
  `tests/unit/test_pypy_profile.py`, and
  `tests/integration/test_rmp_ci_contract.py`.
- Core fix evidence (frozen batch, llm-wiki
  `tests/unit/test_lane_message_contract_integration.py`): baseline 7 failed
  -> 7 passed against core 0.8.15; surrounding batch 107 passed, 2 skipped
  (postgres DSN-gated).
- Clean-environment resolution of `kogwistar-llm-wiki==0.7.30` resolves
  `kogwistar==0.8.15`, `graph-knowledge-doc-parser==0.2.34`, and
  `kogwistar-obsidian-sink==0.2.10` together.
