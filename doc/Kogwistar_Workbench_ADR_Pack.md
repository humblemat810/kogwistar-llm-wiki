KOGWISTAR WORKBENCH
# Architecture Decision Record Pack
High-scale graph exploration · raw inspection · CR editing · optional LLM-Wiki workflows

Proposed baseline · 4 December 2026

# How to use this pack
This pack is intended to be handed to an implementation worker. It distinguishes repository facts observed during the compatibility review from proposed architecture. It is not permission to invent Core mutation semantics: the worker must inspect the actual Core CR, ACL and event contracts before implementing.
## Decision summary
One Kogwistar Workbench frontend and application contract, with Core-only and Core + LLM-Wiki profiles.
Refactor the current WorkbenchApi so Core graph access does not require IngestPipeline.
Keep graph truth, CR lifecycle, ACL, provenance and event semantics in Kogwistar Core.
Replace full-candidate materialisation with server-bounded viewport/page queries before claiming high-scale support.
Keep rendering, data loading, search and LLM interpretation on independent asynchronous lanes.
Support raw inspection and direct CR editing without requiring LLM-Wiki; expose LLM-Wiki workflows as optional capabilities.
Treat all browser graph data and semantic lenses as disposable, authorized projections.
# Compatibility audit
| Area | Observed repository state | ADR consequence |
| --- | --- | --- |
| Kogwistar Core | Graph/hypergraph substrate; event/projection, provenance, ACL/namespace and replay concepts. | Core remains canonical authority; Workbench is a client/projection. |
| LLM-Wiki Workbench | Python WorkbenchApi, semantic lens, HTTP transport, frontend, investigation history and proposal confirmation. | Extend existing package; do not create duplicate workbench. |
| Core-only mode | Current WorkbenchApi constructor takes IngestPipeline. | Introduce Core read/mutation ports and optional workflow provider. |
| High-scale reads | GraphSpaceQueryService materialises up to 10,000 nodes before lens trimming. | P0: bounded storage/index query, cursor and viewport contract. |
| Hyperedges | Lens preserves hyperedges; verification checklist says hyperedge proposals remain incomplete. | Keep first-class; implement explicit hyperedge mutation contract. |
| Edge-to-edge relationships | Product design must allow a relationship endpoint to refer to another relationship or hyperedge when Core permits it. | Preserve endpoint kind and role; do not flatten edge-to-edge constructs into node-only pairs. |
| CR safety | Lens/watermark/revision checks and append-only confirmation path exist. | Extend to direct CR and all lifecycle operations; revalidate at commit. |

# ADR-WB-000 — Executive decision and compatibility audit
**Status:** Proposed
**Decision scope:** Product boundary, repository compatibility, implementation priority
## Context
The target is not a small graph admin page. It is an interactive graph exploration environment for graph populations far larger than the browser working set. Users drag and zoom continuously; the browser loads and unloads graph regions, updates search, and asks an LLM to interpret the current investigative context. Users must also inspect raw Core records and choose between direct CR operations and LLM-Wiki-assisted changes.
## Decision
Build **Kogwistar Workbench** as a reusable browser client and application contract with two deployment profiles:
1. **Core-only:** graph viewing, search, raw inspection, CR history and authorized direct CR operations.
2. **Core + LLM-Wiki:** all Core-only features plus ingestion, extraction, interpretation, validation, promotion and maintenance workflows.
LLM-Wiki is an optional capability provider, not a prerequisite for viewing and not a second source of graph truth.
## Compatibility assessment
| Concern | Core compatibility | LLM-Wiki compatibility | Required action |
| --- | --- | --- | --- |
| Graph/hypergraph | Native substrate | Existing lens already preserves hyperedges | Keep hyperedges first-class end-to-end |
| Authoritative history | Event/projection model documented | Existing watermark and append-only proposal path | Make watermark semantics explicit in read contract |
| CR lifecycle | Existing read adapter invokes redirect/tombstone-aware Core reads | Lens has `include_tombstones`; query helper has redirect/tombstone resolution | Preserve identity and lifecycle fields in every projection |
| Workspace / ACL | Namespace and visibility contracts documented | Workbench already scopes lens reads and authorization | Re-authorize every request and stream |
| Core-only Workbench | Supported conceptually by Core read surface | Current Python `WorkbenchApi` requires `IngestPipeline` | Introduce Core read/mutation ports; remove mandatory pipeline dependency |
| LLM workflow | Not a Core responsibility | Existing Codex/cockpit proposal flow | Keep as optional provider |
| Large-scale read | Core projection docs require bounded API surfaces | Current query helper loads up to 10k nodes into memory before display trimming | P0: replace with server-side bounded query/page/region contract |
| Hyperedge editing | Core should own mutation semantics | Existing checklist marks first-class hyperedge proposal incomplete | Define explicit hyperedge CR schema and tests |
| Frontend | Independent client is viable | Existing frontend and Vite transport exist | Evolve rather than replace |

