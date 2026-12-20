# ADR: Gremlin and GraphQL Query Facades over the Kogwistar Graph

- Status: Proposed
- Scope: cross-repo graph query exposure - `kogwistar` core graph-read substrate
  and `kogwistar-llm-wiki` product/API surface
- Related: `architecture.md`, `adr_interactive_graph_explorer.md`,
  `inter_repo_api_and_event_catalog.md`,
  `adr_gremlin_graphql_semantic_crosswalk.md`,
  `kogwistar/kogwistar/docs/ADR-022-dual-language-capability-checklist.md`,
  `kogwistar/contracts/golden/graph-traversal-v1.json`

> Revision note: an earlier draft of this ADR assumed Gremlin `out()`/`in()`
> could be served by `GraphQuery.neighbors(direction=...)`. Code inspection
> disproved that. `neighbors` honors `direction` only when the id is an **edge**
> (see `graph_query.py` docstring: `direction: "src"|"tgt"|"both" (when rid is an
> edge)`); for a **node** it returns undirected adjacency. This revision records
> the verified primitives and the resulting directional gap instead of assuming
> a mapping that does not exist.

## Context

The Kogwistar graph is already exposed to clients through channels that all
delegate to a single traversal authority:

- `GraphQuery` (`kogwistar/kogwistar/graph_query.py`) - `neighbors`, `k_hop`,
  `shortest_path`, `find_edges`, `semantic_seed_then_expand`, `adjacency_list`,
  `document_subgraph`, `path_between_labels`.
- MCP tools (`kogwistar/kogwistar/server/mcp_tools.py`) - `kg_neighbors`,
  `kg_k_hop`, `kg_shortest_path`, `kg_find_edges`, visualization and vector
  tools, gated by `read_graph` / `write_graph` capabilities.
- FastAPI HTTP routers and the Rust `kogwistar-api` MCP graph reads, sharing the
  golden traversal contract
  `kogwistar/contracts/golden/graph-traversal-v1.json` for Python/Rust parity.

Two client ecosystems are not served by this surface:

1. **Gremlin clients** - graph-analytic tools and graph-computer users that
   expect a traversal language (`out`, `in`, `both`, `repeat`, ...).
2. **GraphQL clients** - applications that want a typed, declarative subgraph
   query API.

This ADR proposes adding both as **query facades over the existing delegation
core**, without introducing a second graph store, an alternate identity model,
or a mutation protocol, and without weakening any graph invariant.

## Decision

1. Add **GraphQL** as a live, delegated query facade. Resolvers call
   `GraphQuery` / `vector_search`; they never read raw store rows.
2. Add **Gremlin-language support** as a **bounded translation subset** over the
   same delegation core (Option A), or - if full Gremlin semantics and zero
   staleness are not both required - as an **ACL-filtered snapshot export** to a
   Gremlin graph computer (Option C). A live full-TinkerPop facade (Option B) is
   explicitly rejected for these repositories.
3. `repeat ... until ... times` is supported as **retrieval-only** bounded
   iteration by reusing the existing `k_hop` layered traversal. It adds no new
   mutation path and changes no invariant.
4. **Directed `out()`/`in()` require a public directional read that does not
   exist yet.** They must be added as an explicit core `GraphQuery` capability
   (a separate core change) before a facade can expose them safely; this ADR
   does not fake them on top of undirected `neighbors`.
5. The graph-semantics authority remains core `GraphQuery` / `kogwistar-store`.
   Facades are adapters.

```mermaid
flowchart LR
    GREMLIN[Gremlin clients] --> GF[Gremlin facade bounded step translation]
    GQL[GraphQL clients] --> QF[GraphQL facade schema and resolvers]
    GF --> DC
    QF --> DC
    subgraph DC [Shared graph-read delegation core]
      ACL[ACL and lifecycle visibility filter]
      GQ[GraphQuery neighbors k_hop shortest_path find_edges]
      VS[vector_search and semantic seed]
    end
    DC --> STORE[(kogwistar-store endpoint rows events provenance)]
```

## Core semantic primitives (verified against source)

### 1. Endpoint rows - the directional primitive

`kogwistar/kogwistar/engine_core/edge_endpoint_rows.py` emits one row per edge
endpoint:

```python
for role, endpoint_ids, endpoint_type in (
    ("src", edge.source_ids or [], "node"),
    ("tgt", edge.target_ids or [], "node"),
    ("src", edge.source_edge_ids or [], "edge"),
    ("tgt", edge.target_edge_ids or [], "edge"),
):
```

