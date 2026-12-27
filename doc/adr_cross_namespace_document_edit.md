# ADR: Cross-namespace document_edit apply and N-ary document grouping

- Status: draft (feature branch `feat/cross-namespace-document-edit`)
- Supersedes: nothing; extends `doc/adr_ontology_driven_document_edit.md`
  and `doc/adr_rbac_acl_layering.md`
- Target release: 0.7.17

## Problem

Two downstream-reported gaps remain open on `main` (0.7.16), verified against
the current tree:

1. **Cross-namespace apply (item a).** `apply_document_edit()`
   (`src/kogwistar_llm_wiki/agent/document_edit_apply.py:68`) applies through
   `apply_maintenance_patch_for_scope()`, which for workspace scope opens
   `_temporary_namespace(engines.kg, ns.curated_kg_space)`
   (`src/kogwistar_llm_wiki/maintenance/maintenance_patch_apply.py:340`) and
   validates endpoints against `_read_active_ids(engine, "node")` inside that
   namespace (`maintenance_patch_apply.py:156`). Page nodes living in
   `source` / `base_kg` (the `maintenance_first` / pending path) are therefore
   invisible and every grouping edge fails with `missing_edge_endpoint`
   (`src/kogwistar_llm_wiki/maintenance/maintenance_patches.py:314`).
   Grouping only works for sync-promoted pages already in `curated_kg`, which
   forces re-ingest and collapses the pending-to-curated review seam.

2. **N-ary grouping writes (item b).** `MaintenancePatchOperation` carries
   scalar `from_node_id` / `to_node_id` only
   (`src/kogwistar_llm_wiki/maintenance/maintenance_patches.py:91`) and
   `_edge_from_operation` emits `source_ids=[from_node_id]`,
   `target_ids=[to_node_id]` (`maintenance_patch_apply.py:1091`). The core
   `Edge` model already supports multi-endpoint lists; the gap is entirely in
   the llm-wiki patch layer.

3. **Read-side discovery (new, found while drafting).** The downstream usage
   example assumes "N binary `member_of_document` edges into one
   `document_group` node, which `hypergraph_search` surfaces as a hyperedge on
   read". That assumption is false today: `LensEdge.is_hyperedge`
   (`src/kogwistar_llm_wiki/workbench/semantic_lens.py:119`) requires
   `len(source_ids) + len(target_ids) > 2`, so N binary edges (1+1=2 each)
   are surfaced as plain edges, never as hyperedges. A true N-ary edge
   (N sources + 1 target = N+1 endpoints) satisfies the existing read path;
   alternatively the read path can coalesce binary bundles. This ADR supports
   both (D2 writes N-ary canonically; D4 adds an explicit coalesced view).

## Goals

- Grouping applies to pending / `maintenance_first` pages without re-ingest.
- One `document_edit` call can attach N page nodes to one `document_group`
  and the result is visible as a hyperedge through `hypergraph_search`.
- The cross-namespace resolution set and hyperedge cardinality are declared
  in the ontology package JSON, configurable per workspace and composable
  through the existing 0.7.16 selection chain (explicit path, per-workspace
  JSON, `LLM_WIKI_ONTOLOGY_PATHS`, bundled default).
- Writes stay on the canonical engine write subsystem; no raw table writes.
- RBAC and namespace-ACL invariants from 0.7.16 are preserved, not bypassed.
- Full Rust parity per repo convention (Rust mirrors Python with
  doc-commented references).

## Non-goals

- Changing ingestion or promotion semantics.
- Cross-workspace grouping (still rejected; workspace-scoped only).
- Mutating or tombstoning raw page nodes (append-only grouping remains).
- General-purpose arbitrary hyperedges outside ontology-declared shapes.

## Design

### D1. Cross-namespace endpoint resolution

- New helper `resolve_document_edit_endpoints(engines, workspace_id,
  node_ids)` in `src/kogwistar_llm_wiki/agent/document_edit_apply.py`
  (mirrored in Rust `document_edit.rs`):
  - Reads the resolution namespace set from the active ontology package
    (D5, `endpoint_resolution.namespaces`; default
    `["source", "base_kg", "curated_kg"]`).
  - For each namespace, opens the read namespace on `engines.kg` and collects
    active node ids (read-only; no temporary writes, no tombstone revival).
  - Returns the union plus the owning namespace per id (for diagnostics and
    ACL checks). Unknown ids still fail with `missing_edge_endpoint`.
- `apply_document_edit()` passes this union as `active_node_ids` into
  `apply_maintenance_patch_for_scope()` (the parameter already exists at
  `maintenance_patch_apply.py:141`); the **write** namespace remains
  `curated_kg` per the 0.7.15 append-only grouping design. Grouping edges are
  curation artifacts, not raw-fact mutations, so they belong in curated space.
