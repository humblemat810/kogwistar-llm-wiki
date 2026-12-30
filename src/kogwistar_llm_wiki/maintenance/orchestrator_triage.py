"""Deterministic triage rules for the maintenance orchestrator worker.

The orchestrator inspects recent knowledge activity, retrieval-difficulty
signals, and durable parse-session state, then issues bounded maintenance
tasks (parse retries, finer-region reparses, crosslink curation) with prompt
guidance, quotas, and time limits. This module is pure: every decision is a
function of the supplied snapshot, so the frozen unit batch can pin it without
an engine, a provider, or a clock.
"""
from __future__ import annotations

from dataclasses import dataclass, field

PARSE_RETRY_KIND = "document_parse_graph"
REPARSE_REGION_KIND = "document_reparse_region"
CROSSLINK_CURATION_KIND = "document_propose_crosslinks"

_FAILED_PHASES = frozenset({"failed", "review_required"})
_PARSE_PRIORITY = {
    "failed": 0,
    "review_required": 0,
    "parse_coverage_below_threshold": 1,
    "retrieval_insufficient": 2,
    "parse_session_in_progress": 3,
}


@dataclass(frozen=True, slots=True)
class OrchestratorRevision:
    """Immutable identity of the source revision a task may target."""

    source_revision_id: str
    source_digest: str
    revision_document_id: str


@dataclass(frozen=True, slots=True)
class SourceTriageSnapshot:
    """Everything the triage rules may know about one logical source."""

    source_document_id: str
    operation_mode: str = ""
    raw_text_length: int = 0
    revision: OrchestratorRevision | None = None
    session_phase: str | None = None
    session_id: str | None = None
    active_session_id: str | None = None
    pending_frontier_items: int = 0
    active_view_coverage: float | None = None
    uncovered_region: tuple[int, int] | None = None
    redirected: bool = False
    last_activity_ms: int = 0


@dataclass(frozen=True, slots=True)
class RetrievalGap:
    """One recorded retrieval turn that ended without sufficient evidence."""

    source_document_id: str | None
    insufficiency_reason: str
    created_at_ms: int = 0


@dataclass(frozen=True, slots=True)
class OrchestratorTriageInput:
    """Bounded snapshot handed to :func:`triage_maintenance_work`."""

    sources: tuple[SourceTriageSnapshot, ...] = ()
    retrieval_gaps: tuple[RetrievalGap, ...] = ()
    recent_change_count: int = 0


@dataclass(frozen=True, slots=True)
class OrchestratorTask:
    """One bounded maintenance task the orchestrator decided to issue."""

    kind: str
    source_document_id: str
    reason: str
    prompt_guidance: str
    budgets: dict[str, int]
    time_limit_seconds: float
    quota: dict[str, int] = field(default_factory=dict)
    region: tuple[int, int] | None = None
    target_ids: tuple[str, ...] = ()


@dataclass(frozen=True, slots=True)
class OrchestratorSkip:
    """One source the orchestrator inspected but deliberately left alone."""

    source_document_id: str
    reason: str


@dataclass(frozen=True, slots=True)
class OrchestratorTriageReport:
    """Deterministic outcome of one triage pass."""

    tasks: tuple[OrchestratorTask, ...] = ()
    skipped: tuple[OrchestratorSkip, ...] = ()
    recent_change_count: int = 0


def _parse_prompt_guidance(snapshot: SourceTriageSnapshot, reason: str) -> str:
    return (
        f"Orchestrator triage for source {snapshot.source_document_id}: {reason}. "
        "Focus extraction on the uncovered or failed region first; keep every "
        "claim grounded in the source text and preserve provenance."
    )


def _coverage_prompt_guidance(snapshot: SourceTriageSnapshot) -> str:
    region = snapshot.uncovered_region
    region_text = (
        f"characters {region[0]}..{region[1]}" if region is not None else "the uncovered tail"
    )
    return (
        f"Orchestrator triage for source {snapshot.source_document_id}: the active "
        f"parse view covers only {snapshot.active_view_coverage:.0%} of the source. "
        f"Reparse the largest uncovered region ({region_text}) so curation sees "
        "finer-grained evidence."
    )


def _crosslink_prompt_guidance(
    snapshot: SourceTriageSnapshot, gaps: tuple[RetrievalGap, ...]
) -> str:
    reasons = sorted({gap.insufficiency_reason for gap in gaps if gap.insufficiency_reason})
    reason_text = "; ".join(reasons) if reasons else "repeated insufficient retrieval"
    return (
        f"Orchestrator triage for source {snapshot.source_document_id}: recent "
        f"retrieval turns cited this source's evidence and ended insufficient "
        f"({reason_text}). Propose crosslinks that connect the cited concepts so "
        "future queries can reach them; never mutate accepted evidence."
    )