Each row carries `edge_id`, `endpoint_id`, `endpoint_type` (`node` | `edge`),
`role` (`src` | `tgt`), `doc_id`, `relation`, and `causal_type`. **Direction is
encoded by `role`, and hyperedge attachment by `endpoint_type`.** This is the
atomic fact any directional traversal must build on.

### 2. Hyperedge contract

`EdgeMixin` (`engine_core/models.py`) defines an edge as a bipartite attachment:
`source_ids[]` and `target_ids[]` (node endpoints) plus `source_edge_ids[]` and
`target_edge_ids[]` (edge-to-edge reification). Per `ARD-0006-conversation.md`,
"hyperedge = bipartite attachment from full source set to one edge node to full
target set." Edges are first-class and can be endpoints of other edges
(meta-edges), ingested topo-sorted.

### 3. Traversal authority - what actually exists

Verified in `graph_query.py`:

- `neighbors(rid, direction="both", doc_id, allow_jump_edge=True)`:
  - **node id** -> incident `edge_id`s, plus (only when `allow_jump_edge`) the
    opposite node endpoints. **`direction` is ignored for nodes.**
  - **edge id** -> endpoint nodes and meta-edges; `direction` (`src`|`tgt`)
    filters the edge's endpoint rows by `role`.
- `k_hop(start_ids, k, doc_id, allow_jump_edge=False)` - visited-set layered BFS
  (undirected expansion; no-jump default).
- `shortest_path(src, dst, max_depth)` - bounded BFS, `allow_jump_edge=False`.
- `find_edges(relation, src_label_contains, tgt_label_contains, doc_id)` - edge
  search by relation and endpoint node labels.
- `semantic_seed_then_expand(_text)` - vector seed ids, then `k_hop`.
- `adjacency_list` - a per-node wrapper over undirected `neighbors`.

Node-vs-edge is decided by resolvability, not an id prefix: `_is_node(rid)` is
`bool(_read_nodes(ids=[rid]))` and `_is_edge(rid)` is
`bool(_read_edges(ids=[rid]))`.

### 4. ACL / lifecycle chokepoint

Every endpoint-row read ends in `_visible_endpoint_rows`
(`graph_query.py`), which keeps only rows whose `edge_id` resolves to a readable
Edge through the engine read subsystem. **Visibility is therefore edge
readability**, applied before any adjacency is returned. Any facade traversal
must inherit this chokepoint; it cannot be bypassed by reading endpoint rows or
store records directly.

### 5. The directional gap (verified, not assumed)

Directed `out()`/`in()` from a node is **not a public primitive**. The only
directional access in the codebase is private role-filtered endpoint-row
querying, as used by `final_summary_node_id`:

```python
self._endpoint_rows({"$and": [
    {"endpoint_id": tgt}, {"endpoint_type": "node"},
    {"role": "tgt"}, {"relation": "summarizes_document"},
]})
```

`_endpoint_rows` is private to `GraphQuery`, and the shared golden contract
`kogwistar/contracts/golden/graph-traversal-v1.json` exercises only undirected
reads (`node_to_edge_without_jump`, `edge_to_nodes`, `shortest_path`, `k_hop`,
`find_edges`) - it has no direction case. MCP `kg_neighbors` likewise calls
undirected `neighbors`. So a facade cannot honestly serve `out()`/`in()` today
without a new public, ACL-preserving directional read in core.

### 6. Rich semantics available to project

- **Lifecycle** (`TombstoneMixin`): `lifecycle_status` in {active, tombstoned},
  `redirect_to_id`.
- **Hierarchy** (`LevelAwareMixin`): `level_from_root`.
- **Provenance**: `ReferenceSession`, spans, `doc_id`, source span/locator.
- **Typed relations / ontology**: edge `relation`; `AdjudicationQuestionCode`
  (`HIERARCHY`, `CAUSAL`, ...) mapping to `hierarchical_relation` /
  `causal_relation`; node `type` in {entity, relationship, reference_pointer};
  `causal_type` metadata.
- **Facet model classes**: `acl_*`, `conversation_*`, `workflow_*`
  (run/step/checkpoint/completed/cancelled/failed/runtime_edge), `llm_*`
  extraction/flattened, `doc_node`, `pure_chroma_*`.
- **Vector / semantic**: `semantic_seed_then_expand(_text)`, `propose_vector`,
  pgvector/Chroma backends.