- Resolution is filtered by the caller's readable namespaces: an `end_user`
  principal (curated-read-only tool set, 0.7.16 tool policy) resolves only
  within namespaces its ACL grants read access to; `ro`/`rw`/`curator`/`admin`
  resolve per core ACL graph semantics. Resolution never widens write scope.
- Protected-raw-fact and ACL checks in `apply_maintenance_patch` are
  unchanged; the union only extends the endpoint *visibility* set.

### D2. `document_edit` grouping operations

- Extend the operation set in
  `src/kogwistar_llm_wiki/agent/document_edit_tools.py`:
  - `group_pages` (new): `document_id` + `page_node_ids: [N ids]` + optional
    `ordered: bool`. Validation (ontology-gated):
    - every page id resolves via D1,
    - each page node's class satisfies the `member_of_document` edge shape
      source roles,
    - the target `document_group` node either exists or is created by the
      same patch (append-only),
    - cardinality of the emitted relation is within the ontology-declared
      bounds (D5).
  - Emitted mutations:
    - one `add_node` for the `document_group` when missing,
    - one **N-ary** `member_of_document` edge with
      `source_ids = page_node_ids`, `target_ids = [document_group]`
      (canonical; satisfies `is_hyperedge` on read),
    - optional ordered `next_page` binary edges when `ordered` is true and
      `page_number` metadata is present (unchanged semantics).
  - `mark_same_document` keeps its current binary emit for backward
    compatibility but gains an optional `as_hyperedge: bool` (default false
    on the legacy operation to keep digests stable; `group_pages` is the
    hyperedge-native surface).
- Proposal digests stay byte-stable for legacy operations (existing
  `test_legacy_digest_stable_with_optional_span_params` guard).

### D3. Maintenance patch multi-endpoint support

- `MaintenancePatchOperation` (`maintenance_patches.py`) gains optional
  `from_node_ids: list[str]` and `to_node_ids: list[str]` with a shape
  validator:
  - exactly one of {`from_node_id`, `from_node_ids`} and of
    {`to_node_id`, `to_node_ids`} per `ADD_EDGE`;
  - list forms require `len >= 1`; mixing scalar and list in one operation is
    a `ValueError`;
  - `ADD_EDGE` list form requires provenance (existing rule) and the same
    namespace-prefix rule on `edge_id`.
- `validate_maintenance_patch` checks **every** endpoint in the lists against
  `active_or_created_nodes` (replaces the single-endpoint checks; scalar form
  is the length-1 special case).
- `_edge_from_operation` maps lists to `Edge.source_ids` / `Edge.target_ids`
  (core already supports it); scalar form unchanged, so existing patch
  artifacts and digests are stable.
- Crosslink ACL derivation (`_crosslink_acl_metadata`) applies only to
  scalar-form crosslink intents; list-form document-grouping edges take the
  workspace curated namespace ACL stamp (already applied via `acl_metadata`).

### D4. Read-side surfacing

- True N-ary edges: no change needed; `LensEdge.is_hyperedge` already
  classifies them (`semantic_lens.py:119`) and `hypergraph_search` returns
  them in the `hyperedges` bucket.
