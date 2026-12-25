# ADR: Knowledge-Level Self-Compaction Maintenance

- Status: Proposed
- Date: 2026-12-25
- Scope: kogwistar-llm-wiki product layer (maintenance daemon + worker).
  kogwistar core graph contracts (append-only lifecycle, tombstone/redirect
  semantics, provenance) are referenced as the hard layer and are NOT modified.
- Related: doc/adr_iterative_maintenance_graph_construction.md,
  doc/adr_curation_guideline_soft_prompt_layer.md,
  src/kogwistar_llm_wiki/maintenance/compaction.py,
  src/kogwistar_llm_wiki/daemons/maintenance_daemon.py

## Problem

Long-running corpora accumulate near-duplicate knowledge nodes: the same concept
re-extracted from overlapping sources, paraphrased duplicates, and stale drafts
that were never merged. Consequences:

- Context pressure: retrieval and maintenance prompts carry redundant content,
  pushing context usage toward the window budget.
- Curation noise: cross-link and review workers spend bounded calls re-proposing
  links between duplicates.
- Operator burden: merging duplicates by hand requires graph surgery that risks
  breaking provenance if done destructively.

There is no maintenance capability that detects duplicate clusters and condenses
them without operator intervention, and no way to express how aggressively
background maintenance should favor recent-interest versus exploration work.

## Decision

Add a `knowledge_compaction` maintenance kind (workflow
`maintenance.compaction.v1`) implementing a detect, propose, critic, apply
cycle that is **append-only at the graph level**.

### Triggers

A compaction cycle runs when all of the following hold:

1. `compaction_enabled` is true (default **false**; opt-in per workspace).
2. At least one near-duplicate cluster is detected.
3. Detection is bounded: at most `compaction_max_clusters_per_cycle` clusters
   per cycle, each with at least 2 embedded nodes whose mean pairwise cosine
   similarity meets `compaction_similarity_threshold`.

Two trigger reasons are recorded (`compaction_trigger_decision`):

- `context_pressure` — context usage reached
  `compaction_context_threshold_pct` of the budget; escalates the reason so the
  proposer prompt can bias toward aggressive condensation.
- `cluster_similarity` — duplicates exist but pressure is below threshold;
  compaction still runs because the clusters are the work itself.

Without candidates the cycle is skipped even at full pressure (`no_candidates`).

### Recent-activity awareness

`read_recent_change_events` reads the CDC oplog since a watermark and filters to
`COMPACTION_ACTIVITY_OPS` (node/edge/doc upsert and remove). It informs
detection about recently touched knowledge; a missing or corrupt oplog degrades
to an empty list, never a failure.

### Apply contract (append-only)

Application never deletes. For one approved proposal:

1. A new summary node is written with metadata `compaction_summary: true`,
   `compacted_from_node_ids`, and (when a curation guideline exists)
   `guideline_digest` / `guideline_version` from the soft-guideline stamp.
2. One `compacted_into` lineage edge per source is written **before** any
   lifecycle transition, so provenance survives either supersede mode.
3. Each source is then transitioned per `compaction_supersede_mode`:
   - `supersede` (default): `engine.lifecycle.redirect_node` — tombstone plus
     `redirect_to_id` pointing at the summary.
   - `tombstone`: `engine.lifecycle.tombstone_node` — tombstone without redirect.

A rejected critic produces **no graph mutation at all** (frozen test
`test_no_mutation_when_critic_rejects`).

### Gating

The proposer drafts a summary; an independent critic approves or rejects it,
mirroring the cross-link proposer/critic pattern. Both seams accept injected
callbacks (`compaction_proposer`, `compaction_critic` on `MaintenanceWorker`);
absent callbacks fall back to the structured LLM path with the curation
guideline block appended (soft prompt layer, ADR Revision 1 scope).

### Pacing and budget

Provider calls ride the existing maintenance ledger: the critic reservation is
made through `_reserve_crosslink_provider_call` before the call, and
`_enforce_provider_call_interval` spaces calls afterwards
(`maintenance_call_interval_ms`), so compaction inherits the daemon's rate
limits instead of adding a parallel pacing system. The job payload carries
`budgets.max_llm_calls = 2 x cluster_count` (one proposal + one critic per
cluster).

## Knobs

All knobs live on `MaintenanceControlState` (control.json, environment, and
hot-reload via the control server; no restart required).