## Critical implementation gap
max_nodes=40, max_edges=80, and max_hyperedges=12 bound the semantic lens response. They do **not** prove the backend query is bounded. The current graph-space query path reads up to 10,000 nodes into a list, then scores/traverses and trims. That must not become the basis for high-scale viewport browsing.
## Consequences
Preserve the current semantic lens as one query mode, not the universal graph transport.
Keep current proposal validation/confirmation as the starting point for LLM-Wiki edits.
Refactor the Workbench application boundary before shipping Core-only mode.
Treat high-scale read pagination and event synchronization as foundational, not later optimisation.
Maintain compatibility tests against both repositories.
## Visual references
The original image pack was not retained as source files. These Mermaid references restore the required architecture context in a diffable format.

### UI mockups

![Core-only graph explorer](assets/workbench/01-workbench-graph-explorer.svg)

![Raw inspector and direct change request](assets/workbench/02-workbench-raw-inspector-cr.svg)

![LLM-Wiki assisted change](assets/workbench/03-workbench-llm-assisted-cr.svg)

![Deployment profiles](assets/workbench/04-workbench-capability-profiles.svg)

### Original DOCX visual references

![Extracted DOCX image contact sheet](assets/workbench/all-images-contact-sheet.jpg)

![Graph exploration workspace visual target](assets/workbench/workbench-ui-visual-target.png)

### Deployment topology

```mermaid
flowchart LR
    browser[Workbench browser]
    api[Workbench application contract]
    read[CoreGraphReadPort]
    mutate[CoreCrMutationPort]
    core[(Kogwistar Core)]
    workflow[KnowledgeWorkflowPort]
    llm[(LLM-Wiki optional)]

    browser --> api
    api --> read
    api --> mutate
    api -.-> workflow
    workflow --> llm
    read --> core
    mutate --> core
```

### Viewport loading pipeline

```mermaid
sequenceDiagram
    participant Browser
    participant Worker as Data worker
    participant API as Workbench API
    participant Core as Core bounded query

    Browser->>Worker: viewport + selection change
    Worker->>API: prioritized RegionQuery
    API->>Core: authorize + bounded filters
    Core-->>API: RegionPage + opaque cursor + watermark
    API-->>Worker: authorized projection
    Worker-->>Browser: incremental cache update
    Note over Browser,Worker: stale generation, missing continuation and expired cursors are discarded
```

### CR lifecycle

```mermaid
flowchart TD
    direct[Direct expert edit]
    assisted[LLM-Wiki proposal]
    preview[Typed preview + expected revisions + evidence]
    validate[Authorize + validate + concurrency check]
    commit[Atomic Core CR commit]
    receipt[Append-only receipt]
    project[Event projection and Workbench refresh]
    reject[Reject stale / unauthorized / invalid command]

    direct --> preview
    assisted --> preview
    preview --> validate
    validate --> commit
    validate --> reject
    commit --> receipt
    receipt --> project
```

### Independent browser lanes

```mermaid
flowchart LR
    interaction[Interaction and GPU render lane]
    data[Viewport data worker lane]
    search[Search lane]
    llm[Async interpretation lane]
    events[Event synchronization lane]

    interaction -->|requests| data
    data -->|bounded pages| interaction
    search -->|results| interaction
    llm -.->|grounded interpretation| interaction
    events -->|watermarked deltas| data
```

### Event and cache synchronization

```mermaid
flowchart TD
    stream[Authorized event stream]
    check{Continuity + ACL + schema valid?}
    apply[Apply bounded delta]
    invalidate[Mark affected region stale]
    resnapshot[Request authorized bounded snapshot]
    cache[Disposable browser projection]

    stream --> check
    check -->|yes| apply
    check -->|no| invalidate
    invalidate --> resnapshot
    apply --> cache
    resnapshot --> cache
```

### Implementation dependency order

```mermaid
flowchart LR
    phase0[Phase 0 ports + conformance]
    phase1[Phase 1 bounded read contract]
    phase2[Phase 2 browser data runtime]
    phase3[Phase 3 renderer]
    phase4[Phase 4 search + optional LLM]
    phase5[Phase 5 mutation + workflows]

    phase0 --> phase1 --> phase2 --> phase3 --> phase4 --> phase5
```

