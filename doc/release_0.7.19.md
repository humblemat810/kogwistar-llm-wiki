# LLM-Wiki 0.7.19

## Release Status

- Release tag: `v0.7.19`
- Version: `0.7.19`
- Release type: patch
- Kogwistar floor: `0.8.11`
- KG Doc Parser range: `0.2.31` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Changes since 0.7.18

### Curated document-edit node grounding

- Resolve cited spans from document-edit `add_node` mutations before patch
  validation, including multiple cited targets for contradiction-style
  operations.
- Copy the resolved mutation spans into persisted node provenance so curated
  nodes carry real grounding instead of ungrounded stubs.
- Add verified incident-edge spans as a fallback when collecting crosslink
  evidence from already-persisted document-edit nodes.
- Preserve the same `add_node` span payload in the Rust document-edit port.

## Verification

- Focused Python batch: 54 passed.
- Rust document-edit batch: 28 passed.
- Selected Ruff rules `E4,E7,E9,F`: passed.
- Rust formatting and workspace checks: passed.
- `scripts/verify_release_version.py --tag v0.7.19` passes.
