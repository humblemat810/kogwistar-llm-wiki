
# LLM-Wiki 0.7.13

## Release Status

- Release tag: `v0.7.13`
- Version: `0.7.13`
- Release type: patch
- Kogwistar floor: `0.8.11`
- KG Doc Parser range: `0.2.31` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Changes since 0.7.12

### Ontology document_edit smoke coverage (PR #93)

- New `tests/smoke/test_ontology_document_edit_smoke.py` with 2 regression smoke tests covering the topology ontology / `document_edit` MCP path:
  - `test_dummy_pdf_ingests_as_pages_and_persists_global_offsets` — ingests a form-feed-joined dummy PDF through `page_index`, asserting one PAGE node per page, real page numbers, **global** (non page-local) start offsets, exclusive end chars, and source cluster ids.
  - `test_curation_topology_link_with_fuzzy_span_persists` — `mark_same_document`, `next_page` chaining, `assert_topic_link` with a near-miss excerpt resolved via the fuzzy rung of the span ladder, applied through `apply_maintenance_patch` (`DERIVE_ENTITY` intent) and read back with resolver span verbatim.
- Frozen unit batch `tests/unit/test_document_edit.py`: 22/22 pass.
- `ruff check src tests scripts --select E4,E7,E9,F` clean on the new smoke file and `tests/unit/test_document_edit.py`.

## Verification

- `scripts/verify_release_version.py --tag v0.7.13` passes.
- Packaging and PyPy profile version-agreement tests pass locally.
- Smoke + unit regression batches pass locally (`tests/smoke/test_ontology_document_edit_smoke.py`, `tests/unit/test_document_edit.py`).
- Hosted CI and Docker Hub publication run after the `v0.7.13` tag.

No dependency pin changes in this release: Kogwistar core CI pin stays `35c9e570` (v0.8.10), parser floor stays `0.2.31`, Obsidian Sink floor stays `0.2.7`.