# ADR-WB-001 — Product boundary and deployment profiles
**Status:** Proposed
**Decision:** One Workbench product, optional capability providers
## Context
The browser must be useful against a Core-hosted graph even when LLM-Wiki is absent. LLM-Wiki should enrich the Workbench with workflows without owning the visualisation runtime or redefining graph semantics.
## Decision
The browser is **Kogwistar Workbench**. It is a client of a stable Workbench application contract. The application contract depends on Core ports; LLM-Wiki supplies optional workflow capabilities.
### Deployment profiles
Profile A — Core-only
Core graph read adapter
Core search adapter
raw entity / relationship / event inspection
CR history and lifecycle views
direct CR mutation commands, only where authorized
no dependency on `IngestPipeline`, parser, extractor or LLM runtime
Profile B — Core + LLM-Wiki
all Profile A features
semantic lens and investigation history
LLM interpretation and assisted search
ingestion and extraction
validation, proposal, confirmation and promotion
maintenance and projection orchestration
### Dependency inversion
The existing WorkbenchApi(pipeline: IngestPipeline, ...) shape is not sufficient as the sole constructor for Core-only mode. Introduce ports such as:
class CoreGraphReadPort(Protocol):    def capabilities(self, scope: ReadScope) -> GraphReadCapabilities: ...    def get_entity(self, ref: EntityRef, scope: ReadScope) -> EntityInspection: ...    def query_region(self, request: RegionQuery) -> RegionPage: ...    def search(self, request: GraphSearchRequest) -> SearchPage: ...    def get_events(self, request: EventPageRequest) -> EventPage: ...class CoreCrMutationPort(Protocol):    def validate(self, command: CrCommand, context: MutationContext) -> Validation: ...    def commit(self, command: CrCommand, context: MutationContext) -> CommitReceipt: ...class KnowledgeWorkflowPort(Protocol):    def interpret(self, request: InterpretationRequest) -> AsyncJob: ...    def propose(self, request: KnowledgeProposalRequest) -> Proposal: ...    def validate_proposal(self, proposal: ProposalRef) -> Validation: ...    def confirm(self, proposal: ProposalRef, confirmation: Confirmation) -> CommitReceipt: ...
The names are proposed; adapt to Core's existing command protocols. Do not introduce a second CR command language if Core already has one.
WorkbenchApi should be constructed from a Core adapter plus optional workflow provider(s). LLM-Wiki may keep a convenience factory that builds these adapters from its existing IngestPipeline and engines.
## Capability discovery
At session start, the server returns a versioned capability descriptor. Example:
{  "schema": "kogwistar.workbench-capabilities/v1",  "core": {    "browse": true,    "search": true,    "raw_inspection": true,    "cr_history": true,    "direct_cr": true  },  "extensions": {    "llm_interpretation": false,    "ingestion": false,    "extraction": false,    "proposal_workflows": false,    "maintenance": false  }}
Capability discovery is descriptive only. It is not authorization. Every operation and every streamed item must still be authorized against the active principal, workspace, namespace and resource.
## Consequences
The frontend is shared across deployment profiles.
Missing LLM-Wiki capabilities disable only those controls; browsing remains functional.
LLM-Wiki cannot become the authority for Core lifecycle semantics.
The frontend must tolerate capability negotiation and schema evolution.
Other future workflow providers can be added without forking the graph viewer.

# ADR-WB-002 — Core graph read, raw inspection and lifecycle contract
**Status:** Proposed
**Decision:** Core-defined read semantics; lifecycle-aware projections
## Context
The browser needs to view canonical graph objects, relationships, hyperedges, source evidence, revisions, provenance and lifecycle history. It must not flatten hypergraphs into pairwise edges or confuse a semantic summary with the underlying record.
## Decision
Define a Core-facing read contract with distinct operations:
1. get_entity(ref, view=...)
2. get_relationship(ref, view=...)
3. get_hyperedge(ref, view=...)
4. query_region(region, detail, cursor, budget)
5. expand_entity(ref, expansion_policy, cursor, budget)
6. search(query, filters, cursor, budget)
7. get_lifecycle(ref, include_events, cursor)
8. get_event_page(scope, cursor, watermark)
These are conceptual operations, not mandatory route names. Each operation must return a bounded page and a continuation cursor where applicable.
## Required entity identity model
The read model must distinguish:
**Stable entity identity:** logical object identity.
**Revision identity:** exact immutable revision/version.
**Lifecycle state:** active, superseded, tombstoned, redirected or another Core-defined state.
**Redirect relationship:** explicit pointer/relationship; not silent ID rewriting.
**Replacement lineage:** predecessor/successor; may be one-to-many or many-to-one.
**Provenance:** source records, source spans, producing events and actors where visible.
**ACL/visibility context:** authorization outcome and scope; never rely on frontend filtering.
Do not infer a fixed lifecycle enum if Core uses a richer model. Preserve Core's exact operation and status fields.
## Read modes
Expose explicit choices rather than one ambiguous resolve=true flag:
`active_view`: current active projection.
`preserve_identity`: return the requested identity and its own state.
`resolve_redirect`: follow redirects under Core-defined rules while preserving the original reference in the response.
`include_tombstones`: include tombstoned records for audit/inspection.
`history`: include revisions and lifecycle events.
`lineage`: return replacement/split/merge relationships.
`raw`: return the authorized canonical payload shape without semantic reinterpretation.
A response that resolves a redirect must include both requested_ref and resolved_ref, plus the resolution path or explanation where allowed.
## Hypergraph invariant
A hyperedge is a first-class relationship object with its own identity, revision, metadata, provenance and endpoint participation roles. Rendering MAY show a hub glyph, but the API and cache MUST preserve the hyperedge object and all participant roles. Do not convert a multi-participant hyperedge into a clique of binary edges.

