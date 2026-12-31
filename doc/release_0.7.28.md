# LLM-Wiki 0.7.28

## Release Status

- Release tag: `v0.7.28`
- Version: `0.7.28`
- Release type: patch
- Kogwistar floor: `0.8.14`
- KG Doc Parser range: `0.2.33` to `<0.3`
- Obsidian Sink range: `0.2.9` to `<0.3`

## Changes since 0.7.27

### Chroma where-grammar fix chain and ADR-022 scoped-read protocol

0.7.27's CI failed both MCP container smoke jobs: the 0.8.12
namespace-scoped reads compose an `$and` wrapper around the caller's multi-key
filter, and chromadb 1.5.9's `validate_where` rejects nested multi-key clauses
(every clause must carry exactly one top-level key), so every Python-backend
Chroma read (`status`/`ingest` via `ReviewQueryService.get_review_nodes`)
raised `ValueError`. Core 0.8.13 normalizes those filters at the Chroma
backend boundary (core PR #109), emitting the same single-key grammar the Rust
chroma store has always emitted. Core 0.8.14 (core PR #110, ADR-022) then
promotes that boundary fix into a formal `WhereFilterBackend` protocol: a
portable single-key where-DSL denominator grammar, per-backend
`normalize_scoped_where` composition hooks for the Chroma, PostgreSQL, and
in-memory backends, and fail-closed protocol enforcement. No Rust change was
needed at either step — the Rust stores scope natively and already emit the
mandated grammar.

This release aligns the whole chain on Core `0.8.14`:

- KG Doc Parser floor raised to `0.2.33`, which pins `kogwistar==0.8.14`
  (parser tag `v0.2.33`, commit `3cf093b9f673e3185f207bc737ed63b4e21c6e22`).
- Obsidian Sink floor raised to `0.2.9`, which pins `kogwistar==0.8.14`
  (sink tag `v0.2.9`, commit `00ccff04a31d979ddbff60f546e682fa72c55f9c`).
- All CI and container workflows pin core revision `70f82cb34c7d61c506c5e75c00047cd5ba8ec2fa`, parser
  revision `3cf093b9f673e3185f207bc737ed63b4e21c6e22`, and sink revision `00ccff04a31d979ddbff60f546e682fa72c55f9c`.

## Verification

- Frozen version batch passes locally:
  `tests/unit/test_packaging_dependencies.py`,
  `tests/unit/test_pypy_profile.py`, and
  `tests/integration/test_rmp_ci_contract.py`.
- The MCP container smoke jobs (python/rust/interop) pass on this release's
  CI — the same jobs that failed for 0.7.27 on the chroma where-grammar bug.
- Clean-environment resolution of `kogwistar-llm-wiki==0.7.28` resolves
  `kogwistar==0.8.14`, `graph-knowledge-doc-parser==0.2.33`, and
  `kogwistar-obsidian-sink==0.2.9` together.

