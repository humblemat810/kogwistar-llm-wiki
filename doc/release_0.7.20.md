# LLM-Wiki 0.7.20

## Release Status

- Release tag: `v0.7.20`
- Version: `0.7.20`
- Release type: patch
- Kogwistar floor: `0.8.11`
- KG Doc Parser range: `0.2.31` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Changes since 0.7.19

### Maintenance selection projection reads

- Load the maintenance request node through the explicit id-column path and
  verify its `workspace_id` metadata, avoiding PostgreSQL projection filters
  that treat top-level `id` as a JSONB metadata key.
- Push `workspace_id` filtering into maintenance candidate node and edge reads
  so bounded projection windows are scoped before truncation rather than
  filtering a global first-N result afterward.
- Add regressions covering explicit request-node lookup and selection from a
  projection whose global first-N window contains other workspaces.

## Upstream note

The underlying Kogwistar projection-read behavior remains a separate core
issue: `where={"id": ...}` is interpreted as a metadata filter, and temporary
namespace scoping does not constrain PostgreSQL projection reads. This release
avoids both behaviors on the reported maintenance-selection path.

## Verification

- Focused maintenance selection batch: 9 passed.
- Adjacent maintenance orchestration batch: 44 passed.
- Selected Ruff rules `E4,E7,E9,F`: passed.
- `scripts/verify_release_version.py --tag v0.7.20` passes.
