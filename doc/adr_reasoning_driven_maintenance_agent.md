# ADR: Reasoning-Driven Maintenance Agent with Context Compaction

## Status

Proposed

## Context

LLM-Wiki 0.7.31 runs a deterministic, long-lived maintenance daemon: fixed
job kinds, hot-reloadable lane knobs (recent interest, exploration,
work-in-progress), graph-level knowledge compaction, and orchestrator triage.
Downstream operators asked for a variant where the *decision of what to work
on next* is driven by model reasoning instead of the deterministic lane
selector, while keeping the same long-running daemon semantics.

Requirements captured from the operator request:

- **R1** Long-running like today's daemon, but each cycle's decision is
  produced by an LLM reasoning turn (observe -> reason -> act), not by fixed
  lane ranking.
- **R2** The reasoning action space may *optionally* include parsing
  decisions: pick a source document, choose parse lane/mode, or defer.
- **R3** The mode can be turned **off live** (hot-reloadable knob, no
  container restart); the deterministic lanes remain the fallback authority.
- **R4** Context compaction must never drop or rewrite the fixed system
  prompt; only history and observations are compacted.
- **R5** Auto-compaction is *history-aware*: dropped history is summarized
  into a persistent rolling work-log, re-injected into subsequent context,
  and survives restarts so the agent keeps track of what it already did.
- **R6** Compaction prompt guidance is exposed as a knob (operator-injectable
  soft guidance for what the summary must retain), mirroring the curation
  guideline convention.
- **R7** Full Python/Rust parity for every new agent-repo primitive.

### Verified current state

`kogwistar-agent` already provides (see also
`doc/adr_backend_agent_orchestration.md`):

- `AgentOrchestrator` (`src/kogwistar_agent/orchestration.py`): bounded model
  loop with control/steer/cancel via `ControlQueue`, turn recording, and
  Rust flow selection.
- `AgentDaemon` + `DaemonPacing` (`src/kogwistar_agent/daemon.py`): the
  long-running wake loop skeleton ("backend manager loop").
- `TurnRecorder` / `TurnRecord` (`src/kogwistar_agent/turns.py`): each turn
  persists as a conversation node carrying a `summary` field — the natural
  persistence backbone for a rolling work-log.
- OpenAI-compatible provider adapter and daemon pacing skeleton (Phase A of
  the backend ADR, merged in agent-repo PR #12; core pin raised to
  `kogwistar 0.8.14`).

**The agent repo has no context compaction.** A full-tree search
(Python, Rust, docs, git history) finds zero `compact` matches; the only
related machinery is `TurnRecord.summary` and a UTF-8-safe result truncation
test helper. LLM-Wiki's `run_compaction_cycle`
(`src/kogwistar_llm_wiki/maintenance/compaction.py`) is *graph-level*
knowledge compaction (semantic dedupe/supersede of curated nodes) — a
different concern that must not be conflated with prompt-context compaction.

LLM-Wiki's bounded maintenance context
(`src/kogwistar_llm_wiki/maintenance/maintenance_context.py`, 10 turns /
~10k tokens) truncates but does not summarize; dropped history is lost.

## Decision

Build the feature as two coordinated slices, extending
`doc/adr_backend_agent_orchestration.md` (whose Phase A provider/pacing work
is already complete). Context compaction is a new agent-repo primitive; the
reasoning lane is LLM-Wiki product wiring on top of it.

### Naming

- `context_compaction` — agent-repo prompt-history compaction (this ADR).
- `knowledge_compaction` — LLM-Wiki graph-level compaction (existing).

The two never share names, knobs, or code paths.

### Phase A (agent repo): `ContextCompactor`

New module `src/kogwistar_agent/compaction.py` (Rust mirror
`rust/crates/kogwistar-agent/src/compaction.rs`):

- **Policy**: token/turn thresholds; the system prompt is *pinned* — it is
  never summarized, truncated, or reordered. Only history messages and
  observation payloads are eligible.