An endpoint MAY be another relationship or hyperedge when the Core graph schema permits it. For such edge-to-edge constructs, the read contract must expose:

- endpoint object kind: node, relationship, hyperedge, or another Core-defined kind
- endpoint stable ID, revision, lifecycle state and participation role
- whether the construct is a direct graph edge, meta-edge, annotation or provenance-bearing relationship
- the expected relationship revisions affected by a mutation

The Workbench MUST NOT infer that an edge-to-edge construct is an edge between adjacent nodes, nor silently detach it when either endpoint is redirected or tombstoned.
## Raw inspection
The raw inspector must be read-only and ACL-scoped. It should support:
canonical entity payload
revision comparison
raw relationship/hyperedge payload
provenance and source spans
lifecycle event history
redirect target and lineage
projection metadata and source watermark
Do not expose raw database rows, storage paths, secret-bearing metadata or embeddings by default. Sensitive fields must be omitted or separately authorized. Embeddings should be requested only when a specific tool operation needs them.
## Compatibility observations
The current LLM-Wiki adapter already calls Core read operations with resolve_mode values and uses search_nodes_as_of / scored variants with follow_redirects. The existing semantic lens includes an include_tombstones option and entity revision metadata. This is a useful bridge, but it does not yet constitute a complete raw/event/lineage API.
## Acceptance criteria
Tests prove stable identity survives redirect resolution.
Tests prove tombstones remain inspectable and are not treated as deletion.
Tests prove replacement and split/merge lineage are not flattened to a single redirect.
Tests prove hyperedge participants and roles round-trip unchanged.
Tests prove edge-to-edge endpoint kinds, roles and revisions round-trip unchanged when Core supports them.
Tests prove raw inspection is read-only.
Tests prove ACL is applied before query, expansion, event streaming and cache population.

