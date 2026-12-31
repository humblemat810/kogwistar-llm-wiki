# LLM-Wiki 0.7.27

## Release Status

- Release tag: `v0.7.27`
- Version: `0.7.27`
- Release type: patch
- Kogwistar floor: `0.8.12`
- KG Doc Parser range: `0.2.32` to `<0.3`
- Obsidian Sink range: `0.2.8` to `<0.3`

## Changes since 0.7.26

### Published dependency-chain alignment

0.7.26 raised the Kogwistar floor to `0.8.12`, but the published sibling
pins did not follow: `graph-knowledge-doc-parser==0.2.31` pins
`kogwistar==0.8.9` and `kogwistar-obsidian-sink==0.2.7` pins
`kogwistar==0.8.6`, so a plain `pip install kogwistar-llm-wiki==0.7.26`
could not resolve the published dependency set. This release aligns the
whole chain on published Core `0.8.12`:

- KG Doc Parser floor raised to `0.2.32`, which pins `kogwistar==0.8.12`
  (parser tag `v0.2.32`, commit `d1a0b22`).
- Obsidian Sink floor raised to `0.2.8`, which pins `kogwistar==0.8.12`
  (sink tag `v0.2.8`, commit `cffa89f`).
- All CI and container workflows pin parser revision `d1a0b22` and sink
  revision `cffa89f`; the Kogwistar core revision stays `2ccf48ba`, the
  published `0.8.12` release content.

No runtime behavior changes in this repository; this is a dependency and
pin-alignment release.

## Verification

- Frozen version batch passes locally:
  `tests/unit/test_packaging_dependencies.py`,
  `tests/unit/test_pypy_profile.py`, and
  `tests/integration/test_rmp_ci_contract.py`.
- Parser side: the CI-marker batch passed 608 tests with 1 skip against
  `kogwistar==0.8.12`; the sink release metadata contract passed.
- Clean-environment resolution of `kogwistar-llm-wiki==0.7.27` resolves
  `kogwistar==0.8.12`, `graph-knowledge-doc-parser==0.2.32`, and
  `kogwistar-obsidian-sink==0.2.8` together.