- **Pinning mechanism**: `ModelRequest` carries no dedicated system field;
  the system prompt is a `role="system"` message (`MessageRole` in
  `orchestration.py`). Pinning therefore means: system-role messages are
  excluded from compaction and re-prepared verbatim in every assembled
  request.
- **Relationship to existing bounds**: the orchestrator already caps
  context (`max_messages=32`, `max_response_bytes` enforced in
  `ModelRequest.__post_init__`). Compaction exists for *information
  retention across those bounds*, not for fitting; compaction thresholds
  must derive from the same limits so they cannot drift decorative.
- **History-aware summarization**: the compactor calls the existing
  `ModelProvider` with the prior rolling summary plus the outgoing history
  window, producing an updated summary. Summaries chain forward, so
  compaction N sees what compactions 1..N-1 retained (R5).
- **Persistence**: the agent repo has **no durable `TurnRecorder` today**
  (`InMemoryTurnRecorder` is explicitly not a durability guarantee;
  `storage.py` has no turn storage). Phase A therefore ships a durable
  file-backed recorder (JSONL, atomic tmp+rename writes) implementing the
  existing `TurnRecorder` protocol; Phase B may additionally inject a
  graph-backed recorder. Summaries are recorded as conversation nodes via
  `TurnRecord.to_conversation_node_fields` using a namespaced metadata key
  (`kogwistar_agent_compaction_summary`) — there is no `kind` field in the
  projected node shape — and are append-only. Restart resumes from the
  latest summary instead of cold context (R5). Raw turns remain persisted,
  so summaries are a derived cache, never the sole copy; a corrupted or
  rejected summary can always be re-derived from retained records.
- **Atomicity**: persistence is write-then-swap — the new summary record
  is durable before the state pointer flips; a crash between the provider
  call and persistence leaves the previous summary intact (no loss, no
  torn state).
