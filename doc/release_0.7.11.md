# LLM-Wiki 0.7.11

## Release Status

- Release tag: `v0.7.11`
- Version: `0.7.11`
- Release type: patch
- Kogwistar floor: `0.8.9`
- KG Doc Parser range: `0.2.31` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Changes since 0.7.10

### Curation guideline soft prompt layer (ADR steps 1-5)

- The workspace advisory curation guideline is now a first-class
  artifact: per-workspace store (`CurationGuidelineStore`), content
  digest (`guideline_digest`), and never-validate semantics (advisory
  only; no validation, filtering, or authorization changes and
  `_DESIRED_KEYS` is unchanged).
- The maintenance prompt seams inject the advisory guideline, and the
  ADR Revision 1 extraction/curation attention scopes are wired into
  the parser dispatch. This consumes the `graph-knowledge-doc-parser`
  `0.2.31` guidance-seam release; this release raises the parser floor
  accordingly.
- Maintenance events are stamped with `guideline_digest` so guideline
  provenance is traceable per event.
- The Rust port mirrors the guideline contract, and this release
  completes Rust write-path parity: `CurationGuidelineStore` reads and
  writes the identical per-workspace artifact (same filename
  convention, byte-identical digests) and the Rust MCP gateway exposes
  the `curation_guideline` tool (get/set/clear). Both runtimes now
  publish the same 19-tool surface; the interop container test freezes
  full surface equality.
- Rust live prompt injection remains deferred until a real Rust prompt
  seam replaces the `structured_runner` echo stub; the store and tool
  are real, the injection consumer is not yet wired.

### User-facing guideline write path (#89)

- New CLI: `llm-wiki curation-guideline {set,show,clear}` (requires
  `--data-dir` or `KOGWISTAR_DATA_DIR`) with `--guideline`,
  `--extraction-guideline`, `--curation-guideline`, `--salience`, and
  `--demote` options.
- New MCP tool: `curation_guideline` (write scope) with
  `operation: get|set|clear`.
- Frozen batch: 20 new selectors (`test_curation_guideline_cli.py`,
  `test_curation_guideline_mcp.py`); adjacent gateway/capability/CLI
  regression batch 135 passed. Rust parity adds
  `tests/unit/test_curation_guideline_cross_language.py` and the
  `mcp_tool_contract_parity` / `mcp_tool_semantics` curation batches.

### CI and dependency alignment

- CI pins Kogwistar core `v0.8.10` (`35c9e570`) and refreshes the
  PyPy 3.12 evidence; profile-pin assertions align with the core
  `0.8.10` constraints and the current 3.12 beta workaround set.
- `graph-knowledge-doc-parser` floor raised to `0.2.31` (guidance
  seam).

## Verification

- `scripts/verify_release_version.py --tag v0.7.11` passes.
- Packaging and PyPy profile version-agreement tests pass locally.
- Hosted CI and Docker Hub publication run after the `v0.7.11` tag.
