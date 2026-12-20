# ADR: Gremlin/GraphQL Semantic Crosswalk and Directed Incidence Contract

- Status: Proposed
- Date: 2026-12-20
- Scope: `kogwistar` core graph-read semantics and `kogwistar-llm-wiki` query facades
- Companion: `doc/adr_gremlin_graphql_query_facades.md`
- Verified source: `kogwistar/kogwistar/graph_query.py`,
  `kogwistar/kogwistar/engine_core/models.py`,
  `kogwistar/kogwistar/engine_core/edge_endpoint_rows.py`,
  `kogwistar/kogwistar/engine_core/subsystems/acl.py`,
  `kogwistar/kogwistar/engine_core/subsystems/read.py`,
  `kogwistar/rust/crates/kogwistar-store/src/sections/graph_traversal.rs`,
  `kogwistar/rust/crates/kogwistar-store/src/sections/graph_read_models.rs`,
  `kogwistar/rust/crates/kogwistar-store/src/sections/graph_mutations.rs`

## Purpose

The companion ADR establishes that Gremlin and GraphQL must be facades, not new
graph authorities. This ADR goes one level deeper: it records what each query
concept actually means in Kogwistar, where existing primitives are sufficient,
and where a small read-only core addition is required.

The central correction is that a Kogwistar `Edge` is not a TinkerPop binary
edge. It is a directed bipartite hyperedge with ordered endpoint sets:

- `source_ids` and `target_ids`: node endpoints.
- `source_edge_ids` and `target_edge_ids`: reified edge endpoints.
- `relation`, `causal_type`, provenance, ACL, lifecycle, and embedding metadata:
  edge attributes, not endpoint direction.

Direction is therefore a property of an endpoint attachment, not a property of
a single tail/head pair. Any compatible Gremlin or GraphQL mapping must preserve
that fact.

## Verified current semantics

### 1. Endpoint rows are the directional source of truth

`edge_endpoint_rows()` emits one deterministic row per attachment:

| Attachment | `role` | `endpoint_type` |
|---|---|---|
| `source_ids[i]` | `src` | `node` |
| `target_ids[i]` | `tgt` | `node` |
| `source_edge_ids[i]` | `src` | `edge` |
| `target_edge_ids[i]` | `tgt` | `edge` |

The row ID includes edge ID, role, endpoint type, and endpoint ID. This already
distinguishes a node and an edge that happen to carry the same string ID.

### 2. Current public traversal is not directional for nodes

`GraphQuery.neighbors(rid)` behaves differently by element kind:

- For a node, it returns incident edge IDs and, when `allow_jump_edge` is true,
  all opposite node endpoints. The `direction` argument is ignored.
- For an edge, it returns endpoint nodes and meta-edges. `direction="src"` or
  `"tgt"` filters which endpoint rows are returned, but it does not answer
  “which edges leave or enter this node?”

The Rust storage-neutral kernel has the same shape:
`graph_neighbors_from_records_with_jump()` matches a node when it appears in
`source_ids` OR `target_ids`, then optionally unions both endpoint sets. It has
no endpoint-role parameter.

Consequently, `out()`, `in()`, `outE()`, and `inE()` cannot be implemented
accurately by post-filtering `neighbors()` results.

### 3. `k_hop` is not a general Gremlin `repeat()`

`GraphQuery.k_hop()` uses a visited set and disables node-to-node jumping.
From a node frontier it discovers incident edges; when an edge enters the
frontier, its endpoint nodes and meta-edges are discovered in the next layer.
It is useful for bounded graph-distance retrieval, but it is not equivalent to an arbitrary
Gremlin `repeat(step).until(predicate).times(n)` expression:

- it does not accept a user step sequence;
- it does not evaluate an arbitrary `until` predicate;
- it emits both node and edge elements in layers;
- directed iteration needs the missing endpoint-role primitive first.

A facade may map a normalized step pattern such as
`repeat(bothE().otherV()).times(n)` onto layered traversal, but it must document
that compatibility pattern rather than claim general `repeat()` support.

### 4. ACL is endpoint-closed and recursive for edge endpoints

Python `ACLAwareReadSubsystem._edge_visible()` requires:

- the edge itself to pass ACL and grounding/span checks;
- every referenced node endpoint to resolve and be visible;
- every referenced edge endpoint to resolve and be recursively visible.