- **Exposed knobs** (constructor fields with validation, daemon/CLI wiring
  in a later slice): enable flag, token threshold, retained-recent-turns,
  and `compaction_guideline` — operator-injectable soft guidance for what
  the summary must retain (e.g. "keep open questions and rejected
  candidates"), following the curation-guideline convention of appending to,
  never replacing, the baseline compaction prompt (R4, R6).
- **Auto-compact hook**: `AgentOrchestrator` invokes the compactor before a
  provider call whenever the assembled context exceeds the threshold; the
  hook is a no-op when disabled (R3-compatible at the primitive level).
- **Failure semantics**: a summary response is rejected when empty,
  overlong, non-conforming to the compaction output contract, or truncated
  (`finish_reason == "length"`); the previous summary is retained. Provider
  latency is bounded by the existing maintenance timeout knobs, and
  cancellation mid-compaction (`InterruptionKind.CANCEL`/`STEER`) must not
  leave partial state.
- **Rust parity**: the same contract, policy validation, and summary-chaining
  behavior, with the Rust crate's docstrings naming the Python functions they
  follow (repo convention).

### Phase B (LLM-Wiki): reasoning lane

- **Live knob**: new `MaintenanceControlState` fields —
  `reasoning_enabled` (default `false`), `reasoning_interval_seconds`,
  `parse_decisions_enabled` (default `false`, sub-knob for R2), plus
  compaction knobs forwarded from Phase A. All hot-reloadable through
  `MaintenanceControl.update()`; turning the lane off takes effect at the
  next cycle boundary with no restart, and the deterministic lanes resume
  automatically (R3). Env vars and `daemon maintenance-control` CLI flags
  ship in the same slice, closing the known exposure gap.
- **Cycle shape**: when enabled, the daemon runs one bounded
  `AgentOrchestrator` turn instead of lane selection: observe (CDC recent
  changes, queue status, graph health, rolling summary) -> reason (provider
  proposal) -> dispatch through governed tools.
  The observe source must always return a snapshot (health, queue depth,
  rolling summary digest): `AgentDaemon.run_once` silently skips cycles
  when observations are empty, which would make disabled-looking no-ops
  indistinguishable from failures.
- **Governed tool surface** (trusted tools, declared capabilities):
  `observe_state`, `enqueue_parse` (optional; document id + lane/mode,
  validated against existing parse-limit knobs), `queue_maintenance`,
  `read_knobs`, `no_op`. Parse decisions are *proposals only*: they enter
  the existing orchestrator/critic-gated, append-only apply path and are
  rate-limited by the maintenance call-interval gate (R2).
  `enqueue_parse` must reuse the orchestrator's deterministic `stable_id`
  job-id scheme **together with the terminal-job-id guard and pending
  coalesce** (`worker_orchestrator.py` `_terminal_job_ids` /
  `_enqueue_orchestrator_tasks`); re-enqueuing a deterministic id whose row
  is already terminal is the exact `UniqueViolation` bug class fixed in
  0.7.22 and must not be reintroduced through the agent path.
- **Single-writer fencing**: `KOGWISTAR_MAINTENANCE_MULTI_WORKER` allows
  multiple daemons; concurrent reasoning cycles would race compaction and
  duplicate enqueues. The reasoning lane requires a lease/claim on the
  control state (single writer per workspace) and refuses to start when
  multi-worker is enabled without a held lease. This is a hard gate, not a
  warning.
- **Budget accounting**: compaction and reasoning provider calls count
  against the existing maintenance budget/profile ladder
  (`kogwistar.runtime.budget`). Budget exhausted -> skip compaction and
  fall back to deterministic lanes. A minimum-turns-between-compactions
  guard prevents pure-overhead compaction on small corpora.
- **Context assembly**: fixed system prompt (never modified) + curation
  guidance (if configured) + rolling compaction summary + recent
  observations, bounded by the Phase A compactor.
- **Fallback**: any provider/transport failure, budget exhaustion, or knob
  flip degrades to the deterministic lane scheduler for that cycle; the
  agent can never bypass critic gates, ACL checks, or append-only apply
  (inherited invariants from the backend ADR).
- **Mid-flight knob flip**: turning `reasoning_enabled` off during an
  in-flight compaction lets that compaction finish (its summary is reusable
  and harmless) but starts no new cycle; lanes resume at the next boundary.
- **Guidelines are mutable context**: curation and compaction guidelines
  are appended, operator-editable context — never part of the immutable
  system prompt — so guideline changes take effect without forcing
  re-compaction.

### Phase C (exposure and docs)

- MCP `status` reports the reasoning-lane state and last rolling summary
  digest; no new write-capable MCP tool beyond existing governed surfaces.
- Every reasoning cycle and compaction event is written to the maintenance
  oplog (`orchestrator_oplog_path`), so operators can trace what the agent
  decided, why, and what was compacted; summaries are a cache, the oplog
  and retained turn records are the audit trail.
- `compose.yml` / `compose.standard.yml` entries for the new env knobs.
- Consolidated `doc/maintenance_knobs.md` reference (closes the audit gap
  where compaction/orchestrator knobs had no CLI/Docker path).
- End-to-end smoke/tutorial: fake-payload provider, raw page corpus,
  reasoning lane on, one parse decision proposed and applied, one
  compaction cycle observed with system prompt intact.

## Prerequisites

1. Agent-repo core pin alignment: agent repo pins `kogwistar 0.8.14`;
   LLM-Wiki requires `>=0.8.15`. Bump and compatibility pass before Phase B
   can depend on the agent package.
2. Packaging decision from the backend ADR still open: publish
   `kogwistar-agent` to PyPI or vendor it as an editable path dependency.
   Until then Phase B lands behind the sidecar fallback or a vendored path.

## Security Invariants

- Inherit all invariants of `doc/adr_backend_agent_orchestration.md`: model
  output is untrusted input; authorization happens in the policy broker;
  the agent proposes but never bypasses critic gates, ACL, or append-only
  apply; the agent repo never depends on LLM-Wiki.
- The system prompt is immutable across compaction cycles; a compaction
  output that fails validation (empty, overlong, guideline violation) is
  rejected and the previous summary retained.
- Rolling summaries are append-only and persisted; compaction never
  silently deletes history without a retained summary.
- Rolling summaries distill observations that may span source and curated
  namespaces; they persist in the daemon's workspace-scoped namespace under
  the same ACL as the conversation vocabulary. Cross-namespace summary
  leakage is a negative test, not an assumption.
- Every new execution path carries a negative test (compactor disabled,
  provider failure mid-compaction, knob flip mid-cycle, unauthorized parse
  proposal).

## Fixed Test Batch Plan (per AGENTS.md TDD convention)

- **Phase A frozen batch (agent repo, written first):**
  - `tests/test_compaction.py::test_system_prompt_is_never_compacted`
  - `tests/test_compaction.py::test_summary_chains_forwards_across_cycles`
  - `tests/test_compaction.py::test_summary_persists_and_resumes_after_restart`
  - `tests/test_compaction.py::test_compaction_guideline_is_appended_not_replacing`
  - `tests/test_compaction.py::test_disabled_compactor_is_a_noop`
  - `tests/test_compaction.py::test_provider_failure_retains_previous_summary`
  - `tests/test_compaction.py::test_overlong_summary_is_rejected`
  - `tests/test_compaction.py::test_truncated_summary_response_is_rejected`
  - `tests/test_compaction.py::test_persistence_is_atomic_write_then_swap`
  - `tests/test_compaction.py::test_durable_recorder_survives_restart`
  - Rust mirror: `cargo test -p kogwistar-agent compaction` with the same
    case names.
- **Phase B frozen batch (LLM-Wiki):**
  - `tests/unit/test_reasoning_lane.py::test_reasoning_disabled_uses_deterministic_lanes`
  - `tests/unit/test_reasoning_lane.py::test_reasoning_enabled_runs_bounded_agent_turn`
  - `tests/unit/test_reasoning_lane.py::test_knob_flip_off_resumes_lanes_without_restart`
  - `tests/unit/test_reasoning_lane.py::test_parse_decision_proposal_goes_through_critic_gate`
  - `tests/unit/test_reasoning_lane.py::test_parse_decisions_sub_knob_off_rejects_parse_tools`
  - `tests/unit/test_reasoning_lane.py::test_provider_failure_falls_back_to_lanes`
  - `tests/unit/test_reasoning_lane.py::test_enqueue_parse_reuses_terminal_job_guard`
  - `tests/unit/test_reasoning_lane.py::test_multi_worker_without_lease_refuses_reasoning_lane`
  - `tests/unit/test_reasoning_lane.py::test_compaction_calls_count_against_budget`
  - `tests/unit/test_reasoning_lane.py::test_summary_namespace_respects_workspace_acl`
  - `tests/unit/test_maintenance_control.py` additions for the new knobs
    (bounds, zero-lane guard interplay, env/CLI parity).
- Baseline recorded before implementation; skipped/unrun cases never count
  as passing; denominators stay frozen unless a regression or approved
  contract change adds a case.

## Consequences

- The deterministic daemon remains the execution authority and default; the
  reasoning lane is opt-in and reversible live.
- Context compaction becomes a reusable agent-repo primitive for any
  downstream long-running agent, not an LLM-Wiki-specific hack.
- Cost: one more provider call per compaction cycle (bounded by the
  maintenance budget/profile ladder) and a new persisted state surface
  (rolling summaries) that must respect retention/ACL rules.
- Single-worker deployments are production-ready once Phase A/B land with
  the fencing gate above; multi-worker deployments require the lease to be
  implemented and tested before the reasoning lane may be enabled.
- Phase B depends on the two prerequisites above; Phase A can proceed
  immediately in the agent repo.