- Coalesced binary view (new, additive): `SemanticLensConfig`
  (`src/kogwistar_llm_wiki/workbench/semantic_lens.py:55`) gains
  `coalesce_binary_edges: bool = True`. When true, the lens builder groups
  visible binary edges by `(relation, target_id)` and, for bundles of `N >= 2`,
  additionally emits an implied hyperedge entry with:
  - `id` = deterministic stable id of the bundle,
  - `source_ids` = sorted constituent source ids,
  - `metadata["implied_hyperedge"] = True` and
    `metadata["constituent_edge_ids"] = [...]`,
  - counted against `max_hyperedges` like real hyperedges.
  This makes the downstream example ("N binary edges surfaced as a hyperedge
  on read") work for data written by older versions or by the legacy binary
  path, without rewriting stored edges. Opt-out via the lens argument for
  callers that need exact storage shape.
- Rust parity: same coalescing rule and metadata keys in the Rust lens port.

### D5. Configurable, composable cross-namespace ontology (JSON)

Additive, optional fields in the ontology package JSON (schema stays
`version: 1`; absent fields mean today's behavior):

```json
{
  "endpoint_resolution": {
    "namespaces": ["source", "base_kg", "curated_kg"],
    "write_namespace": "curated_kg"
  },
  "edge_shapes": [
    {
      "relation": "member_of_document",
      "allowed_source_roles": ["src"],
      "allowed_target_roles": ["tgt"],
      "max_source_endpoints": 0,
      "max_target_endpoints": 1
    }
  ]
}
```

- `endpoint_resolution.namespaces`: ordered list of graph spaces used for D1
  endpoint resolution. `write_namespace`: where grouping edges are written
  (must be `curated_kg` in this release; other values are a typed config
  error, reserved for future use).
- `max_source_endpoints` / `max_target_endpoints`: cardinality bounds per
  relation; `1` (default when absent) = binary only, `0` = unbounded, `N` =
  at most N endpoints on that side. Violations produce
  `edge_cardinality_violation:<relation>:<side>` (new deterministic error
  code, frozen cross-language).
- Parsing: `_parse_ontology_package` (`resolver.py`) reads the new fields
  with defaults; `OntologyPackage` / `OntologyEdgeShapeDescriptor` gain the
  fields; digest rendering includes them only when non-default so existing
  packages keep their current digests.
- Composition (`compose_ontology_packages`, `ontology/config.py`):
  - identical duplicates dedupe as today;
  - `endpoint_resolution`: identical across members merges to one; differing
    namespace lists or write namespaces raise a typed composition conflict
    (`OntologyCompositionConflict`, new code `endpoint_resolution_conflict`);
  - edge-shape cardinality: identical duplicates dedupe; differing bounds for
    the same relation raise `edge_cardinality_conflict`;
  - composed digest covers the new fields when present.
- Selection reuses the unchanged 0.7.16 priority chain: explicit path,
  per-workspace `<data_dir>/ontology/<workspace>.json`,
  `LLM_WIKI_ONTOLOGY_PATHS`, bundled default. So cross-namespace behavior is
  configurable per workspace with a JSON file, exactly like the rest of the
  ontology surface.
- The bundled `page_document_assembler.json` gains the new fields
  (`member_of_document` unbounded sources; `next_page` stays binary;
  `endpoint_resolution` as above). Its `content_digest` changes; the frozen
  cross-language digest constant test
  (`tests/unit/test_document_edit.py::test_cross_language_digest_constant`)
  is updated in the same commit, in both languages.

### D6. Rust parity

In `rust/crates/kogwistar-llm-wiki-port/src/document_edit.rs` (mirroring the
Python modules with doc-commented references, per convention):

- `resolve_endpoints` mirroring `resolve_document_edit_endpoints` (namespace
  union, RBAC-filtered, owner map).
- `group_pages` validation and mutation emission mirroring D2.
- Multi-endpoint edge construction mirroring D3 (`from_node_ids` /
  `to_node_ids`, cardinality checks).
- Ontology parsing + composition of the new JSON fields mirroring D5, with
  byte-identical digest rendering; file/env sources stay gated off for the
  wasm32 browser build (same rule as 0.7.16).
- Lens coalescing mirroring D4 with identical metadata keys.
- Frozen cross-language constants: error codes, digest algorithm, default
  cardinality values.

## Security and invariants

- Apply gate: `document_edit` apply requires `curator` or `admin` scope from
  the 0.7.16 RBAC layer; `end_user` may validate proposals (read-only) but
  not apply. Tool policy unchanged otherwise.
- Namespace ACL: written grouping edges keep the curated-workspace ACL stamp
  (`workspace_acl_metadata(..., GraphSpace.CURATED_KG)`); resolution is
  read-only and respects core ACL graph read semantics per caller.
- Raw-fact protection unchanged: page nodes are never mutated or tombstoned
  by this path; grouping is append-only in curated space.
- No new cross-workspace surface: resolution namespaces are all
  workspace-scoped (`ws:<id>:...`).

## Alternatives considered

- **Promote-first (Option A):** re-ingest pages with sync promotion, then
  group in curated. Rejected: rework, non-deterministic re-parse, collapses
  the pending-to-curated seam.
- **Write grouping edges into the source namespace:** rejected; grouping is
  curation semantics, and the 0.7.15 design plus existing smoke tests place
  it in curated space. Cross-namespace *read* resolution is the minimal fix.
- **Read-side coalescing only (no N-ary writes):** rejected as sole fix; the
  user decision on record is N-ary hyperedge writes. Coalescing is kept only
  as an additive read view (D4) for legacy/binary data.
- **New `ADD_HYPEREDGE` operation kind:** rejected in favor of extending
  `ADD_EDGE` with list forms; keeps one operation taxonomy, one validation
  path, and scalar-form digests stable.

## Compatibility and rollout

- Defaults are backward compatible: absent JSON fields mean curated-only
  resolution and binary edges; the D4 coalesced view is the only behavior
  change for existing readers (additive entries in the `hyperedges` bucket,
  opt-out available). Called out in release notes.
- Bundled ontology digest change is intentional and frozen in both suites.
- No storage migration; no lockfile-affecting dependency changes.

## Frozen test batch (tracklist)

Baseline recorded on `feat/cross-namespace-document-edit` @ `eb5b11a`
before implementation. Denominators are authoritative; skipped/unrun do not
pass.

### New tests (added first, red until implementation)

`tests/unit/test_cross_namespace_document_edit.py` (5):
- `test_endpoint_resolution_unions_source_base_kg_curated`
- `test_endpoint_resolution_filtered_by_caller_readable_namespaces`
- `test_apply_groups_pending_pages_into_curated_document_group`
- `test_unknown_endpoint_still_rejected`
- `test_resolution_namespaces_from_ontology_config_override`

`tests/unit/test_document_edit_hyperedge.py` (6):
- `test_operation_accepts_list_endpoints_and_rejects_mixed_forms`
- `test_validator_checks_every_endpoint`
- `test_hyperedge_apply_persists_multi_source_edge`
- `test_cardinality_violation_rejected`
- `test_group_pages_emits_group_node_and_hyperedge`
- `test_legacy_mark_same_document_digest_stable`

`tests/unit/test_ontology_config.py` additions (3):
- `test_endpoint_resolution_identical_members_dedupe`
- `test_endpoint_resolution_conflict_is_typed`
- `test_edge_shape_cardinality_composition`

`tests/smoke/test_ontology_document_edit_smoke.py` additions (2):
- `test_pending_pages_group_via_hyperedge_and_surface_in_hypergraph_search`
- `test_custom_json_ontology_enables_cross_namespace_resolution`

Rust `rust/crates/kogwistar-llm-wiki-port/tests/cross_namespace_document_edit.rs` (6):
- `endpoint_resolution_unions_namespaces`
- `endpoint_resolution_rbac_filter`
- `group_pages_builds_multi_source_edge`
- `cardinality_violation_fails_closed`
- `ontology_json_parses_new_fields_with_defaults`
- `compose_conflict_codes_match_python`

### Existing regression guards (must stay green)

- `tests/unit/test_document_edit.py` (24 tests incl. digest-constant guards)
- `tests/unit/test_ontology_config.py` (15 tests)
- `tests/unit/test_rbac_acl_layering.py` (26 tests)
- patch-apply suites touching `MaintenancePatchOperation`
  (`tests/unit/test_crosslink_proposals.py` and patch-apply selectors,
  finalized at batch freeze)
- `tests/unit/test_agent_gateway.py` document_edit wiring tests
- `rust/crates/kogwistar-llm-wiki-port/tests/mcp_tool_contract_parity.rs` (5)
- `rust/crates/kogwistar-llm-wiki-port/tests/rbac_acl_layering.rs` (8)

### Execution order

1. Focused unit: the four new/extended Python unit files.
2. Rust: `cargo test -p kogwistar-llm-wiki-port cross_namespace_document_edit`.
3. Integration/smoke: the two new smoke tests plus
   `tests/smoke/test_ontology_document_edit_smoke.py`.
4. Full CI after push (mandatory per AGENTS.md).

## Implementation surfaces (fine tracklist)

| Surface | File(s) | Status |
| --- | --- | --- |
| Endpoint resolution helper | `src/kogwistar_llm_wiki/agent/document_edit_apply.py` | pending |
| `group_pages` operation + validator | `src/kogwistar_llm_wiki/agent/document_edit_tools.py`, `ontology/resolver.py` | pending |
| Patch operation list forms + validation | `src/kogwistar_llm_wiki/maintenance/maintenance_patches.py` | pending |
| Multi-endpoint edge emission | `src/kogwistar_llm_wiki/maintenance/maintenance_patch_apply.py` | pending |
| Lens coalesced view | `src/kogwistar_llm_wiki/workbench/semantic_lens.py` | pending |
| Ontology JSON fields + parsing + digest | `src/kogwistar_llm_wiki/ontology/resolver.py`, `page_document_assembler.json` | pending |
| Composition rules | `src/kogwistar_llm_wiki/ontology/config.py` | pending |
| Rust parity | `rust/crates/kogwistar-llm-wiki-port/src/document_edit.rs`, lens port | pending |
| Tests (frozen batch above) | new + updated files listed | pending |
| Release prep (0.7.17) | `pyproject.toml`, `__init__.py`, `doc/release_0.7.17.md` | deferred to implementation |
