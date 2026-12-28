# LLM-Wiki 0.7.18

## Release Status

- Release tag: `v0.7.18`
- Version: `0.7.18`
- Release type: patch
- Kogwistar floor: `0.8.11`
- KG Doc Parser range: `0.2.31` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Changes since 0.7.17

### Raw maintenance-first MCP curation

- Expose durable raw-page ingest policy fields (`source_format`,
  `operation_mode`, `parser_mode`, `parser_lane`, and `promotion_mode`) in
  the MCP `ingest` and `reingest` schemas.
- Preserve explicitly heuristic `page_index` raw-text sources during
  maintenance parsing while keeping configured-provider precedence for
  legacy heuristic metadata that lacks the durable raw-text policy.
- Persist the parser lane in ingest artifact metadata and read authoritative
  revision metadata during maintenance parsing.

### Cross-namespace endpoint hardening

- After namespace projection scans, resolve unresolved page ids with
  exact-ID reads so capped or incomplete projections cannot reject pending
  source endpoints.
- Add a regression proving an id absent from a projection scan is recovered
  from exact-ID lookup without bypassing namespace authorization.

## Verification

- Focused hardening batch: 8 passed.
- Adjacent maintenance/document-edit batch: 99 passed.
- Selected Ruff rules `E4,E7,E9,F`: passed.
- `scripts/verify_release_version.py --tag v0.7.18` passes.