def triage_maintenance_work(
    triage_input: OrchestratorTriageInput,
    *,
    max_tasks: int,
    min_parse_coverage: float,
    max_llm_calls_per_task: int,
    task_time_limit_seconds: float,
) -> OrchestratorTriageReport:
    """Decide which bounded maintenance tasks to issue for one workspace.

    Priority order is fixed: failed and review-required parse sessions share
    the top class, then coarse parse coverage, then retrieval-insufficiency
    curation, then in-progress continuation. Within a priority, the most
    recently active source wins.
    Redirected sources are never given parse or curation work. One task per
    (kind, source) pair; at most ``max_tasks`` tasks are returned.
    """

    candidates: list[tuple[int, int, str, OrchestratorTask]] = []
    skipped: list[OrchestratorSkip] = []
    gaps_by_source: dict[str, list[RetrievalGap]] = {}
    for gap in triage_input.retrieval_gaps:
        if gap.source_document_id:
            gaps_by_source.setdefault(gap.source_document_id, []).append(gap)

    seen_sources: set[str] = set()
    for snapshot in sorted(
        triage_input.sources,
        key=lambda item: (-int(item.last_activity_ms), item.source_document_id),
    ):
        source_id = snapshot.source_document_id
        if not source_id or source_id in seen_sources:
            continue
        seen_sources.add(source_id)

        if snapshot.redirected:
            skipped.append(OrchestratorSkip(source_id, "projection_redirected"))
            continue
        if snapshot.revision is None:
            skipped.append(OrchestratorSkip(source_id, "source_revision_missing"))
            continue

        phase = str(snapshot.session_phase or "")
        if phase in _FAILED_PHASES:
            is_failure = phase == "failed"
            reason = "parse_session_failed" if is_failure else "parse_review_required"
            candidates.append(
                (
                    _PARSE_PRIORITY["failed"] if is_failure else _PARSE_PRIORITY["review_required"],
                    -int(snapshot.last_activity_ms),
                    source_id,
                    OrchestratorTask(
                        kind=PARSE_RETRY_KIND,
                        source_document_id=source_id,
                        reason=reason,
                        prompt_guidance=_parse_prompt_guidance(snapshot, reason),
                        budgets={"max_llm_calls": int(max_llm_calls_per_task)},
                        time_limit_seconds=float(task_time_limit_seconds),
                        quota={"max_items": 1},
                        target_ids=(
                            (snapshot.active_session_id or snapshot.session_id,)
                            if (snapshot.active_session_id or snapshot.session_id)
                            else ()
                        ),
                    ),
                )
            )
        elif phase and phase != "parsed_graph_persisted" and int(snapshot.pending_frontier_items) > 0:
            reason = "parse_session_in_progress"
            candidates.append(
                (
                    _PARSE_PRIORITY[reason],
                    -int(snapshot.last_activity_ms),
                    source_id,
                    OrchestratorTask(
                        kind=PARSE_RETRY_KIND,
                        source_document_id=source_id,
                        reason=reason,
                        prompt_guidance=_parse_prompt_guidance(snapshot, reason),
                        budgets={"max_llm_calls": int(max_llm_calls_per_task)},
                        time_limit_seconds=float(task_time_limit_seconds),
                        quota={"max_items": int(snapshot.pending_frontier_items)},
                        target_ids=(
                            (snapshot.active_session_id or snapshot.session_id,)
                            if (snapshot.active_session_id or snapshot.session_id)
                            else ()
                        ),
                    ),
                )
            )
        elif phase == "parsed_graph_persisted":
            coverage = snapshot.active_view_coverage
            if (
                coverage is not None
                and float(coverage) < float(min_parse_coverage)
                and int(snapshot.raw_text_length) > 0
            ):
                reason = "parse_coverage_below_threshold"
                candidates.append(
                    (
                        _PARSE_PRIORITY[reason],
                        -int(snapshot.last_activity_ms),
                        source_id,
                        OrchestratorTask(
                            kind=REPARSE_REGION_KIND,
                            source_document_id=source_id,
                            reason=reason,
                            prompt_guidance=_coverage_prompt_guidance(snapshot),
                            budgets={"max_llm_calls": int(max_llm_calls_per_task)},
                            time_limit_seconds=float(task_time_limit_seconds),
                            quota={"max_items": 1},
                            region=snapshot.uncovered_region,
                            target_ids=(snapshot.session_id,) if snapshot.session_id else (),
                        ),
                    )
                )

        source_gaps = tuple(gaps_by_source.get(source_id, ()))
        if source_gaps:
            reason = f"retrieval_insufficient:{source_gaps[0].insufficiency_reason}"
            candidates.append(
                (
                    _PARSE_PRIORITY["retrieval_insufficient"],
                    -int(snapshot.last_activity_ms),
                    source_id,
                    OrchestratorTask(
                        kind=CROSSLINK_CURATION_KIND,
                        source_document_id=source_id,
                        reason=reason,
                        prompt_guidance=_crosslink_prompt_guidance(snapshot, source_gaps),
                        budgets={"max_llm_calls": int(max_llm_calls_per_task)},
                        time_limit_seconds=float(task_time_limit_seconds),
                        quota={"max_items": len(source_gaps)},
                    ),
                )
            )

    candidates.sort(key=lambda item: (item[0], item[1], item[2]))
    tasks: list[OrchestratorTask] = []
    issued_pairs: set[tuple[str, str]] = set()
    for _, _, _, task in candidates:
        pair = (task.kind, task.source_document_id)
        if pair in issued_pairs:
            continue
        issued_pairs.add(pair)
        tasks.append(task)
        if len(tasks) >= max(0, int(max_tasks)):
            break
    return OrchestratorTriageReport(
        tasks=tuple(tasks),
        skipped=tuple(skipped),
        recent_change_count=int(triage_input.recent_change_count),
    )


__all__ = [
    "CROSSLINK_CURATION_KIND",
    "OrchestratorRevision",
    "OrchestratorSkip",
    "OrchestratorTask",
    "OrchestratorTriageInput",
    "OrchestratorTriageReport",
    "PARSE_RETRY_KIND",
    "REPARSE_REGION_KIND",
    "RetrievalGap",
    "SourceTriageSnapshot",
    "triage_maintenance_work",
]
