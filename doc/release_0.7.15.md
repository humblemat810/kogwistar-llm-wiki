# LLM-Wiki 0.7.15

## Release Status

- Release tag: `v0.7.15`
- Version: `0.7.15`
- Release type: patch
- Kogwistar floor: `0.8.11`
- KG Doc Parser range: `0.2.31` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Changes since 0.7.14

### Make document_edit apply end to end

- Wire the document edit store and ontology resolver into combined and MCP
  server gateways.
- Validate and apply curated edits through the Kogwistar maintenance write
  subsystem while preserving ACL and provenance invariants.
- Model document grouping as append-only `document_group` nodes and
  `member_of_document` edges instead of raw source-node cluster mutations.
- Retain proposal-only behavior behind an explicit `apply: false` request.
- Preserve resolved `source_cluster_id` provenance on spans and derived group
  metadata.
- Mirror the append-only grouping contract and deterministic edge IDs in the
  Rust port.

## Verification

- `tests/unit/test_document_edit.py` passes 24 cases.
- `tests/smoke/test_ontology_document_edit_smoke.py` passes 3 cases.
- `rust/crates/kogwistar-llm-wiki-port/src/document_edit.rs` has 17 passing
  focused Rust tests.
- `scripts/verify_release_version.py --tag v0.7.15` passes.
