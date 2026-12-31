"""Orchestrator triage strategy for the maintenance worker.

The orchestrator job is a read-only scheduler: it inspects recent knowledge
activity, retrieval-difficulty history, and durable parse-session state, then
enqueues bounded child jobs (parse retries, targeted reparses, crosslink
curation) through the same durable job queue every other maintenance kind
uses. It never mutates the graph itself and never replaces the ingest path:
MCP/CLI ingests keep enqueueing their own parse jobs unchanged.
"""
from __future__ import annotations

import logging
from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path

from kogwistar.engine_core.jobs import JobQueueItem
from kogwistar.id_provider import stable_id

from ..configuration.workspace import WorkspaceNamespaces
from ..parsing.parse_session_store import ParseSessionStore
from ..parsing.parse_views import ParseFrontierStatus, ParseViewStore
from ..utils import _temporary_namespace
from ..workbench.investigation_history import InvestigationHistoryService
from .compaction import read_recent_change_events
from .maintenance_guards import required_stage_for_maintenance
from .maintenance_strategies import MaintenanceJobExecutionContext, MaintenanceWorkerLike
from .orchestrator_triage import (
    CROSSLINK_CURATION_KIND,
    PARSE_RETRY_KIND,
    REPARSE_REGION_KIND,
    OrchestratorRevision,
    OrchestratorTask,
    OrchestratorTriageInput,
    OrchestratorSkip,
    RetrievalGap,
    SourceTriageSnapshot,
    triage_maintenance_work,
)

logger = logging.getLogger(__name__)

_SOURCE_SCAN_LIMIT = 500
_CURATED_SCAN_LIMIT = 500


@dataclass(frozen=True, slots=True)
class _OrchestratorSettings:
    max_tasks_per_cycle: int
    min_parse_coverage: float
    retrieval_limit: int
    recent_change_limit: int
    oplog_path: str | None
    max_llm_calls_per_task: int
    task_time_limit_seconds: float


def _orchestrator_settings(payload: Mapping[str, object]) -> _OrchestratorSettings:
    raw = payload.get("orchestrator")
    settings = dict(raw) if isinstance(raw, Mapping) else {}

    def _int(key: str, default: int) -> int:
        value = settings.get(key)
        if isinstance(value, bool) or value is None:
            return default
        try:
            return int(value)
        except (TypeError, ValueError):
            return default

    def _float(key: str, default: float) -> float:
        value = settings.get(key)
        if isinstance(value, bool) or value is None:
            return default
        try:
            return float(value)
        except (TypeError, ValueError):
            return default

    oplog_path = settings.get("oplog_path")
    return _OrchestratorSettings(
        max_tasks_per_cycle=_int("max_tasks_per_cycle", 5),
        min_parse_coverage=_float("min_parse_coverage", 0.6),
        retrieval_limit=_int("retrieval_limit", 50),
        recent_change_limit=_int("recent_change_limit", 200),
        oplog_path=str(oplog_path).strip() if oplog_path else None,
        max_llm_calls_per_task=_int("max_llm_calls_per_task", 8),
        task_time_limit_seconds=_float("task_time_limit_seconds", 600.0),
    )


def _node_id(node: object) -> str:
    getter = getattr(node, "safe_get_id", None)
    if callable(getter):
        return str(getter())
    return str(getattr(node, "id", "") or "")


def _node_metadata(node: object) -> dict[str, object]:
    raw = getattr(node, "metadata", None)
    return dict(raw) if isinstance(raw, Mapping) else {}


def _coverage_and_gap(
    selections: object, raw_text_length: int
) -> tuple[float | None, tuple[int, int] | None]:
    regions: list[tuple[int, int]] = []
    for selection in selections or ():
        region = getattr(selection, "region", None)
        start = getattr(region, "start_char", None)
        end = getattr(region, "end_char", None)
        if isinstance(start, int) and isinstance(end, int) and end > start:
            regions.append((start, end))
    if raw_text_length <= 0:
        return None, None
    regions.sort()
    covered = sum(end - start for start, end in regions)
    coverage = max(0.0, min(1.0, covered / float(raw_text_length)))
    largest_gap: tuple[int, int] | None = None
    largest_size = 0
    cursor = 0
    for start, end in regions:
        if start - cursor > largest_size:
            largest_size = start - cursor
            largest_gap = (cursor, start)
        cursor = max(cursor, end)
    if raw_text_length - cursor > largest_size:
        largest_gap = (cursor, raw_text_length)
    return coverage, largest_gap