- **Event sourcing / CDC**: append-only canonical events and the hypergraph
  change bridge.

## Gremlin step to Kogwistar semantic mapping

Directionality is resolved through endpoint-row `role`, not a binary edge
direction, so hyperedges with multiple sources/targets map correctly. The
"availability" column is grounded in the current public surface.

| Gremlin | Kogwistar primitive | Availability | Semantic note |
|---|---|---|---|
| `both()` | `neighbors(node)` (undirected) | available | incident edges + opposite nodes when `allow_jump_edge` |
| `out()` | role-filtered endpoint rows (`role=src`) -> opposite `tgt` node endpoints | **gap** | needs public directional read; fans out over hyperedge target set |
| `in()` | role-filtered endpoint rows (`role=tgt`) -> opposite `src` node endpoints | **gap** | needs public directional read |
| `outE()` / `inE()` | `edge_id`s from the directional endpoint-row query | **gap** | depends on the directional read above |
| `bothE()` | incident `edge_id`s from `neighbors(node)` | available | edge elements, undirected |
| `outV()` / `inV()` / `bothV()` | opposite node endpoints of an edge (`neighbors(edge)`) | available | adjacent vertices from an edge |
| `hasId(x)` | id filter on endpoint/node rows | available | identity |
| `hasLabel(l)` | node `type` / edge `relation` / facet model class | available | label filter |
| `has(key, value)` | metadata filter (`relation`, `lifecycle_status`, `level_from_root`, `causal_type`) | available | property filter |
| `values(k)` / `valueMap()` / `elementMap()` | field projection of node/edge | available | projection |
| `repeat(s).times(n)` / `.until(c)` | normalized layered traversal | partial | `k_hop` backs a fixed node/edge layer pattern, not arbitrary Gremlin steps or predicates; directed iteration needs the incidence contract |
| `simplePath()` / `cycles()` | visited-set semantics in `k_hop` / `shortest_path` | available | path constraint |
| `path()` | BFS path reconstruction (`shortest_path`) | available | path |
| `dedup()` | `neighbors` already returns sets | available | dedup |
| `count()` | result cardinality | available | aggregation |
| `order().by(...).limit(n)` / `range(a,b)` | ordering + limit on the result set | available | ordering |
| edge-to-edge step | `endpoint_type=edge` rows (`source_edge_ids` / `target_edge_ids`) | partial | reified meta-edge surfaced by `neighbors(edge)`; directional edge-to-edge is part of the gap |
| `allow_jump_edge` | Kogwistar-specific traversal option | available | no Gremlin analog; expose explicitly |

**Unsupported Gremlin steps must fail closed** with an explicit error, never be
silently dropped or approximated, so a client can never receive a result that
looks complete but skipped a filter or a step.

### Directed traversal, once a public primitive exists

For an edge `E` with `source_ids=[A,B]`, `target_ids=[C]`,
`source_edge_ids=[F]`, the intended directional semantics (to be implemented as
a public ACL-preserving read, then mapped):

- `A.out()` / `B.out()` reach `E` (rows where the node is a `src` endpoint), then
  `C` (the `tgt` node endpoints). `A.in()` does not reach `E`.
- `C.in()` reaches `E`, then `A` and `B`.
- `E.outE()` / `E.bothE()` surface the meta-edge `F` via `endpoint_type=edge`
  rows, preserving the reified edge-to-edge attachment.
- ACL/lifecycle filtering is applied to every endpoint row before any of this is
  returned, so a hidden or tombstoned endpoint never appears.

## repeat ... until ... times support

`repeat(...).times(n)` may map only to a normalized, documented traversal
pattern such as `repeat(bothE().otherV()).times(n)` over the existing
`GraphQuery.k_hop(start_ids, k=n)` visited-set layers. This is
**retrieval-only** and is not general Gremlin `repeat()` support:

- It reuses the same ACL-filtered `neighbors` expansion, so no invariant changes.
- The same `k_hop` already backs the MCP `kg_k_hop` tool and the Rust
  `graph_k_hop` slice, so exposing it through Gremlin/GraphQL also surfaces a
  capability core usages already rely on.
- Current `k_hop` is undirected. A directed `repeat` would need the same public
  directional read as `out()`/`in()`; until then `repeat` maps to undirected
  expansion.
- `until(condition)` is not currently mapped to depth alone. Arbitrary user
  predicates are out of scope for the first slice and fail closed.

## GraphQL schema mapping