Rust `graph_records_visible_by_acl_with_index()` mirrors this with a fixed-point
pass over `source_edge_ids`/`target_edge_ids`. A directed query must consume
these already-filtered records or endpoint rows produced through the same
authority. It must not reconstruct visibility from raw endpoint rows alone.

### 5. Lifecycle and history are separate concepts

Current reads distinguish:

- active versus tombstoned records;
- `redirect_to_id` resolution;
- `effective_from` and `deleted_at` historical visibility;
- append-only `ChangeEvent` history and namespace replay.

Python and Rust already provide historical node/vector resolution, including
bounded redirect chains. They do not provide historical edge/traversal reads.
`as_of` must therefore be an explicit graph-view argument, never an invented
Gremlin `until()` predicate.

### 6. Ontology is validation metadata, not graph authority

`ComposedOntologyView`, class/relation/edge-shape descriptors, role cardinality,
`ValueKind`, and `TargetKind` can validate a query schema and projected results.
They do not grant access, mutate graph state, or replace the core graph model.
A facade may use them for typed GraphQL generation and fail-closed validation,
but an unsupported or missing ontology package must not silently weaken a query.

### 7. Vector retrieval has its own invariants

`semantic_seed_then_expand()` obtains vector seeds, then applies bounded `k_hop`.
`query_nodes()` and `query_edges()` normalize embeddings, apply active-lifecycle
filters, reconstruct typed models, and preserve backend ordering. Historical
search resolves redirects while preserving source scores. Rust exposes the
equivalent projection-vector query and historical node resolution.

A query facade must preserve:

- embedding profile and dimension compatibility;
- metric/distance-kind conversion;
- active-only versus explicit historical mode;
- caller-owned ACL filtering;
- deterministic ranking and bounded result size.

## Gremlin compatibility classification

| Gremlin concept | Kogwistar meaning | Current support | Required treatment |
|---|---|---|---|
| `outE()` on vertex | Edges where the node is a `src` node endpoint | Gap | Add directed incidence read |
| `inE()` on vertex | Edges where the node is a `tgt` node endpoint | Gap | Add directed incidence read |
| `bothE()` on vertex | Union of `outE()` and `inE()` | Undirected `neighbors()` edges | Map after union; preserve edge kind |
| `out()` on vertex | Target node endpoints of `outE()` | Gap | Derive from directed incidence, not undirected neighbors |
| `in()` on vertex | Source node endpoints of `inE()` | Gap | Derive from directed incidence |
| `both()` on vertex | Source and target node endpoints of incident edges | Available with jump semantics | Document difference from current edge-inclusive result |
| `outV()` on edge | Visible `source_ids` node endpoints | Available through edge endpoint rows | Map explicitly as a set |
| `inV()` on edge | Visible `target_ids` node endpoints | Available through edge endpoint rows | Map explicitly as a set |
| `bothV()` on edge | Union of source and target node endpoints | Available through edge endpoint rows | Map explicitly as a set |
| `otherV()` on edge | All visible node endpoints of the edge | Available | For a hyperedge this is a set, not one vertex |
| `outE()`/`inE()` on an edge | No exact TinkerPop equivalent | Not applicable | Expose Kogwistar-specific `sourceEdges()`/`targetEdges()` instead of faking standard semantics |
| edge-to-edge traversal | `source_edge_ids`/`target_edge_ids` attachments | Partial, undirected | Extend directed incidence with `endpoint_type=edge` |
| `repeat(pattern).times(n)` | Bounded repeated traversal over the same authority | Partial for normalized patterns | Translate only supported step sequences |
| `until(predicate)` | Arbitrary loop condition | Gap | Fail closed; do not map to depth alone |
| `emit()` | Intermediate-result emission | Gap | Defer until step IR exists |
| `simplePath()` / `cycles()` | Visited/path constraints | Partial via shortest-path BFS | Expose only with path-aware traversal |
| `path()` | Reconstructed bounded path | Available for shortest path | Do not imply arbitrary Gremlin path tracing |
| `has*()` / `hasLabel()` / `hasId()` | Payload/metadata/identity filters | Available through typed reads | Validate against ontology when present |
| `values()` / `valueMap()` / `elementMap()` | Field projection | Available | Preserve element kind and provenance fields |
| `count()` / `dedup()` / `order()` / `limit()` / `range()` | Result shaping | Available | Apply after authorization and lifecycle filtering |
| vector seed step | Semantic seed then expansion | Available | Keep as explicit Kogwistar extension |
| `asOf(time)` | Historical graph view | Node/vector only | Add only after edge/event history contract exists |

