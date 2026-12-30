# ADR: Maintenance Orchestrator Triage Worker

```mermaid
flowchart TD
    DAEMON[Maintenance daemon poll loop] --> KNOB{orchestrator_enabled?}
    KNOB -->|no| SKIP[No triage job this cycle]
    KNOB -->|yes| INTERVAL{Interval elapsed and no triage job queued?}
    INTERVAL -->|no| SKIP
    INTERVAL -->|yes| ENQUEUE[Enqueue one bounded document_orchestrator_triage job]
    ENQUEUE --> WORKER[Maintenance worker claims job]
    WORKER --> SNAPSHOT[Read-only snapshot: source revisions, parse sessions, ParseViews, redirect tombstones, retrieval gaps, optional oplog count]
    SNAPSHOT --> RULES[Pure triage rules: priorities, dedupe, cap]
    RULES --> TASKS{Bounded child tasks}
    TASKS -->|failed or review session| RETRY[document_parse_graph retry with prompt guidance]
    TASKS -->|coarse coverage| REPARSE[document_reparse_region for uncovered span]
    TASKS -->|retrieval insufficiency| LINK[document_propose_crosslinks curation task]
    TASKS -->|nothing triageable| ACK[Acknowledge triage job, no child jobs]
    RETRY --> QUEUE[Maintenance job queue, background mode]
    REPARSE --> QUEUE
    LINK --> QUEUE
```

## Status

Implemented on branch `feat/orchestrator-triage-worker`. The frozen unit batch
(`tests/unit/test_maintenance_orchestrator.py`, 9 selectors) and the frozen
integration batch (`tests/integration/test_orchestrator_daemon_flow.py`,
4 selectors) pass locally. The worker is opt-in and off by default.

## Context

Two ingestion modes already exist and must keep working exactly as before:

1. **Passthrough mode** — pages are ingested raw and deterministically
   projected into the curated space without an LLM; a curation worker then
   improves them continuously under the prescribed recent-query / random /
   other ratios.
2. **Parse mode** — a parser worker projects documents into the curation
   workspace; curation workers discover work under the same ratios.

Neither mode had a component that looked *across* the workspace: nothing
noticed that a parse session had failed and stayed failed, that a parsed
document's active view covered only a fraction of its raw text, or that
repeated retrieval turns ended with insufficient evidence. Operators had to
discover these gaps by reading logs.

The orchestrator adds exactly one new concern: a **read-only scheduler** that
inspects recent knowledge activity and issues bounded child jobs. It does not
parse, curate, or mutate the graph itself.

## Decision

### 1. The orchestrator is a job, not a loop

The daemon enqueues at most one `document_orchestrator_triage` job per
interval (default 900 s) when `orchestrator_enabled` is true. The existing
maintenance worker executes it through
`OrchestratorTriageMaintenanceStrategy` →
`MaintenanceOrchestratorWorkerMixin._handle_orchestrator_triage`. This reuses
the durable job queue, claim/lease fencing, retry accounting, and trace
emission instead of inventing a parallel scheduling mechanism.

### 2. Triage rules are pure and frozen-tested

`src/kogwistar_llm_wiki/maintenance/orchestrator_triage.py` contains no engine
access. `triage_maintenance_work` is a pure function of a bounded snapshot
(`OrchestratorTriageInput`). Priority order:

| Priority | Reason | Child task kind |
|---|---|---|
| 0 | `parse_session_failed`, `parse_review_required` | `document_parse_graph` retry |
| 1 | `parse_coverage_below_threshold` | `document_reparse_region` for the uncovered span |
| 2 | `retrieval_insufficient:<reason>` | `document_propose_crosslinks` curation task |
| 3 | `parse_session_in_progress` continuation | `document_parse_graph` with pending-frontier quota |

Within a priority class the most recently active source wins. Failed and
review-required sessions share priority 0 because both mean "this parse needs
attention now". Redirected sources are skipped (`projection_redirected`),
sources without a revision are skipped (`source_revision_missing`), duplicate
sources dedupe to one candidate, and at most `orchestrator_max_tasks_per_cycle`
(default 5) tasks are issued per cycle.