A thin schema whose fields delegate to the same primitives:

- Types: `Node`, `Edge`, and facet types for model classes that matter to
  consumers (e.g. `WorkflowRun`, `ConversationTurn`) projected from shared
  payloads.
- Scalar/property fields: `id`, `relation`, `sourceIds`, `targetIds`,
  `sourceEdgeIds`, `targetEdgeIds`, `lifecycleStatus`, `redirectToId`,
  `levelFromRoot`, `docId`, `metadata`.
- Traversal fields available today: `neighbors(direction, docId, allowJumpEdge)`
  (undirected node adjacency), `kHop(k, docId)`, `shortestPath(to, maxDepth)`,
  `findEdges(relation, srcLabelContains, tgtLabelContains, docId)`,
  `semanticSeedExpand(query, topK, hops)`.
- Directed `out`/`in` fields are deferred until the public directional read
  lands; the schema should not expose them as if they were backed.
- Resolvers call `GraphQuery` / `vector_search`; dataloaders batch repeated
  endpoint reads to avoid N+1.
- Mutations (if enabled later) map onto the existing append-only / CAS write
  contracts, never onto mutable updates.

## Invariant preservation

- **Single chokepoint.** Both facades read only through `GraphQuery` /
  `_visible_endpoint_rows`. Add a test/lint that fails if a facade imports raw
  store access or bypasses visibility filtering.
- **No second graph truth.** No alternate identity model, no facade-owned
  mutation protocol, no duplicate traversal logic.
- **No faked direction.** Directed reads must come from a real ACL-preserving
  core primitive, not from post-filtering undirected `neighbors` results.
- **Contract tests.** Extend
  `kogwistar/contracts/golden/graph-traversal-v1.json` (or add sibling fixtures)
  with a **direction case** and facade-level cases proving GraphQL and Gremlin
  return the same ACL-filtered, lifecycle-correct results as `GraphQuery` for the
  same graph, including hyperedge direction and edge-to-edge cases.

## Python / Rust parity

Verified against `kogwistar/rust/crates/kogwistar-store/src/sections/graph_traversal.rs`:

- Rust mirrors the Python traversal authority with `graph_neighbors_from_records_with_jump`,
  `graph_find_edges_from_records`, `graph_shortest_path_from_records`, and
  `graph_k_hop_from_records`, each carrying `PYTHON_PARITY_V1` /
  `PYTHON_PARITY_NOTE_V1` markers that name the Python counterpart and fixture.
- Shared golden fixtures: `contracts/golden/graph-traversal-v1.json`
  (`graph_traversal_matches_shared_golden_contract`),
  `contracts/golden/graph-acl-traversal-v1.json` (ACL traversal), and
  `contracts/golden/graph-neighbors-cross-kind-id-v1.json`.
- Rust adjacency filters tombstoned nodes/edges (`is_tombstoned`) and reads
  `source_ids` / `target_ids` / `source_edge_ids` / `target_edge_ids`. ACL and
  scope filtering are the caller's responsibility ("records after scope and ACL
  filtering"), mirroring Python's `_visible_endpoint_rows` chokepoint.
- **The directional gap is symmetric.** Rust `graph_neighbors_from_records_with_jump`
  has no direction parameter and matches a node when it is in `source_nodes` OR
  `target_nodes`. Because the source/target split is already present, a directed
  variant is a small, symmetric addition in both stacks (Phase 0).
- **GraphQL**: libraries exist on both sides (`strawberry`/`ariadne`;
  `async-graphql`/`juniper`); keep resolvers as thin delegation so parity is cheap.
- **Gremlin subset**: the step-translation layer is written in Python first; a
  Rust port is optional and must be scoped explicitly in the ADR-022 process.
- The directional read, when added, must land in core with a paired Python/Rust
  golden fixture so both stacks stay in parity.

## Further semantics to map (grounded in source)

The delegation core exposes more than the five golden-contract reads. Verified
mappable surfaces, each still gated on preserving invariants:

- **Ontology typed schema** (`kogwistar/kogwistar/ontology/models.py`,
  `composition.py`): `ontology_class`, `ontology_property`, `ontology_relation`
  (with `source_class_ids` / `target_class_ids`), and `ontology_edge_shape`
  descriptors; `OntologyEdgeRole` cardinality (`min_count` / `max_count`);
  `ValueKind` (`string` / `integer` / `number` / `boolean` / `timestamp` /
  `logical_ref` / `json`); `TargetKind` (`node` / `edge`). Packages compose into
  a `ComposedOntologyView` with a stable `composition_digest`. This can drive a
  validated GraphQL schema (classes -> types, relations -> typed edge fields,
  properties -> fields) and Gremlin `hasLabel` / `has` validation.