class MaintenanceOrchestratorWorkerMixin(MaintenanceWorkerLike):
    """Inspect workspace state and issue bounded follow-up maintenance jobs."""

    def _handle_orchestrator_triage(self, ctx: MaintenanceJobExecutionContext) -> None:
        """Run one read-only triage pass and enqueue the decided tasks."""
        try:
            settings = _orchestrator_settings(ctx.payload)
            triage_input, snapshots = self._build_orchestrator_triage_input(
                ctx, settings
            )
            report = triage_maintenance_work(
                triage_input,
                max_tasks=settings.max_tasks_per_cycle,
                min_parse_coverage=settings.min_parse_coverage,
                max_llm_calls_per_task=settings.max_llm_calls_per_task,
                task_time_limit_seconds=settings.task_time_limit_seconds,
            )
            enqueued, skipped = self._enqueue_orchestrator_tasks(
                ctx, report.tasks, snapshots
            )
            self._emit_trace(
                "maintenance_orchestrator_triage_complete",
                workspace_id=ctx.workspace_id,
                job_id=ctx.job_id,
                source_count=len(triage_input.sources),
                recent_change_count=report.recent_change_count,
                task_count=len(report.tasks),
                enqueued_count=len(enqueued),
                enqueued_job_ids=[str(job_id) for job_id in enqueued],
                skipped=[
                    {"source_document_id": skip.source_document_id, "reason": skip.reason}
                    for skip in list(report.skipped) + list(skipped)
                ],
            )
            if ctx.job_id:
                self._acknowledge_job(ctx)
        except Exception as exc:
            if self._claim_lost.is_set():
                self._emit_stale_claim_discarded(
                    ctx, reason="claim_lost_during_orchestrator_triage"
                )
                return
            self._emit_trace(
                "maintenance_orchestrator_triage_failed",
                workspace_id=ctx.workspace_id,
                job_id=ctx.job_id,
                error_type=type(exc).__name__,
                error=str(exc),
            )
            if ctx.job_id:
                self._retry_or_fail_maintenance_job(
                    ctx.job,
                    exc,
                    workspace_id=ctx.workspace_id,
                    maintenance_kind=ctx.maintenance_kind,
                )

    def _build_orchestrator_triage_input(
        self,
        ctx: MaintenanceJobExecutionContext,
        settings: _OrchestratorSettings,
    ) -> tuple[OrchestratorTriageInput, dict[str, SourceTriageSnapshot]]:
        workspace_id = ctx.workspace_id
        ns = WorkspaceNamespaces(workspace_id)

        recent_change_count = 0
        if settings.oplog_path:
            events = read_recent_change_events(
                Path(settings.oplog_path),
                since_seq=0,
                limit=settings.recent_change_limit,
            )
            recent_change_count = len(events)

        curated_nodes_by_id: dict[str, dict[str, object]] = {}
        active_by_source: dict[str, int] = {}
        redirected_by_source: dict[str, int] = {}
        try:
            with _temporary_namespace(self.engines.kg, ns.curated_kg_space):
                curated_nodes = list(
                    self.engines.kg.read.get_nodes(
                        limit=_CURATED_SCAN_LIMIT,
                        # The admission rule below already requires this
                        # ``workspace_id``, so naming it in the read is
                        # behaviour-preserving and stops the limit from being
                        # consumed by rows triage would discard anyway.
                        where={"workspace_id": workspace_id},
                    )
                )
        except Exception as exc:
            logger.warning("Orchestrator curated scan degraded: %s", exc)
            curated_nodes = []
        for node in curated_nodes:
            metadata = _node_metadata(node)
            if str(metadata.get("workspace_id") or "") != workspace_id:
                continue
            node_id = _node_id(node)
            if node_id:
                curated_nodes_by_id[node_id] = metadata
            source_id = str(metadata.get("source_document_id") or "")
            if not source_id:
                continue
            lifecycle_status = str(metadata.get("lifecycle_status") or "")
            if lifecycle_status == "tombstoned" and metadata.get("redirect_to_id"):
                redirected_by_source[source_id] = redirected_by_source.get(source_id, 0) + 1
            else:
                active_by_source[source_id] = active_by_source.get(source_id, 0) + 1

        retrieval_gaps = self._collect_retrieval_gaps(
            ctx, settings, curated_nodes_by_id
        )

        session_store = ParseSessionStore(
            self.engines.conversation.meta_sqlite, workspace_id=workspace_id
        )
        view_store = ParseViewStore(
            self.engines.conversation.meta_sqlite, workspace_id=workspace_id
        )
        snapshots: dict[str, SourceTriageSnapshot] = {}
        try:
            with _temporary_namespace(self.engines.kg, ns.source_space):
                source_nodes = list(
                    self.engines.kg.read.get_nodes(
                        limit=_SOURCE_SCAN_LIMIT,
                        where={"workspace_id": workspace_id},
                    )
                )
        except Exception as exc:
            logger.warning("Orchestrator source scan degraded: %s", exc)
            source_nodes = []
        best_by_source: dict[str, tuple[tuple[int, str], dict[str, object], object]] = {}
        for node in source_nodes:
            metadata = _node_metadata(node)
            if str(metadata.get("workspace_id") or "") != workspace_id:
                continue
            if metadata.get("graph_space") != "source" and metadata.get(
                "artifact_kind"
            ) != "source_revision":
                continue
            source_id = str(
                metadata.get("logical_source_document_id")
                or metadata.get("source_document_id")
                or ""
            ).strip()
            if not source_id:
                continue
            try:
                created_at_ms = int(metadata.get("created_at_ms") or 0)
            except (TypeError, ValueError):
                created_at_ms = 0
            revision_document_id = str(metadata.get("revision_document_id") or "")
            sort_key = (created_at_ms, revision_document_id)
            current = best_by_source.get(source_id)
            if current is None or sort_key > current[0]:
                best_by_source[source_id] = (sort_key, metadata, node)

        for source_id, (_, metadata, node) in best_by_source.items():
            raw_text = metadata.get("source_raw_text")
            if not isinstance(raw_text, str):
                raw_text = str(getattr(node, "content", "") or "")
            revision_document_id = str(metadata.get("revision_document_id") or "")
            revision = (
                OrchestratorRevision(
                    source_revision_id=str(
                        metadata.get("source_revision_id") or _node_id(node)
                    ),
                    source_digest=str(metadata.get("source_digest") or ""),
                    revision_document_id=revision_document_id or source_id,
                )
                if metadata.get("source_digest")
                else None
            )
            phase: str | None = None
            session_id: str | None = None
            active_session_id: str | None = None
            pending_frontier_items = 0
            last_activity_ms = 0
            try:
                sessions = session_store.list_for_source(source_id)
            except Exception as exc:
                logger.warning(
                    "Orchestrator parse-session scan degraded for %s: %s", source_id, exc
                )
                sessions = []
            if sessions:
                session, frontier, _version = sessions[0]
                phase = str(getattr(session.phase, "value", session.phase))
                session_id = str(session.session_id)
                pending_frontier_items = sum(
                    1
                    for item in frontier
                    if str(getattr(item.status, "value", item.status))
                    == str(ParseFrontierStatus.PENDING)
                )
                try:
                    last_activity_ms = int(session.last_progress_at.timestamp() * 1000)
                except (AttributeError, OSError, ValueError):
                    last_activity_ms = 0
            try:
                active_session_id = session_store.active_session_id(source_id)
            except Exception:
                active_session_id = None
            coverage: float | None = None
            uncovered_region: tuple[int, int] | None = None
            try:
                view = view_store.get(source_id)
            except Exception:
                view = None
            if view is not None:
                coverage, uncovered_region = _coverage_and_gap(
                    view.selections, len(raw_text)
                )
            created_at_ms = 0
            try:
                created_at_ms = int(metadata.get("created_at_ms") or 0)
            except (TypeError, ValueError):
                created_at_ms = 0
            snapshots[source_id] = SourceTriageSnapshot(
                source_document_id=source_id,
                operation_mode=str(metadata.get("operation_mode") or ""),
                raw_text_length=len(raw_text),
                revision=revision,
                session_phase=phase,
                session_id=session_id,
                active_session_id=active_session_id,
                pending_frontier_items=pending_frontier_items,
                active_view_coverage=coverage,
                uncovered_region=uncovered_region,
                redirected=(
                    redirected_by_source.get(source_id, 0) > 0
                    and active_by_source.get(source_id, 0) == 0
                ),
                last_activity_ms=max(last_activity_ms, created_at_ms),
            )
        return (
            OrchestratorTriageInput(
                sources=tuple(snapshots.values()),
                retrieval_gaps=tuple(retrieval_gaps),
                recent_change_count=recent_change_count,
            ),
            snapshots,
        )

    def _collect_retrieval_gaps(
        self,
        ctx: MaintenanceJobExecutionContext,
        settings: _OrchestratorSettings,
        curated_nodes_by_id: Mapping[str, Mapping[str, object]],
    ) -> list[RetrievalGap]:
        try:
            records = InvestigationHistoryService(self.engines).query(
                workspace_id=ctx.workspace_id,
                session_id=None,
                limit=settings.retrieval_limit,
            )
        except Exception as exc:
            logger.warning("Orchestrator retrieval scan degraded: %s", exc)
            return []
        gaps: list[RetrievalGap] = []
        for record in records:
            reason = str(record.insufficiency_reason or "").strip()
            if not reason:
                continue
            sources = {
                str(curated_nodes_by_id.get(entity_id, {}).get("source_document_id") or "")
                for entity_id in record.cited_entity_ids
            }
            sources.discard("")
            gaps.append(
                RetrievalGap(
                    source_document_id=next(iter(sorted(sources))) if len(sources) == 1 else None,
                    insufficiency_reason=reason,
                    created_at_ms=int(record.created_at_ms),
                )
            )
        return gaps

    def _queued_task_fingerprints(self, ctx: MaintenanceJobExecutionContext) -> set[tuple[str, str]]:
        ns = WorkspaceNamespaces(ctx.workspace_id)
        jobs = self.engines.conversation.jobs
        queued: list[JobQueueItem] = [
            *jobs.list(namespace=ns.maintenance_jobs, status="PENDING", limit=100),
            *jobs.list(namespace=ns.maintenance_jobs, status="DOING", limit=100),
        ]
        fingerprints: set[tuple[str, str]] = set()
        for job in queued:
            payload = job.payload
            if not isinstance(payload, Mapping):
                continue
            kind = str(payload.get("maintenance_kind") or "")
            source_id = str(payload.get("source_document_id") or "")
            if kind and source_id:
                fingerprints.add((kind, source_id))
        return fingerprints

    def _terminal_job_ids(self, ctx: MaintenanceJobExecutionContext) -> set[str]:
        """Job ids already in a terminal state (DONE/FAILED) for this workspace.

        The orchestrator reuses a deterministic child job id keyed on
        (workspace, kind, source, reason). A prior child that already reached a
        terminal state must not be re-enqueued, otherwise the queue's pending-only
        coalesce path misses it and the insert collides on the primary key.
        """
        ns = WorkspaceNamespaces(ctx.workspace_id)
        jobs = self.engines.conversation.jobs
        terminal: set[str] = set()
        for status in ("DONE", "FAILED"):
            for job in jobs.list(namespace=ns.maintenance_jobs, status=status, limit=500):
                terminal.add(job.job_id)
        return terminal

    def _has_readiness(
        self,
        ctx: MaintenanceJobExecutionContext,
        *,
        source_document_id: str,
        source_revision_id: str,
        required_stage: str,
    ) -> bool:
        ns = WorkspaceNamespaces(ctx.workspace_id)
        with _temporary_namespace(self.engines.kg, ns.source_space):
            nodes = self.engines.kg.read.get_nodes(
                where={
                    "artifact_kind": "source_readiness",
                    "source_document_id": source_document_id,
                },
                limit=200,
            )
        for node in nodes:
            metadata = _node_metadata(node)
            if str(metadata.get("workspace_id") or "") != ctx.workspace_id:
                continue
            if str(metadata.get("source_revision_id") or "") != source_revision_id:
                continue
            if str(metadata.get("readiness_stage") or "") == required_stage:
                return True
        return False

    def _enqueue_orchestrator_tasks(
        self,
        ctx: MaintenanceJobExecutionContext,
        tasks: tuple[OrchestratorTask, ...],
        snapshots: Mapping[str, SourceTriageSnapshot],
    ) -> tuple[list[str], list[OrchestratorSkip]]:
        queued = self._queued_task_fingerprints(ctx)
        ns = WorkspaceNamespaces(ctx.workspace_id)
        enqueued: list[str] = []
        skipped: list[OrchestratorSkip] = []
        terminal_job_ids = self._terminal_job_ids(ctx)
        self.engines.conversation.jobs.require_available(enqueue=True)
        for task in tasks:
            snapshot = snapshots.get(task.source_document_id)
            if snapshot is None or snapshot.revision is None:
                skipped.append(
                    OrchestratorSkip(task.source_document_id, "source_revision_missing")
                )
                continue
            if (task.kind, task.source_document_id) in queued:
                skipped.append(OrchestratorSkip(task.source_document_id, "already_queued"))
                continue
            job_id = str(
                stable_id(
                    "kogwistar_llm_wiki.orchestrator_task",
                    ctx.workspace_id,
                    task.kind,
                    task.source_document_id,
                    task.reason,
                )
            )
            if job_id in terminal_job_ids:
                skipped.append(
                    OrchestratorSkip(task.source_document_id, "already_persisted")
                )
                continue
            if task.kind == REPARSE_REGION_KIND and not (
                snapshot.active_session_id
                and snapshot.pending_frontier_items > 0
            ):
                skipped.append(
                    OrchestratorSkip(
                        task.source_document_id, "reparse_session_unavailable"
                    )
                )
                continue
            required_stage = required_stage_for_maintenance(task.kind)
            if not self._has_readiness(
                ctx,
                source_document_id=task.source_document_id,
                source_revision_id=snapshot.revision.source_revision_id,
                required_stage=required_stage,
            ):
                skipped.append(
                    OrchestratorSkip(
                        task.source_document_id, f"readiness_missing:{required_stage}"
                    )
                )
                continue
            payload: dict[str, object] = {
                "workspace_id": ctx.workspace_id,
                "request_node_id": job_id,
                "source_document_id": task.source_document_id,
                "maintenance_kind": task.kind,
                "mode": "background",
                "maintenance_origin": "orchestrator_triage",
                "orchestrator_reason": task.reason,
                "orchestrator_prompt_guidance": task.prompt_guidance,
                "orchestrator_time_limit_seconds": task.time_limit_seconds,
                "orchestrator_quota": dict(task.quota),
                "objective": task.prompt_guidance,
                "source_revision_id": snapshot.revision.source_revision_id,
                "source_digest": snapshot.revision.source_digest,
                "revision_document_id": snapshot.revision.revision_document_id,
                "required_stage": required_stage,
                "budgets": dict(task.budgets),
                "maintenance_round": 0,
                "maintenance_max_rounds": 1,
                "authority_claims": None,
                "authority_required": False,
            }
            if task.kind in {PARSE_RETRY_KIND, REPARSE_REGION_KIND}:
                payload["parse_session_id"] = (
                    snapshot.active_session_id or snapshot.session_id
                )
                payload["parse_session_scope"] = "full"
                payload["durable_layered_parse"] = task.kind == PARSE_RETRY_KIND
                if task.region is not None:
                    payload["orchestrator_reparse_region"] = {
                        "start_char": task.region[0],
                        "end_char": task.region[1],
                    }
            if task.kind == CROSSLINK_CURATION_KIND:
                payload["selection_strategy"] = "orchestrator_retrieval_gap"
            self.engines.conversation.jobs.enqueue(
                job_id=job_id,
                namespace=ns.maintenance_jobs,
                entity_kind="maintenance_job",
                entity_id=task.source_document_id,
                job_kind=f"maintenance_job:{task.kind}",
                op="UPSERT",
                payload=payload,
            )
            queued.add((task.kind, task.source_document_id))
            enqueued.append(job_id)
        return enqueued, skipped


__all__ = ["MaintenanceOrchestratorWorkerMixin"]