| Knob | Env var | Default | Meaning |
|------|---------|---------|---------|
| `compaction_enabled` | `LLM_WIKI_MAINTENANCE_COMPACTION_ENABLED` | `false` | Opt-in switch |
| `compaction_context_threshold_pct` | `LLM_WIKI_MAINTENANCE_COMPACTION_CONTEXT_THRESHOLD_PCT` | `85` | Context-pressure trigger (%) |
| `compaction_similarity_threshold` | `LLM_WIKI_MAINTENANCE_COMPACTION_SIMILARITY_THRESHOLD` | `0.82` | Cluster merge floor |
| `compaction_max_clusters_per_cycle` | `LLM_WIKI_MAINTENANCE_COMPACTION_MAX_CLUSTERS_PER_CYCLE` | `3` | Per-cycle cap |
| `compaction_supersede_mode` | `LLM_WIKI_MAINTENANCE_COMPACTION_SUPERSEDE_MODE` | `supersede` | `supersede` or `tombstone` |
| `background_recent_interest_count` | `LLM_WIKI_MAINTENANCE_BACKGROUND_RECENT_INTEREST_COUNT` | `6` | Recent-interest slots per background cycle |
| `background_exploration_count` | `LLM_WIKI_MAINTENANCE_BACKGROUND_EXPLORATION_COUNT` | `6` | Exploration slots per background cycle |

Invalid values raise `ValueError` at load (e.g. `supersede_mode: "delete"`,
threshold `120`, similarity `1.5`, ratio `0` or `99`): the control plane fails
closed rather than silently clamping.

The ratio knobs replace the previously hardcoded `6`/`6` recent-interest and
exploration splits in `_schedule_background_cycle`; the defaults preserve
existing behavior exactly.

## Workflow graph

`build_compaction_design()` models ten stages with a hyperedge group node
("Compaction Cluster Group"):

detect -> select -> evidence -> propose -> critic -> apply -> outcome -> group ->
summary -> continue

Start stage: "Detect Compaction Candidates". The design is materialized like
other maintenance designs so the graph-native runtime can trace each cycle.

## Daemon wiring

`MaintenanceDaemonRuntime._maybe_enqueue_compaction_cycle(state)` runs on each
poll when `compaction_enabled`:

1. Skips if a compaction job is already PENDING or DOING (no pile-up).
2. Reads curated nodes (bounded, `limit=500`) and detects clusters.
3. Enqueues one job (`job_kind="maintenance_job:knowledge_compaction"`,
   `mode="background"`) carrying the clusters, supersede mode, and budgets.
4. Detection failures degrade to a warning; they never crash the poll loop.

The worker handler `_handle_compaction_maintenance_strategy` executes each
cluster through the gated cycle and acknowledges the job; failures route through
the standard retry-or-fail path with claim-lost handling.

## Rust port parity

This slice mirrors the contract into the Rust port
(`rust/crates/kogwistar-llm-wiki-port/src/maintenance_policy.rs`): the
`maintenance.compaction.v1` workflow id constant, the `Compaction` workflow-id
variant, and the `knowledge_compaction` kind mapping, with docstrings citing the
Python symbols they follow. Behavioral parity (detection, apply, pacing) remains
Python-owned; the Rust port exposes the same policy surface.

## Testing

Frozen batch (selectors fixed before implementation; see
`tests/unit/test_compaction_workflow.py` and
`tests/integration/test_compaction_daemon_flow.py`):

- Unit (14): workflow design stages, kind-to-workflow mapping, intent lowering,
  default-off plus knob enablement, hot reload, ratio-knob defaults and
  validation, context-pressure trigger decision, CDC watermark reads, cluster
  shortlist/threshold, apply/supersede/lineage, tombstone mode, critic-rejection
  no-mutation, paced cycle, guideline stamp.
- Integration (1): daemon detection/enqueue plus worker execution end to end
  (`test_background_cycle_enqueues_and_runs_compaction`).

Fixture repairs applied during implementation (selectors and assertions
unchanged): seed nodes now carry the required `mentions` provenance (the core
`Node` model rejects nodes without mentions), and the threshold test uses a
near-duplicate vector (cosine about 0.98) because identical vectors score 1.0
and cannot exercise the 0.99 rejection case.

## Consequences

- Positive: duplicate clusters condense automatically behind an LLM gate;
  provenance and graph identity are preserved (tombstone + redirect + lineage);
  operators control aggressiveness and recent-vs-exploration ratios at runtime.
- Negative: compaction adds background LLM spend when enabled; it is therefore
  opt-in. Detection is embedding-based and skips unembedded nodes, so
  compaction coverage depends on embedding profile completeness.
- Risk: a bad critic could approve a lossy summary. Mitigation: the critic is an
  independent structured call with the curation guideline appended, and every
  application is traceable (`maintenance_compaction_cycle` traces plus
  `compacted_from_node_ids` lineage), so operators can audit or re-extract.
