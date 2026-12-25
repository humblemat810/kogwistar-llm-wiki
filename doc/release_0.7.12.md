# LLM-Wiki 0.7.12

## Release Status

- Release tag: `v0.7.12`
- Version: `0.7.12`
- Release type: patch
- Kogwistar floor: `0.8.9`
- KG Doc Parser range: `0.2.31` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Changes since 0.7.11

### Knowledge-level self-compaction maintenance (ADR, PR #92)

- New `knowledge_compaction` maintenance kind with workflow
  `maintenance.compaction.v1`, designed as a workflow graph of
  detection, proposal, critic review, and apply stages.
- Detection is bounded per cycle: near-duplicate cluster detection via
  cosine similarity, CDC oplog recent-activity awareness, and a
  context-pressure trigger.
- Apply is append-only and never deletes: a summary node is appended,
  `compacted_into` lineage edges record the derivation, and each
  superseded source is either redirected (supersede mode) or tombstoned
  (`deleted_by="knowledge_compaction"`). Critic rejection means no
  mutation at all.
- New control knobs (hot-reloadable, env-backed, default OFF):
  `compaction_enabled` (false),
  `compaction_context_threshold_pct` (85),
  `compaction_similarity_threshold` (0.82),
  `compaction_max_clusters_per_cycle` (3), and
  `compaction_supersede_mode` (supersede). The exploration/exploitation
  ratio knobs `background_recent_interest_count` and
  `background_exploration_count` default to 6/6 and preserve existing
  scheduling behavior.
- Worker seams `compaction_proposer` and `compaction_critic` accept
  injected callbacks or fall back to structured LLM review with the
  curation-guideline block; all provider calls ride the existing
  provider-call ledger and pacing knobs.
- The Rust port mirrors the policy, strategy, and job-lowering contract;
  compaction behavior itself remains Python-owned.
- Design record: `doc/adr_self_compaction_maintenance.md`.

### Verification

- Frozen compaction batch: 14 unit selectors
  (`tests/unit/test_compaction_workflow.py`) plus 1 integration
  selector (`tests/integration/test_compaction_daemon_flow.py`),
  15/15 passed.
- Adjacent regression batches: maintenance rate-limit control,
  curation-guideline injection, crosslink proposals, adaptive
  maintenance, live runtime knobs, observation critic, repository
  structure, and settings suites all passed (61 + 61).
- `ruff check src tests scripts --select E4,E7,E9,F` clean;
  `cargo fmt`, `cargo clippy -D warnings`, and
  `cargo test -p kogwistar-llm-wiki-port` all pass.
- No dependency pin changes in this release: Kogwistar core CI pin
  stays `35c9e570` (v0.8.10), parser floor stays `0.2.31`, Obsidian
  Sink floor stays `0.2.7`.

## Verification

- `scripts/verify_release_version.py --tag v0.7.12` passes.
- Packaging and PyPy profile version-agreement tests pass locally.
- Hosted CI and Docker Hub publication run after the `v0.7.12` tag.