- **Document-scoped subgraph** (`document_subgraph`): doc seeds plus a `k_hop`
  neighborhood, flattened - a ready doc-scoped GraphQL/Gremlin entry point.
- **Node search** (`search_nodes`): `label_contains` / `summary_contains` /
  `type` / `doc_id` filters - maps to Gremlin `has*` and GraphQL node queries.
- **Label path** (`path_between_labels`): shortest path between label-matching
  nodes - a higher-level path query built on `shortest_path`.
- **Provenance/span fields** (`Span` in `engine_core/span_models.py`: `doc_id`, `page_number`, `start_char`/`end_char`, `excerpt`, `context_before`/`context_after`, `chunk_id`, `source_cluster_id`) as first-class GraphQL types and Gremlin projections.
- **Lifecycle/redirect and time-travel**: `redirect_to_id` as a traversal edge kind, plus the Rust `resolve_graph_node_redirect_id` / `resolve_graph_node_as_of_id` / `resolve_graph_edge_redirect_id` for reading a graph as of a revision.
- **Hierarchy**: `level_from_root` (`LevelAwareMixin`) is a metadata attribute for filtering/ordering, not a dedicated adjacency primitive; an ordered-by-level view would be facade-built.
- **Typed relations**: the `AdjudicationQuestionCode` taxonomy (`same_entity`, `contradiction`, `hierarchical_relation`, `causal_relation`, `attribute_equivalence`) plus edge `relation` / `causal_type` metadata give label/edge-type semantics.
- **Facet model classes**: workflow/conversation node-id collections (`projected_conversation_node_ids`, `candidate`/`approved_workflow_node_ids`) and per-facet graph views exist in orchestration/demos; scoped subgraph views are built by filtering by model class/scope, not a first-class `GraphQuery` method.
- **`semantic_seed_then_expand`** as a vector-anchored traversal entry point.
- **Time-travel search** (verified): `engine.search_nodes_as_of(as_of_ts)` and `search_nodes_as_of_scored` are ACL-aware node/vector searches as of a timestamp, following `redirect_to_id` (bounded by `max_redirect_hops`) using node `effective_from` / `deleted_at` visibility. The append-only log is `ChangeEvent` (`seq`, `op`, `ts_unix_ms`, `entity`, `payload`, `run_id`, `step_id`), with `replay_namespace` rebuilding state. **Gap:** as-of exists for node/vector search, not for edge/traversal reads, so a "graph as of T" traversal would need extension.

## Phased plan

1. **Phase 0 - public directional read.** Add an ACL-preserving directed
   adjacency capability to core in both stacks - `GraphQuery` in Python and `graph_neighbors_from_records_with_jump` in Rust - with a paired golden fixture. This
   unblocks honest `out()`/`in()` and directed `repeat`.
2. **Phase 1 - GraphQL facade** (live, delegated) for the primitives that exist
   today; add directed fields once Phase 0 lands.
3. **Phase 2 - Gremlin bounded subset** (Option A) over the same core, with
   fail-closed unsupported steps; or **snapshot export** (Option C) if staleness
   is acceptable.
4. **Phase 3 - parity and contract hardening**: golden fixtures for both
   facades, Python/Rust parity where in scope.

## Boundaries

- This ADR does not authorize changes to core storage behavior, identity, or
  mutation semantics. The Phase 0 directional read is a read-only core addition
  and still requires its own core ADR and release.
- A live full-TinkerPop (JVM sidecar) facade is out of scope for these
  repositories.
- No facade may drop ACL, provenance, lifecycle, or vector-search invariants to
  make a query compile or run.

## Open questions

- Should the Phase 0 directional read be a new `GraphQuery` method, or an
  extension of `neighbors` with a node-direction mode? (A new method avoids
  changing the documented edge-only `direction` semantics.)
- Which consumers drive Gremlin support: analytic clients (favor Option A
  subset) or graph-computer interop (favor Option C export)?
- Should the facades live in the core server (general graph service) or in
  llm-wiki (product/workbench API), or ship as optional packages? Note the
  directional primitive is private to `GraphQuery`, so an out-of-core facade
  depends on Phase 0.
- Is mutation exposure ever in scope, or read-only only?
