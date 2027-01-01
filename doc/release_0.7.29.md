# LLM-Wiki 0.7.29

## Release Status

- Release tag: `v0.7.29`
- Version: `0.7.29`
- Release type: patch
- Kogwistar floor: `0.8.15`
- KG Doc Parser range: `0.2.34` to `<0.3`
- Obsidian Sink range: `0.2.10` to `<0.3`

## Changes since 0.7.28

### Lane message claims-only visibility fix chain (core 0.8.15)

Since core `e3294aec` (v0.8.12), durable `storage_ns` claims take first
authority for lane namespace resolution and Python-backend reads compose
namespace equality. But `LaneMessagingService._row_visible` still read the
message node under the ambient/base namespace. Claims-only readers (no ambient
scope — the contract used by llm-wiki's job dispatch) found the lane meta
rows, then the visibility check found 0 nodes and silently dropped every row.
Core 0.8.15 (core PR #111) makes `_row_visible` wrap its `read.get_nodes` in
`scoped_namespace`, mirroring the composition `find_messages` already applies.
No data model, schema, wire format, or public API changes; no Rust change.

This release aligns the whole chain on Core `0.8.15`:

- KG Doc Parser floor raised to `0.2.34`, which pins `kogwistar==0.8.15`
  (parser tag `v0.2.34`, commit `e44a54c88be9722a7936ef6747269b53164e13ef`).
- Obsidian Sink floor raised to `0.2.10`, which pins `kogwistar==0.8.15`
  (sink tag `v0.2.10`, commit `a9ad9fbdb3d743ae85242f3e463790f480791106`).
- All CI and container workflows pin core revision
  `46ecb976ae08eb11f0be4a0d34330c2465834f00`, parser revision
  `e44a54c88be9722a7936ef6747269b53164e13ef`, and sink revision
  `a9ad9fbdb3d743ae85242f3e463790f480791106`.

## Verification

- Frozen version batch passes locally:
  `tests/unit/test_packaging_dependencies.py`,
  `tests/unit/test_pypy_profile.py`, and
  `tests/integration/test_rmp_ci_contract.py`.
- Core fix evidence (frozen batch, llm-wiki
  `tests/unit/test_lane_message_contract_integration.py`): baseline 7 failed
  -> 7 passed against core 0.8.15; surrounding batch 107 passed, 2 skipped
  (postgres DSN-gated).
- Clean-environment resolution of `kogwistar-llm-wiki==0.7.29` resolves
  `kogwistar==0.8.15`, `graph-knowledge-doc-parser==0.2.34`, and
  `kogwistar-obsidian-sink==0.2.10` together.
