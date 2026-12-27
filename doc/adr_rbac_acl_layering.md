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
| `curator`   | `read,write`  | Reserved for curated-graph-only editing (later slice) |

Role values are additive: unknown roles still normalize to read-only behavior,
`admin` grants the same write capability as `rw`, and `end_user` is a distinct
read-only principal class used for tool gating.

### 2. Namespaces and ACL records (core layer)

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
| 4 | Group ACL stamping on curated/source writes | planned |
| 5 | Optional core `decide_acl_write()` engine enforcement | planned |

## Consequences

- Existing `ro`/`rw` tokens keep working; new roles are additive.
- With ACL disabled, behavior is unchanged.
- Static-token deployments remain single-identity until the per-user static
  token map lands; JWT deployments get per-user RBAC immediately.
- Frozen test batches for slices 1-3 live in
  `tests/unit/test_rbac_acl_layering.py` (16 tests).
- The Rust MCP port mirrors slice 2's `personal_write` tool surface,
  including storage-namespace authorization and deterministic private-node
  payloads; its focused parity batch is
  `rust/crates/kogwistar-llm-wiki-port/tests/rbac_acl_layering.rs` (3 tests).
