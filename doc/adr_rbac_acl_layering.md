# ADR: RBAC/ACL Layering For Kogwistar LLM-Wiki

## Status

Accepted (implementation in progress on `feat/rbac-acl-layering`).

## Context

LLM-Wiki serves at least three actor classes over one graph engine:

1. **External MCP editors** automate ingestion, maintenance, curation, and
   document editing. They need write access across the workspace.
2. **End users** consume curated knowledge. They must not read raw sources,
   maintenance internals, or other tenants' data.
3. **End users as authors** contribute personal knowledge into a private
   namespace they own.

Two existing layers must cooperate:

- **LLM-Wiki identity layer** (`src/kogwistar_llm_wiki/configuration/identity.py`):
  bearer credentials become `LlmWikiIdentity` (principal, role, scopes,
  workspaces); `authorize()` gates per workspace and per `read`/`write` scope.
- **Kogwistar core ACL layer** (`kogwistar/kogwistar/acl/graph.py`): a versioned
  overlay over any truth graph with modes `private/shared/scope/group/public`,
  grains `node/edge/span/grounding/document/artifact`, ownership, tombstones,
  and derivation taint (STRICT join).

Per-user credentials already work in `kogwistar_jwt` mode: every JWT carries its
own claims (`sub`, `role`, `scope`, `workspaces`, `groups`, `security_scope`,
`storage_ns`). Static-token mode remains a single shared identity (API/MCP
tokens differ only by channel scopes); per-user static keys require a follow-up
extension. Session keys are not credentials; short-lived JWTs cover that need.

## Decision

### 1. Roles (LLM-Wiki identity layer)

| Role        | Scopes        | Capability summary |
|-------------|---------------|--------------------|
| `rw`/`admin`| `read,write`  | Full MCP tool access (edit all) |
| `ro`        | `read`        | Read tools; no writes |
| `end_user`  | `read`        | Curated read tools only + (future) personal write tool |
| `curator`   | `read,write`  | Editor-class role; full tool access, curated-graph mutations apply through the curated-only write path |

Role values are additive: unknown roles still normalize to read-only behavior,
`admin` grants the same write capability as `rw`, and `end_user` is a distinct
read-only principal class used for tool gating. `curator` is recognized since
slice 4: it grants the same `write` capability as `rw`/`admin` (its
curated-graph-only guarantee comes from the write paths, not a tool-name
restriction), and `identity_from_durable_claims` preserves `end_user`,
`admin`, and `curator` roles plus `groups`/`storage_ns` so queued jobs
re-authorize as the job creator instead of degrading to `ro`.

### 2. Namespaces and ACL records (core layer)

The projection from graph space to ACL record shape lives in
`src/kogwistar_llm_wiki/security/namespace_acl.py`
(`workspace_acl_metadata`, mirrored by
`rust/crates/kogwistar-llm-wiki-port/src/namespace_acl.rs`). The core write
subsystem records the default ACL from item metadata
(`ACLAwareWriteSubsystem._metadata_acl_defaults` reads `visibility`/`acl_mode`
and `shared_with_groups`), so stamping metadata at write time is sufficient;
no parallel RBAC graph and no core change is required for slice 4.

Graph spaces (`src/kogwistar_llm_wiki/configuration/workspace.py`) stay the
boundary of visibility. New `GraphSpace.PERSONAL` yields
`ws:<workspace_id>:personal:<principal_id>`.

| Graph space | ACL record shape | Readable by |
|---|---|---|
| `curated_kg` (+ approved wisdom) | `mode=group`, `shared_with_groups=("workspace:<ws>:readers","workspace:<ws>:editors")` | All workspace members |
| `source`, `base_kg`, `review`, `policy`, `wisdom` (unapproved), workflow internals | `mode=group`, `shared_with_groups=("workspace:<ws>:editors",)` | Editors only |
| `personal` | `mode=private`, `owner_id=<principal>` (opt-in `group` to share) | Owner (+ explicitly shared) |

JWT claims for an end user: `groups` include `personal:<principal_id>`;
`storage_ns` pins the write target namespace
(`ws:<ws>:personal:<principal_id>`).

### 3. Enforcement (defense in depth)

1. **Operation gate** — `authorize()` maps role to scopes per workspace.
2. **Tool gate** — end-user tool policy allows only curated read tools
   (`query`, `search`, `hypergraph_search`) plus future personal tools; the MCP
   dispatcher enforces it on every call.