# ADR-WB-003 — Viewport data plane, dynamic loading and bounded queries
**Status:** Proposed
**Priority:** P0
**Decision:** Viewport-driven, server-bounded, incremental graph loading
## Context
The underlying graph may contain millions or hundreds of millions of entities. The browser must keep a bounded working set. A drag operation must not wait for network or query completion.
## Decision
The browser maintains a local working set around the camera, selection and semantic context. It never downloads the whole graph for ordinary navigation.
### Working-set tiers
**L0 visible:** nodes/edges in viewport, selected and pinned entities. Highest retention priority.
**L1 adjacent:** nearby regions, one-hop/two-hop candidates, predicted next regions and active search candidates.
**L2 remote:** not loaded; fetched on demand from Core.
These are browser cache classes, not canonical graph stores.
### Region query contract
A region request includes:
{  "schema": "kogwistar.graph-region-request/v1",  "workspace_id": "workspace",  "graph_space": ["curated_kg"],  "viewport": {    "coordinate_space": "layout-v1",    "bounds": [100, 200, 900, 700],    "zoom_bucket": 3  },  "detail": "nodes_and_relationships",  "budget": {    "max_nodes": 1200,    "max_relationships": 2400,    "max_hyperedges": 250,    "max_bytes": 1500000  },  "cursor": null,  "watermark": "opaque-core-watermark"}
This is an illustrative wire shape. Coordinate systems and layout ownership must be decided against actual Core graph positioning or Workbench layout metadata.
Response includes:
nodes, edges and hyperedges (separate collections)
stable IDs and revision IDs
lifecycle and provenance fields permitted by ACL
page cursor
source watermark
completeness/omission reason
projection/schema version
server query cost/timing diagnostics
The server MUST enforce all budgets. The cursor MUST bind to the query, workspace, scope, authorization context, schema and snapshot/watermark. A cursor from one scope cannot be replayed in another.
### Critical fix to current code
The current GraphSpaceQueryService.get_nodes() calls engine.read.get_nodes(..., limit=10_000) and materializes the results as a list before semantic-lens scoring and display trimming. It is not a cursor-based viewport query. This must be replaced or bypassed by a Core query path that can push filters, spatial bounds, ordering and page limits down to the index/storage layer.
Do not simply raise 10,000 to 100,000. Do not fetch all rows and slice in Python. Do not rely on a response max_nodes field as evidence that backend work is bounded.
### Dynamic loading algorithm
1. Camera moves immediately using local render state.
2. Compute visible region keys and zoom/detail bucket.
3. Diff desired regions against cached and in-flight regions.
4. Request missing high-priority regions.
5. Render partial pages as they arrive.
6. Prefetch adjacent regions according to drag direction, velocity and cache pressure.
7. Merge event deltas only when watermark continuity is valid.
8. Evict low-priority regions, never selected/pinned visible data.
9. If event continuity is lost, mark affected regions stale and resnapshot.
### Request prioritisation
Priority order:
1. visible missing region
2. selected entity and its immediate context
3. current search result context
4. nearby region in direction of travel
5. speculative prefetch
Cancel or deprioritise requests when the user leaves a region. Deduplicate in-flight requests by query fingerprint. Do not let rapid pointer movement create unbounded concurrent requests.
### Cache keys and invalidation
Cache keys include workspace, namespace/graph-space, principal or authorization-scope fingerprint, region key, zoom/detail bucket, schema/projection version and relevant watermark.
A cache hit is not permission. Reauthorize before serving sensitive cached data. ACL changes/revocation must invalidate or revalidate affected cache entries and subscriptions.
Eviction is a local cache operation only. It must never issue Core tombstones or imply entity deletion.
## Acceptance criteria
Pan/zoom remains interactive during slow network and slow backend queries.
Every request has a finite server-enforced node/edge/byte/time budget.
Query pagination is stable under concurrent graph updates or explicitly tied to a snapshot watermark.
Repeated requests for the same region are deduplicated.
Stale pages cannot overwrite newer region state.
Cache memory is bounded and instrumented.
Event gaps trigger resnapshot rather than guessed reconstruction.
Benchmarks include dense hubs, high-degree nodes, hyperedges and lifecycle-heavy graphs.

# ADR-WB-004 — Rendering and browser execution architecture
**Status:** Proposed
**Decision:** TypeScript orchestration, worker data plane, GPU rendering where justified
## Context
A graph with a very large total population cannot be rendered as one DOM object per node. Main-thread work must be protected from layout, indexing, parsing and model response processing.
## Decision
Separate three runtime lanes:
1. **Interaction/render lane:** camera, pointer handling, hit testing, selection and GPU drawing.
2. **Data lane:** request planning, cache, spatial index, deduplication, page merge, event reconciliation and local filtering.
3. **Intelligence lane:** search ranking, LLM context construction, interpretation and proposal generation.
### Technology guidance
TypeScript owns browser orchestration, DOM/UI, state, browser APIs and network transport.
Web Workers own CPU-heavy indexing, filtering, aggregation, cache operations and layout preparation.
WebGL2 is a practical baseline; WebGPU is an optional renderer backend after feature detection and profiling.
Rust/WASM is for measured CPU hot spots with stable data contracts; do not compile the whole Kogwistar Core into WASM.
Avoid DOM-per-node rendering. Use GPU buffers, batched geometry, instancing or canvas-based techniques.
Keep accessibility and keyboard navigation through a parallel semantic/list representation, not by turning every visual node into a DOM element.
### Level of detail
Far zoom: region summaries, cluster glyphs and aggregate counts.
Medium zoom: cluster representatives, important entities and major relationships.
Near zoom: individual nodes, labels, selected relationships and provenance indicators.
Inspector: full details for a selected entity, fetched independently of graph drawing.
LOD must not imply semantic deletion. Clusters are temporary presentation aggregates and must retain a route back to the underlying entities.
### Layout policy
Do not run a global force-directed layout continuously on every page arrival. Prefer stable stored or deterministic layout coordinates when available. Otherwise:
compute layout in a worker;
use deterministic seeds and stable entity IDs;
update only local affected regions;
preserve user-pinned positions;
avoid visual jumps when pages arrive;
version the layout projection separately from Core truth.
### Performance budgets (initial targets, to be measured)
60 FPS target on representative hardware: frame budget 16.7 ms.
Pointer/camera updates must not await network or LLM calls.
No long-running graph traversal or LLM parsing on the UI thread.
Bound GPU buffers, label count and per-frame geometry updates.
Report dropped frames, visible entity count, cache bytes and render queue depth.
Targets are engineering goals, not measured guarantees. Set supported graph/hardware envelopes after benchmarks.
## Acceptance criteria
100k+ total graph fixture can be navigated while only a bounded visible working set is resident.
Main-thread interaction remains responsive under delayed backend responses.
Dense hubs do not trigger unbounded pairwise edge expansion.
LOD transitions do not alter graph semantics or identity.
Worker failures degrade to a recoverable state and do not corrupt cache truth.
Accessibility list/inspector can navigate selected entities independently of GPU hit testing.

