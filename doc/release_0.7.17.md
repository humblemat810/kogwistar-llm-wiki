# LLM-Wiki 0.7.17

## Release Status

- Release tag: `v0.7.17`
- Version: `0.7.17`
- Release type: minor
- Kogwistar floor: `0.8.11`
- KG Doc Parser range: `0.2.31` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Changes since 0.7.16

### Cross-namespace document_edit apply (ADR D1)

- `resolve_document_edit_endpoints` unions active node ids across the
  ontology-declared graph spaces (default `source`/`base_kg`/`curated_kg`)
  with an owner namespace per id and a missing list; an RBAC
  `authorized_namespaces` filter narrows resolution without widening write
  scope.
- `apply_document_edit` resolves pending `maintenance_first` source pages
  cross-namespace while writing the `document_group` node and N-ary
  `member_of_document` edge into `curated_kg` (append-only; raw pages stay
  untouched). Nodes and edges stamp `graph_space` metadata so curated-space
  readers surface them.

### N-ary grouping and multi-endpoint patch operations (ADR D2/D3)

- `group_pages` emits one `document_group` node plus one N-ary
  `member_of_document` edge (many page sources → one group target) and
  ordered `next_page` edges from the page-number map.
- `MaintenancePatchOperation` accepts `from_node_ids`/`to_node_ids` list
  forms; mixing scalar and list on one side, empty lists, and blank ids are
  rejected. Validators check every endpoint against active-or-created nodes
  with per-endpoint `(missing: <id>)` diagnostics.

### Semantic-lens implied hyperedges (ADR D4)

- `SemanticLensRequest.coalesce_binary_edges` (default on) coalesces visible
  binary edges sharing `(graph_space, namespace, relation, target_id)` into
  deterministic `lens:implied:*` hyperedge entries within the lens budget.

### Configurable ontology endpoint resolution (ADR D5)

- The bundled `page_document_assembler.json` ships `endpoint_resolution`
  and `max_source_endpoints`/`max_target_endpoints` cardinality bounds.
- `compose_ontology_packages` merges identical endpoint-resolution blocks,
  rejects conflicts with `ontology_composition_conflict:endpoint_resolution`,
  and splits edge-shape conflicts into
  `edge_cardinality_conflict:<relation>` (same roles, differing bounds) vs
  `ontology_composition_conflict:edge_shape:<relation>` (role conflicts).
- Cardinality violations fail closed with
  `edge_cardinality_violation:<relation>:<side>`.

### Rust parity (ADR D6)

- All of the above is mirrored in the Rust port
  (`document_edit.rs`, `maintenance_patches.rs`,
  `maintenance_patch_validation.rs`, `lens_projection.rs`,
  `semantic_lens.rs`) with byte-identical digest rendering and frozen
  cross-language conflict codes.

## Verification

- Frozen Python batch (cross-namespace, hyperedge, ontology-config, smoke):
  35 passed.
- Frozen Rust batch (`cross_namespace_document_edit.rs`): 6 passed;
  full `cargo test -p kogwistar-llm-wiki-port`: 105 binaries, 0 failures.
- `scripts/verify_release_version.py --tag v0.7.17` passes.