Unsupported steps must return an explicit unsupported-operation error. They must
not be dropped, silently approximated, or translated into an unrelated core call.

## Proposed directed incidence contract

Add one read-only core capability, not a query language inside the store:

```text
GraphEndpointDirection = Out | In | Both
GraphEndpointKindFilter = Node | Edge | Both

GraphIncidenceQuery:
  start_id: string
  direction: GraphEndpointDirection
  incident_endpoint_kind: GraphEndpointKindFilter
  adjacent_endpoint_kind: GraphEndpointKindFilter
  doc_id?: string
  limit: positive integer

GraphIncidence:
  edge_ids: ordered set of visible edge IDs
  node_ids: ordered set of visible node IDs
  edge_endpoint_ids: ordered set of visible meta-edge IDs
```

For a node start:

- `Out` selects incident edges where the start is in `source_ids`.
- `In` selects incident edges where the start is in `target_ids`.
- `Both` selects their union.
- `edge_ids` contains the selected incident edge IDs.
- `node_ids` contains visible adjacent node endpoints on the requested side.
- `edge_endpoint_ids` contains visible adjacent edge endpoints on that side.

For an edge start:

- `Out` selects `target_ids` and `target_edge_ids`.
- `In` selects `source_ids` and `source_edge_ids`.
- `Both` selects all four endpoint sets, partitioned by element kind.

The Python implementation should be a public `GraphQuery.endpoint_incidence()`
method built on the existing endpoint-row authority. The Rust implementation
should be a storage-neutral `graph_endpoint_incidence_from_records()` kernel
over already scope- and ACL-filtered records. Existing
`graph_neighbors_from_records_with_jump()` remains unchanged for compatibility.

PostgreSQL’s existing `GraphIncidentEdgeRead` can gain an optional endpoint
role with `Both` as the compatibility default. Its current unfiltered behavior
must remain byte-compatible. SQLite/Chroma/in-memory paths must either implement
the same capability from canonical edge payloads or fail closed; they must not
invent a different direction rule.

### Self-attachment behavior

The current `EdgeMixin` does not prohibit the same ID from appearing as a source
and target. A compatible directed read must not erase a valid self-attachment
merely because its endpoint ID equals the start ID. Existing undirected
`neighbors()` already collapses that case; this is a documented compatibility
difference, not permission to change the undirected method in place.

## GraphQL mapping

Expose a typed element union rather than collapsing nodes and edges into one
`id: String` type:

```graphql
union GraphElement = GraphNode | GraphEdge

type GraphQuery {
  node(id: ID!, asOf: String): GraphNode
  edge(id: ID!, asOf: String): GraphEdge
  incidence(
    id: ID!,
    direction: EndpointDirection!,
    incidentKind: EndpointKind,
    adjacentKind: EndpointKind,
    docId: String,
    limit: Int!
  ): GraphIncidence!
  semanticSeedExpand(query: String!, topK: Int!, hops: Int!): SemanticSeedResult!
}
```

`GraphNode` and `GraphEdge` should expose only fields backed by the canonical
payloads: identity, relation, endpoint sets, provenance references, lifecycle,
redirect state, ontology metadata where available, and bounded projection
properties. Resolvers must delegate to the same core reads used by MCP/HTTP.

Do not expose `out`/`in` GraphQL fields until the directed incidence contract
exists. Do not use GraphQL aliases to simulate direction over undirected data.

## Bounded Gremlin subset

The first compatible subset should support only:

- `hasId`, `hasLabel`, and allowlisted `has` property filters;
- `out`, `in`, `both`, `outE`, `inE`, and `bothE` on graph nodes;
- `outV`, `inV`, `bothV`, and `otherV` on graph edges;
- Kogwistar-specific `sourceEdges` and `targetEdges` for reified edge endpoints;
- `values`, `valueMap`, `elementMap`, `count`, `dedup`, `order`, `limit`, and
  `range`;
- a fixed, documented `repeat(bothE().otherV()).times(n)` pattern;
- `shortestPath` and `path` through the existing bounded path primitive.

The following must fail closed until their semantics are implemented and tested:

- arbitrary `repeat` step graphs;
- arbitrary `until` predicates;
- `emit`;
- graph mutations;
- TinkerPop computer integration;
- historical graph traversal;
- unsupported vector or ontology operators.