# ADR-WB-005 — Search and asynchronous LLM interpretation
**Status:** Proposed
**Decision:** Search remains independent; LLM is an asynchronous enhancement
## Context
The user expects search results and interpretation to change as the viewport changes. LLM latency must not stall graph navigation or basic retrieval.
## Decision
Search, graph loading and LLM interpretation are separate asynchronous jobs with explicit context generations.
### Search lanes
lexical/entity search
Core graph traversal / anchored expansion
semantic/vector search when configured
optional LLM-assisted reranking or explanation
Search must work when no LLM provider is configured or available. Semantic search should expose degraded/unavailable status rather than silently pretending it ran.
### Context generation
Every navigation/search state change increments a client context generation. LLM request envelope includes:
generation ID
workspace and authorization scope
selected stable entity IDs and exact revision IDs
current query and search result IDs
relevant graph watermark
bounded evidence/provenance references
model/provider profile and prompt/schema version
A response is accepted only if its generation and context fingerprint still match the current UI state. Late results are discarded or stored as historical results, never allowed to overwrite the current view.
### LLM behavior
LLM may:
summarize the selected region
explain a relationship using visible evidence
identify possible contradictions or gaps
suggest related entities to load
propose a CR change set
LLM must not:
invent graph nodes as if they already exist
convert a suggestion into a committed mutation
silently resolve redirects or lifecycle states
expand beyond the authorized context
receive raw data outside the principal's permitted scope
### Strategic refresh
Do not invoke an LLM on every pointer movement. Use debounced/stable interaction boundaries:
selection changed
search query committed
user pauses in a region
explicit “interpret this region”
explicit follow-up question
The UI can show immediate deterministic summaries while an LLM job is pending.
### Cancellation and stale response policy
Cancel requests on context replacement where provider supports cancellation.
Use generation IDs even if remote cancellation is unavailable.
A response can be retained in history if it was valid when generated, but it cannot replace a newer active result.
LLM result provenance includes exact input context fingerprint and source watermark.
## Acceptance criteria
Search results appear without waiting for LLM completion.
LLM responses are versioned and stale responses cannot overwrite newer context.
LLM job state is visible and cancellable.
Model unavailability does not disable graph navigation or raw inspection.
Every generated claim links to evidence/entity references or is explicitly marked as ungrounded interpretation.

# ADR-WB-006 — Direct CR editing and optional LLM-Wiki workflows
**Status:** Proposed
**Decision:** One Core mutation authority; two user-facing strategies
## Context
The user needs both direct expert editing and LLM-assisted strategic changes. The browser must remain useful without LLM-Wiki.
## Decision
Expose editing strategies as capabilities, not separate application modes that redefine graph semantics.
### Strategy A — Direct CR
The browser constructs a typed command using Core-defined operations. The command passes through Core authorization, validation, concurrency checks and append-only commit. The UI displays a preview and receipt.
Potential semantic operations include add, revise, replace, tombstone, redirect and lineage operations, but the exact command set must come from Core. Do not implement CRUD-shaped updates that bypass CR invariants.
### Strategy B — LLM-Wiki assisted
1. User describes intended change.
2. LLM-Wiki builds a bounded, grounded context.
3. It proposes a typed change set.
4. Workbench displays targets, expected revisions, evidence, lifecycle impact and affected relationships.
5. Host validates scope, ACL, evidence, watermark and expected revisions.
6. User explicitly confirms.
7. Core mutation command commits atomically or rejects.
8. Workbench refreshes affected regions and displays the authoritative receipt.
### Strategy C — Raw inspection then strategic update
Raw inspection is read-only. An expert may select fields/relationships and construct a typed CR command. Raw JSON editing must not become a generic database patch endpoint.
### Mutation envelope
Every proposal should bind:
proposal ID and idempotency key
workspace/namespace and actor
target stable IDs
expected revision IDs
expected lifecycle state
source watermark or relevant snapshot token
evidence IDs/provenance
typed operations
impact summary
expiry / validation version
### Concurrency and idempotency
Revalidate authorization at commit time.
Revalidate expected revisions and lifecycle state at commit time.
Reject stale proposals; do not silently rebase.
Multi-entity changes must use Core-supported atomicity boundaries.
Repeated confirmation must be idempotent and return the same receipt.
Rejected or no-change proposals must not mutate graph truth.
### Hyperedge editing
The current LLM-Wiki verification checklist marks first-class hyperedge proposals as incomplete. This ADR requires a typed hyperedge mutation schema with explicit participant IDs, roles, ordering/semantics where applicable, expected hyperedge revision and provenance. Do not emulate hyperedge edits as unrelated binary-edge writes.