3. **Namespace gate** — end-user lens traffic is pinned to curated spaces;
   personal writes resolve the target namespace from `storage_ns`, never from
   caller-supplied arguments.
4. **Data gate** — core ACL records block cross-namespace reads by group
   mismatch, and derivation taint prevents personal-to-curated leakage without
   explicit declassification.

### 4. Why not a second RBAC graph

Core's ACL overlay already models ownership, sharing, versioning, and taint.
Duplicating role authority in a parallel graph would create drift risk. Roles
remain an application concern; their *effects* are projected into core ACL as
group/private records at write time.

## Implementation Plan

| Slice | Scope | Status |
|---|---|---|
| 1 | Role/group/storage-ns parsing, `GraphSpace.PERSONAL`, end-user tool gate | this ADR |
| 2 | Personal-write MCP tool + `private` ACL stamping | complete |
| 3 | Curated-only lens pinning for `end_user` | complete |
| 4 | Group ACL stamping on curated/source writes + curator role recognition + durable-claims preservation | complete |
| 5 | Optional core `decide_acl_write()` engine enforcement + missing ACL stamping | complete |

Slice 4 wiring:

- Curated writes: `apply_maintenance_patch_for_scope` stamps every
  workspace-scoped maintenance patch (including `document_edit` applies)
  with the `curated_kg` group shape via the new `acl_metadata` parameter on
  `apply_maintenance_patch`.
- Source writes: `ingest/graph_persistence.py::_source_graph_extraction`
  stamps every persisted source graph with the editors-only shape.
- Personal writes: `agent/personal_write_tools.py` now routes its metadata
  through the same helper (same `visibility: private` + `owner_id` keys).
- Rust parity: `identity_can` grants `write` for `admin`/`curator` (it
  previously mapped only `rw`), JWT role recognition includes
  `admin`/`curator`, and the new `tool_policy.rs` mirror of
  `agent/tool_policy.py` is wired into `InMemoryMcpGateway::call_mcp_tool_impl`
  ahead of the scope gate (mirroring the Python dispatcher order).
- Follow-ups (helper shape exists, wiring not yet landed): approved-wisdom
  promotion stamping and `base_kg` reference-projection stamping.

Slice 5 wiring:

- Kogwistar core `decide_acl_write()` was implemented on `engine_core/engine.py` and `core/store/graph_read_models.rs`
  (core commit `692b394e`).
- LLM-Wiki Python gate `security/write_admission.py::ensure_acl_write_allowed` calls `engine.decide_acl_write(...)`
  only when the engine exposes it; otherwise it is a no-op so existing behavior is unchanged.
- The gate is exercised in `agent/personal_write_tools.py` for personal writes.
- The Rust mirror `rust/crates/kogwistar-llm-wiki-port/src/write_admission.rs` provides `ensure_acl_write_allowed`
  and `AclWriteDecision`; it is not yet wired into the in-memory Rust gateway because that gateway is not backed by a
  core `decide_acl_write` engine. It ships as an optional callback-ready admission contract pending core engine
  integration or a core release/dependency bump.

## Consequences

- Existing `ro`/`rw` tokens keep working; new roles are additive.
- With ACL disabled, behavior is unchanged.
- Static-token deployments remain single-identity until the per-user static
  token map lands; JWT deployments get per-user RBAC immediately.
- Frozen test batches for slices 1-3 live in
  tests/unit/test_rbac_acl_layering.py (26 tests: 16 from slices 1-3 plus
  `tests/unit/test_rbac_acl_layering.py` (26 tests: 16 from slices 1-3 plus
  durable-claims preservation, curated/write/source/promotion stamping, write admission,
  and base-KG stamping).
  `rust/crates/kogwistar-llm-wiki-port/tests/rbac_acl_layering.rs` (8 tests:
  including storage-namespace authorization and deterministic private-node
  payloads; its focused parity batch is
  rust/crates/kogwistar-llm-wiki-port/tests/rbac_acl_layering.rs (8 tests:
  the slice 1-3 personal-write mirrors plus slice 4 role/tool-policy/namespace-
  `rust/crates/kogwistar-llm-wiki-port/src/write_admission.rs`.
- Rust write-admission helper parity: 2 focused tests in
  `decide_acl_write()`; an unreleased core change or core dependency bump is required before full Rust
- Core dependency note: LLM-Wiki Python enforcement only activates when the engine implements
  decide_acl_write(); an unreleased core change or core dependency bump is required before full Rust
  gateway integration can be exercised against decide_acl_write().