## Provenance, events, and external views

Provenance is not a traversal replacement. Existing span and source references
must remain intact when a facade projects a result. The provenance resolver’s
internal/external view boundary is authoritative:

- internal resolution may retain direct references when policy allows;
- external projection must apply redaction and unresolved-source rules;
- `node_id://` references remain internal references, not forced external URLs;
- derived and summarized wisdom must retain their derivation lineage rather than
  being flattened into a bare source string.

`ChangeEvent` and CDC replay can expose graph history, but they are not yet an
edge-level as-of query authority. A historical facade must state whether it uses
node/vector historical resolution or a future event-materialized graph view.

## Additional mapped semantics

The following source-backed concepts should be projected by the facades without
being reimplemented locally:

- **Storage scope is not graph semantics.** Rust `GraphScope` carries
  namespace, workspace, and graph space as storage coordinates. The product
  facade must derive them from authenticated workspace context and
  `WorkspaceNamespaces`; a Gremlin or GraphQL client must not choose an arbitrary
  namespace to widen visibility.
- **Document-scoped retrieval.** `nodes_in_doc`, `edges_in_doc`, and
  `document_subgraph` already combine document seeds with bounded layered
  traversal. They are natural GraphQL document fields and a bounded Gremlin
  entry point, subject to the same ACL and lifecycle rules.
- **Directed summary anchors already exist internally.**
  `final_summary_node_id()` uses endpoint rows with `role=tgt`,
  `relation=summarizes_document`, then reads the `role=src` endpoint. This is
  private evidence that endpoint-role retrieval is already part of core
  semantics; the proposed public incidence read exposes that same authority
  rather than inventing a new direction model.
- **Batched adjacency.** `adjacency_list()` is a bounded batch over the existing
  undirected neighbor primitive. It should remain a compatibility projection,
  not a second traversal algorithm.
- **Search and label paths.** `search_nodes()`, `find_edges()`, and
  `path_between_labels()` map to filtered collection queries and bounded path
  queries. They must not be represented as arbitrary Gremlin predicates unless
  the facade implements and tests the exact predicate semantics.
- **Edge vectors.** `query_edges()` is distinct from node vector search and
  preserves edge reconstruction, active-lifecycle filtering, and backend result
  shape. A semantic edge search field must not silently reuse node-only results.
- **Historical node/vector reads.** `search_nodes_as_of()` and
  `search_nodes_as_of_scored()` resolve redirects with bounded hops and preserve
  source scores. They are not edge/traversal history and must be labelled as node
  views in the facade schema.
- **Canonical event history.** `ChangeEvent` records ordered node/edge/document
  upsert and removal operations with optional run and step provenance. It can
  support audit and eventual materialization, but not a synchronous general
  as-of traversal until that contract is defined.
- **Ontology validation.** Composed ontology descriptors can type GraphQL fields
  and validate Gremlin `has`/`hasLabel` requests. Missing or incompatible
  ontology metadata must not become an implicit permission to ignore filters.
- **Logical references.** `LogicalRef` preserves target namespace, kind, and ID
  across graph-space projections. Facades should expose it as structured
  reference metadata rather than flattening it into a URL or display label.
- **Adjudication taxonomy.** `AdjudicationQuestionCode` distinguishes same-entity,
  contradiction, hierarchy, causal, and attribute-equivalence questions. These
  are relation-interpretation metadata, not endpoint direction.
- **Stable identity fields.** `domain_id`, `canonical_entity_id`,
  `level_from_root`, document ID, and graph space are projection/filter fields.
  They must not replace canonical entity ID or element kind.
- **Product source visibility.** LLM-wiki `GraphSpaceQueryService` applies
  parse-view active-source filtering before returning source nodes. A query
  facade must compose with that product rule; core graph visibility alone is not
  sufficient for Workbench source reads.
- **Bounded semantic lens.** `SemanticLensService` is a disposable presentation
  projection over graph-space reads, vector results, anchors, bounded edge and
  hyperedge retention, and selection explanations. It is not graph truth. Expose
  it as a separate lens query, not as a Gremlin/GraphQL traversal that silently
  discards budgets, completeness, watermark, or evidence-status semantics.


## Existing entry points to preserve

The facades should adapt these existing authorities rather than create parallel
query paths:

- Python `GraphQuery`: `neighbors`, `k_hop`, `shortest_path`, `find_edges`,
  `semantic_seed_then_expand`, document helpers, search helpers, and adjacency.
- Python MCP: `kg_neighbors`, `kg_k_hop`, `kg_shortest_path`,
  `kg_find_edges`, `kg_semantic_seed_then_expand_text`, and
  `wisdom.semantic_seed_then_expand`, all behind the existing graph-read
  capability checks.
- Rust storage kernels: `graph_neighbors_from_records_with_jump`,
  `graph_find_edges_from_records`, `graph_shortest_path_from_records`,
  `graph_k_hop_from_records`, ACL projection helpers, and vector-query helpers.
- Rust API routes: `/internal/graph/neighbors`, `/k-hop`,
  `/shortest-path`, `/find-edges`, `/vector-query`,
  `/semantic-seed-expand`, and the corresponding MCP effect adapters.
- LLM-wiki product services: `GraphSpaceQueryService` for workspace/graph-space
  node reads and `SemanticLensService` for bounded, explainable exploration.

Gremlin and GraphQL resolvers must call these seams. Adding a facade-local graph
algorithm would create a second authority and make Python/Rust parity impossible
to prove.

## Implementation slices

1. **SQ-01: frozen directed-incidence fixtures.** Add one shared Python/Rust
   fixture covering hyperedge direction, node/edge endpoint kinds, cross-kind
   identical IDs, self-attachment, ACL closure, tombstones, and document scope.
2. **SQ-02: Python public read.** Add `GraphQuery.endpoint_incidence()` over
   existing endpoint rows and ACL-aware edge reads. Keep `neighbors()` unchanged.
3. **SQ-03: Rust storage-neutral kernel.** Add
   `graph_endpoint_incidence_from_records()` and tests against the same fixture.
4. **SQ-04: store adapters.** Extend canonical incident-edge reads with optional
   role filtering where a backend can preserve the invariant; fail closed elsewhere.
5. **SQ-05: product scope adapter.** Derive workspace, namespace, graph space,
   and source-parse visibility from authenticated application context before
   calling core reads.
6. **SQ-06: GraphQL facade.** Add the typed union and incidence fields using
   only the new core read and existing vector/search primitives.
7. **SQ-07: Gremlin bounded subset.** Add a parser/translator with fail-closed
   unsupported steps and golden response parity against GraphQL/core reads.
8. **SQ-08: parity hardening.** Extend shared contract tests, MCP/HTTP adapters,
   and documentation with exact selector and backend evidence.

Each slice must be committed separately after its focused unit tests and the
smallest relevant integration batch pass.

## Test gates

The existing graph-traversal golden contract proves undirected node/edge behavior
only. New gates must prove:

- `outE/inE/bothE` partition endpoint rows by `role` without changing edge IDs;
- `out/in/both` return only visible adjacent node endpoints;
- edge-to-edge incidence preserves `endpoint_type=edge`;
- node and edge IDs that collide remain distinct elements;
- a hidden or tombstoned endpoint cannot be disclosed through direction;
- recursive edge-endpoint ACL closure still applies;
- PostgreSQL role-filtered incident reads match Python endpoint rows;
- a client cannot select another workspace, namespace, or graph space;
- source reads still pass LLM-wiki active parse-view filtering;
- `final_summary_node`, document subgraph, and adjacency behavior remain unchanged;
- unsupported Gremlin steps fail before any backend query;
- GraphQL and Gremlin return the same authorized result for one fixture;
- undirected `neighbors`, `k_hop`, shortest path, and vector seeds remain unchanged.

Do not mark a slice complete from compilation or `--no-run` evidence. Record the
actual target, command, test selector, and executed result.

## Boundaries

- No new graph store, identity model, mutation path, or traversal authority.
- No TypeScript or façade-local reimplementation of graph semantics.
- No weakening of ACL, provenance, lifecycle, event, or vector invariants.
- No claim of full TinkerPop compatibility from a bounded subset.
- No historical traversal claim until edge/event as-of semantics exist.

## Open decisions

- Whether the first Gremlin delivery is a live translator, a snapshot export, or
  both behind separate capability flags.
- Whether ontology validation is required for a typed facade or only advisory.
- Whether edge-level as-of traversal should materialize from canonical events or
  extend projection snapshots with explicit historical identifiers.
- Whether product Workbench should expose the Gremlin subset directly or keep it
  as an external client compatibility layer.