For edge-to-edge constructs, mutation envelopes MUST bind the endpoint kind and stable relationship IDs, the role and semantics of the meta-edge, the expected revisions of both referenced relationships, and lifecycle behavior when either referenced relationship changes. A proposal MUST NOT reduce an edge-to-edge operation to a node-only edge.
## Acceptance criteria
Direct CR operations work in Core-only mode without LLM-Wiki.
LLM-Wiki can propose and validate but cannot bypass Core commit authority.
Stale revision/watermark/ACL rejects are tested.
Tombstone, redirect, replacement and lineage previews show their effects.
Multi-target operations have explicit transaction semantics.
Confirmation is explicit, audited and idempotent.

# ADR-WB-007 — Security, consistency, provenance and event synchronization
**Status:** Proposed
**Decision:** Authorization precedes projection; watermarks govern cache validity
## Security boundary
Authenticate at the Workbench host.
Authorize every read/write against principal, workspace, namespace, graph space and resource.
Apply ACL before database reads, not after data reaches the browser.
Apply ACL to event streams, search, expansion, raw inspection, LLM context and cached responses.
Treat capability discovery as informational, never as permission.
Avoid exposing raw engines, storage paths, secrets or credentials to frontend plugins/extensions.
Embeddings and multimodal assets are sensitive derived data; request only when needed and authorized.
## Event consistency
Every region snapshot has a source watermark. Incremental events must identify:
event ID / sequence or partition cursor
source watermark or causal position
affected stable entity IDs
affected revision IDs
lifecycle operation
scope and authorization context
projection/schema version
The client may apply deltas only when continuity is established. If an event gap, incompatible version, expired cursor or authorization change is detected, the client marks the affected cache stale and requests a new bounded snapshot.
Do not claim a global total order unless Core guarantees one. If ordering is per partition, expose partition cursors and merge rules.
## Projection and cache invariants
Browser cache is disposable and rebuildable.
LLM-Wiki semantic lens is a projection, not canonical truth.
Obsidian export remains a separate projection.
Cache invalidation is not graph deletion.
A tombstone event updates lifecycle state; it does not erase audit history.
Redirect updates preserve the original identity and target relationship.
ACL revocation invalidates active cache/subscription state.
## Provenance
Every LLM-derived explanation and proposal stores a context fingerprint and source references. Derived results inherit the most restrictive applicable ACL/taint policy. The UI labels model interpretation separately from Core facts.
## Observability
Measure:
request latency and server query cost
bytes/nodes/edges/hyperedges returned
cursor continuation and resnapshot rates
event lag and gap count
cache hit/miss/eviction and bytes
in-flight request count and cancellation
visible node count and frame time
search latency and LLM latency separately
stale proposal and ACL denial rates
Avoid logging source text or sensitive payloads by default.
## Acceptance criteria
Cross-workspace cursor replay is rejected.
ACL revocation invalidates or blocks cached and streamed data.
Event gaps trigger resnapshot.
LLM context is scope-checked and provenance-bound.
Projections can be rebuilt without mutating authoritative event history.

