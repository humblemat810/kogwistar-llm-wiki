# LLM-Wiki 0.7.14

## Release Status

- Release tag: `v0.7.14`
- Version: `0.7.14`
- Release type: patch
- Kogwistar floor: `0.8.11`
- KG Doc Parser range: `0.2.31` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Changes since 0.7.13

### Include ontology data in wheels and Docker images

- Added `ontology/*.json` to `kogwistar_llm_wiki` package data so the
  installed `page_document_assembler.json` is adjacent to its resolver.
- Added a packaging regression test so the wheel cannot silently omit the
  ontology JSON again.

## Verification

- `scripts/verify_release_version.py --tag v0.7.14` passes.
- Packaging and version-agreement tests pass locally.
- A local wheel build contains
  `kogwistar_llm_wiki/ontology/page_document_assembler.json`.