### 3. Every child task is bounded and carries guidance

Each `OrchestratorTask` carries `prompt_guidance` (natural-language instructions
for the child worker), `budgets` (`max_llm_calls`, default 8 per task),
`time_limit_seconds` (default 600 s), and a `quota` (item count or region).
Child jobs are enqueued in `background` mode with
`maintenance_origin="orchestrator_triage"` and stable job ids so a repeated
triage cannot fan out unboundedly. The triage job itself is acknowledged after
running, whether or not it issued children.

### 4. Detection signals are read-only and best-effort

The worker reads: source-revision nodes in the source space (best revision per
logical source), durable `ParseSessionStore` state, `ParseViewStore` coverage
with the uncovered region, curated-space redirect tombstones, retrieval
insufficiency records via `InvestigationHistoryService`, and an optional recent
change-event count when `orchestrator_oplog_path` is configured. A failure in
any optional signal degrades that signal only; the triage still runs on the
remaining evidence, and a hard failure is traced as
`maintenance_orchestrator_triage_failed` with retry/fail semantics.

### 5. Hot-reloadable knob

`orchestrator_enabled` and all sibling knobs live in `MaintenanceControlState`
and are re-read from `control.get()` on every daemon poll, so they can be
changed at runtime (control socket, `control.json`, or the
`LLM_WIKI_MAINTENANCE_ORCHESTRATOR_*` environment variables at startup)
without restarting the container.

### 6. Behavior Python-owned, contract surfaces mirrored in Rust

The orchestrator composes existing maintenance strategies and the core job
queue. Scheduling, daemon enqueue, and engine reads stay Python-owned
(`worker_orchestrator.py`, `maintenance_daemon.py`). Following the repository
convention that the Rust port mirrors the Python contract surfaces (each Rust
item doc-comments the Python function/class/protocol it follows), the Rust
port mirrors:

- `maintenance_policy.rs`: `ORCHESTRATOR_WORKFLOW_ID`,
  `ORCHESTRATOR_MAINTENANCE_KINDS`, and the `OrchestratorTriage` routing arm
  of `workflow_id_for_maintenance_kind`.
- `maintenance_strategies.rs`: `MaintenanceStrategyKind::OrchestratorTriage`
  in the same registry position as the Python
  `OrchestratorTriageMaintenanceStrategy`.
- `maintenance_control.rs`: the nine `orchestrator_*` knobs on
  `MaintenanceControlState`, including defaults, `LLM_WIKI_MAINTENANCE_ORCHESTRATOR_*`
  environment fallbacks, bounds, and `changed_with_clock` updates.
- `maintenance_orchestrator.rs`: the pure triage rules
  (`triage_maintenance_work` and its snapshot/task types) mirroring
  `maintenance/orchestrator_triage.py`, so downstream Rust consumers see the
  same deterministic task decisions.

The orchestrator's child tasks are plain maintenance jobs the existing Rust
worker strategies understand; no new graph-write primitive is introduced.

## Non-goals

- **No change to ingestion-mode behaviour.** Mode 1 (passthrough) and Mode 2
  (parse-then-curate) keep their own enqueue paths. An MCP ingest still
  enqueues its own parse job; the orchestrator never replaces that.
- **No change to curation ratios.** The prescribed recent-query / random /
  other mix stays in the curation workers.
- **No graph mutation by the orchestrator.** It only reads and enqueues.
- **No new provider calls by the orchestrator itself.** The triage job runs
  with `budgets.max_llm_calls == 0`; all LLM spend happens inside the bounded
  child tasks.
- **No cross-workspace scheduling.** One daemon, one workspace, one triage
  queue.

## Consequences

- Operators get automatic detection of stuck parses, coarse coverage, and
  retrieval gaps without reading logs.
- The default-off knob means existing deployments are unaffected until they
  opt in.
- The pure-rules module keeps the decision logic frozen-testable without an
  engine, a provider, or a clock.
- Future work (not claimed here): orchestrator-driven re-parse generation
  fencing beyond the existing parse-generation machinery, and exposing triage
  reports through MCP.