# ADR-WB-008 — Implementation plan, gates and worker instructions
**Status:** Proposed
**Decision:** Build in dependency order; prove bounded reads before visual optimisation
## Phase 0 — Contract and compatibility spike
1. Map current Core read methods and CR command methods to CoreGraphReadPort / CoreCrMutationPort.
2. Map current WorkbenchApi, SemanticLensService, GraphSpaceQueryService, HTTP routes and frontend calls.
3. Record exact lifecycle fields and redirect semantics from Core; do not infer them from LLM-Wiki.
4. Identify a query/index path that supports bounded pages and stable cursors.
5. Add conformance tests shared by Core-only and LLM-Wiki adapters.
**Exit gate:** a Core-only adapter can browse, inspect and search a test graph without constructing IngestPipeline.
## Phase 1 — Read contract and bounded query
1. Add query_region, expand, search, get_entity, get_lifecycle, get_event_page.
2. Push filters and limits down to storage/index layer.
3. Add opaque snapshot-bound cursors.
4. Preserve hyperedges and lifecycle metadata.
5. Remove reliance on 10k full candidate materialization for interactive queries.
**Exit gate:** bounded query test proves server work and response size remain within budget as graph size increases.
## Phase 2 — Browser data runtime
1. Implement viewport planner and region keys.
2. Add worker-owned cache and in-flight request deduplication.
3. Add cancellation, priority and prefetch policy.
4. Add event watermark and gap recovery.
5. Add cache budget and eviction metrics.
**Exit gate:** drag/pan is not blocked by slow queries; cache is bounded.
## Phase 3 — Renderer
1. Implement camera and selection.
2. Add LOD aggregation and hyperedge hub rendering.
3. Add stable positioning/local layout.
4. Add WebGL baseline; profile before WebGPU.
5. Add accessible entity list and inspector.
**Exit gate:** performance benchmark passes on representative target hardware and dense graph fixtures.
## Phase 4 — Search and LLM
1. Keep lexical/Core graph search independently functional.
2. Add semantic search capability where available.
3. Add generation IDs, cancellation and context fingerprints.
4. Add LLM region interpretation and evidence-linked suggestions.
5. Prevent stale output from replacing active context.
**Exit gate:** search and navigation remain usable with LLM disabled or slow.
## Phase 5 — Mutation and workflow capabilities
1. Add direct CR operations for Core-only profile.
2. Integrate LLM-Wiki proposal/validate/confirm workflow.
3. Add typed hyperedge and edge-to-edge proposal support when the Core schema supports them.
4. Add lifecycle-aware diff and impact preview.
5. Add idempotent receipts and stale revision rejection.
**Exit gate:** direct and assisted mutation both use Core authority and share conformance tests.
## Required test graph fixtures
sparse graph with millions of nodes
dense cluster with high-degree hubs
multi-participant hyperedges
edge-to-edge relationships
tombstone-heavy history
redirect chains and cycles (according to Core-defined behavior)
split/merge lineage
ACL-separated workspaces/namespaces
concurrent updates while paging
high-churn event stream with intentional gaps
large payloads and large evidence/provenance arrays
## Required performance test dimensions
total graph population
visible entities
degree distribution
hyperedge participant count
page size / bytes
network latency and jitter
event rate
cache memory ceiling
zoom level and label density
LLM latency and cancellation frequency
## Implementation worker rules
Read the actual Core CR and ACL contracts before coding mutation paths.
Do not replace the existing Workbench package with a second application layer.
Do not make the browser depend on LLM-Wiki ingestion classes.
Do not increase the current 10k scan limit as a substitute for paging.
Do not flatten hyperedges.
Do not treat redirects as identity rewrites.
Do not treat tombstones as physical deletion.
Do not treat LLM output as committed graph state.
Do not put graph-scale CPU work on the browser main thread.
Do not assume WebGPU availability.
Do not claim scalability based only on small response payloads; measure backend work.

# Repository references reviewed
Kogwistar Core README: https://github.com/humblemat810/kogwistar/blob/main/README.md
Core visibility / viewing / auditing: https://github.com/humblemat810/kogwistar/blob/main/docs/visibility_viewing_auditing.md
Core PostgreSQL projection read contract: https://github.com/humblemat810/kogwistar/blob/main/docs/postgres_projection_read_contract.md
LLM-Wiki Workbench API: https://github.com/humblemat810/kogwistar-llm-wiki/blob/main/src/kogwistar_llm_wiki/workbench/workbench_api.py
LLM-Wiki semantic lens: https://github.com/humblemat810/kogwistar-llm-wiki/blob/main/src/kogwistar_llm_wiki/workbench/semantic_lens.py
LLM-Wiki graph-space query: https://github.com/humblemat810/kogwistar-llm-wiki/blob/main/src/kogwistar_llm_wiki/workbench/query.py
LLM-Wiki frontend README: https://github.com/humblemat810/kogwistar-llm-wiki/blob/main/frontend/README.md
LLM-Wiki verification checklist: https://github.com/humblemat810/kogwistar-llm-wiki/blob/main/doc/interactive_workbench_verification_checklist.md
LLM-Wiki Obsidian source migration: https://github.com/humblemat810/kogwistar-llm-wiki/blob/main/doc/obsidian_source_migration.md
