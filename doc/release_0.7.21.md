# LLM-Wiki 0.7.21

## Release Status

- Release tag: `v0.7.21`
- Version: `0.7.21`
- Release type: patch
- Kogwistar floor: `0.8.11`
- KG Doc Parser range: `0.2.31` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Changes since 0.7.20

### Versioned document_edit history + Rust MCP parity

- Add versioned `document_edit` history operations so curated page-group and
  document-edit mutations are auditable over time.
- Bring the Rust MCP tool surface into parity with Python: `cargo
  test --test mcp_tool_contract_parity` = 5/5 pass; both runtimes expose the
  same 23-tool capability surface (`query`, `search`, `ingest`, `source`,
  `reingest`, `maintain`, `status`, `hypergraph_search`, `history`,
  `memory_recall`, `memory_capture`, `memory_review`, `multimodal_capture`,
  `multimodal_index`, `multimodal_search`, `multimodal_status`, `propose`,
  `confirm`, `curation_guideline`, `document_edit`, `node_history`,
  `knowledge_diff`, `personal_write`).

### RBAC / ACL core write admission

- Complete slice 5 optional core write admission so namespace ACL checks are
  honored on curator/reader write paths.

### Maintenance worker

- Add read-only maintenance orchestrator triage worker and trace logpoints so
  maintenance candidate selection and execution are observable.
- Push workspace_id filtering into maintenance candidate node and edge reads so
  bounded projection windows are scoped before truncation.

### CI / PyPy

- Promote PyPy 3.12 lane to gating CI (official v8.0.1 archive; core now
  passes PyPy 3.12, no longer experimental).
- Align integration and interop MCP container tool-surface counts to 23.

### Docs / tutorials

- Add raw-page redirect-curation end-to-end tutorial and smoke test covering
  ingestion of raw pages, redirect nodes, maintenance-worker curation, and
  curated knowledge nodes with a fake prepared payload.

## Verification

- `tests/unit/test_agent_gateway.py`: 27 passed.
- `tests/unit/test_workbench_http.py`: 8 passed.
- `cargo fmt --check`: passes.
- `cargo test --test mcp_tool_contract_parity`: 5/5 passed.
- Selected Ruff rules `E4,E7,E9,F`: passed.
- `scripts/verify_release_version.py --tag v0.7.21` passes.

## Upstream note

The underlying Kogwistar projection-read behavior (`where={"id": ...}`
interpreted as a metadata filter) remains a separate core issue; this release
avoids both behaviors on the reported maintenance-selection path.
