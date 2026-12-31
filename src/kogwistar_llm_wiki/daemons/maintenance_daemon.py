"""Maintenance daemon lifecycle and polling loop."""

from __future__ import annotations

import logging
import os
import time
import threading
import uuid
import json
from pathlib import Path
from collections.abc import Mapping
from typing import Protocol

from kg_doc_parser.workflow_ingest.providers import WorkflowProviderSettings
from kogwistar.engine_core import RecoveryReport
from kogwistar.id_provider import stable_id

from ..configuration.workspace import WorkspaceNamespaces
from ..daemons.maintenance_budget import MaintenanceBudgetMixin
from ..curation_guideline import CurationGuidelineStore, PromptGuidance
from ..maintenance.compaction import detect_compaction_clusters
from ..maintenance.maintenance_control import (
    MaintenanceControl,
    MaintenanceControlState,
)
from ..maintenance.maintenance_strategies import (
    MaintenanceContextLimitSink,
    MaintenanceTraceSink,
    MaintenanceUsageSink,
)
from ..models import NamespaceEngines
from ..otel import LlmWikiTelemetry
from ..providers.role_config import provider_config_summary
from ..utils import _temporary_namespace
from ..worker import MaintenanceWorker
from .runtime_support import (
    _core_startup_recovery,
    _declare_service_health,
    _heartbeat_service_health,
    _log_startup_recovery,
    _stop_service_health,
)

logger = logging.getLogger(__name__)


class ProviderResolver(Protocol):
    """Resolve the provider settings used by a maintenance worker."""

    def __call__(self) -> WorkflowProviderSettings: ...




class WorkerFactory(Protocol):
    """Construct a maintenance worker with injected runtime dependencies."""

    def __call__(
        self,
        engines: NamespaceEngines,
        *,
        provider_settings: WorkflowProviderSettings,
        fair_scheduling: bool,
        trace_sink: MaintenanceTraceSink,
        usage_sink: MaintenanceUsageSink,
        context_limit_sink: MaintenanceContextLimitSink,
        prompt_guidance: PromptGuidance | None,
    ) -> MaintenanceWorker: ...


def _state_int(value: object) -> int:
    if isinstance(value, bool):
        return 0
    if isinstance(value, (int, float, str)):
        return int(value)
    return 0


def _state_strings(value: object) -> set[str]:
    if not isinstance(value, (list, tuple, set, frozenset)):
        return set()
    return {str(item) for item in value if str(item).strip()}


class MaintenanceDaemonRuntime(MaintenanceBudgetMixin):
    """Poll and drain maintenance jobs with injected construction seams."""

    def __init__(
        self,
        engines: NamespaceEngines,
        workspace_id: str,
        poll_interval: float = 10.0,
        *,
        data_dir: str | os.PathLike[str] | None = None,
        background_interval: float = 600.0,
        worker_factory: WorkerFactory = MaintenanceWorker,
        provider_resolver: ProviderResolver,
    ) -> None:
        self.engines = engines
        self.workspace_id = workspace_id
        self.poll_interval = poll_interval
        self.background_interval = max(1.0, float(background_interval))
        self.control = MaintenanceControl(data_dir) if data_dir else None
        # ADR step 2: per-workspace advisory curation guideline store. Reads
        # are per job, so guideline updates apply without restarting the daemon.
        self.prompt_guidance = CurationGuidelineStore(data_dir) if data_dir else None
        self.control_state = self.control.get() if self.control else MaintenanceControlState()
        self._background_state_path = (
            Path(data_dir) / "maintenance" / "background_state.json" if data_dir else None
        )
        self._background_state = self._load_background_state()
        self._last_background_cycle_at_ms = _state_int(
            self._background_state.get("last_cycle_at_ms")
        )
        self._cycle_number = _state_int(self._background_state.get("cycle_number"))
        self._recent_background_ids = _state_strings(
            self._background_state.get("recent_candidate_ids")
        )
        self._last_orchestrator_cycle_at_ms = _state_int(
            self._background_state.get("last_orchestrator_cycle_at_ms")
        )
        self._budget_state_path = (
            Path(data_dir) / "maintenance" / "budget_state.json" if data_dir else None
        )
        self._budget_state = self._load_budget_state()
        self._empty_poll_streak = 0
        self._last_profile_reason = "configured"
        self._active_profile_level: str | None = None
        self._recorded_usage_attempts = _state_strings(
            self._budget_state.get("usage_attempt_ids")
        )
        self.provider_settings = provider_resolver()
        self.telemetry = LlmWikiTelemetry.from_environment()
        self._worker = worker_factory(
            engines,
            provider_settings=self.provider_settings,
            fair_scheduling=bool(self._effective_profile_ladder(self.control_state)),
            trace_sink=self.telemetry.instrument_event,
            usage_sink=self._record_profile_usage,
            context_limit_sink=self._stop_for_context_limit,
            prompt_guidance=self.prompt_guidance,
        )
        self._stop_event = threading.Event()
        self._instance_id = f"maintenance-{uuid.uuid4().hex}"

    def _stop_service_health(self) -> None:
        """Stop the daemon health record using the shared runtime helper."""

        _stop_service_health(
            self.engines,
            workspace_id=self.workspace_id,
            service_kind="maintenance_daemon",
            instance_id=self._instance_id,
        )

    def _apply_control_to_worker(self) -> None:
        """Push the current control state onto the live worker between polls."""

        self._worker.request_enabled = self.control_state.request_enabled
        self._worker.background_enabled = self.control_state.background_enabled
        self._worker.fair_scheduling = bool(self._effective_profile_ladder(self.control_state))
        self._worker.maintenance_call_interval_ms = max(
            0,
            int(self.control_state.maintenance_call_interval_ms),
        )
        self._worker.maintenance_job_cooldown_ms = max(
            0,
            int(self.control_state.maintenance_job_cooldown_ms),
        )

    def _apply_interval_overrides(self) -> None:
        """Apply live cadence overrides from control state, if present."""

        poll = self.control_state.poll_interval_seconds
        if poll is not None:
            self.poll_interval = max(0.5, float(poll))
        background = self.control_state.background_interval_seconds
        if background is not None:
            self.background_interval = max(1.0, float(background))

    def _stop_for_context_limit(self) -> None:
        """Persistently stop all maintenance modes when the model cannot fit a request."""

        if self.control is not None:
            self.control_state = self.control.update(
                request_enabled=False,
                background_enabled=False,
                status_reason="blocked_context_window",
                actor="maintenance-context-guard",
            )
        else:
            self.control_state = self.control_state.changed(
                request_enabled=False,
                background_enabled=False,
                status_reason="blocked_context_window",
                updated_by="maintenance-context-guard",
            )
        self._worker.request_enabled = False
        self._worker.background_enabled = False

    def stop(self) -> None:
        """Signal the daemon to exit after the current poll cycle."""
        self._stop_event.set()

    def recover_startup_state(self) -> RecoveryReport:
        _declare_service_health(
            self.engines,
            workspace_id=self.workspace_id,
            service_kind="maintenance_daemon",
            instance_id=self._instance_id,
            deterministic=False,
            llm_assisted=True,
            operator_tags=["maintenance", "distillation", "execution_wisdom"],
            config_metadata={
                "provider_settings": provider_config_summary(self.provider_settings),
                "request_enabled": self.control_state.request_enabled,
                "background_enabled": self.control_state.background_enabled,
                "maintenance_enabled": self.control_state.enabled,
                "maintenance_profile": self.control_state.profile,
                "maintenance_profile_status": self.profile_status(self.control_state),
                "background_interval_seconds": self.background_interval,
            },
            status="starting",
        )
        return _core_startup_recovery(
            self.engines,
            self.workspace_id,
            daemon_id="maintenance-daemon",
            include_maintenance=True,
            include_projection=False,
        )

    def _maybe_enqueue_compaction_cycle(
        self, state: MaintenanceControlState
    ) -> str | None:
        """Detect near-duplicate clusters and enqueue one bounded compaction job.

        Returns the enqueued job id, or ``None`` when compaction is disabled,
        a compaction job is already queued or running, or no cluster meets the
        similarity threshold. Detection is read-only; application happens in
        the worker behind the critic gate.
        """

        if not state.compaction_enabled:
            return None
        ns = WorkspaceNamespaces(self.workspace_id)
        jobs = self.engines.conversation.jobs
        queued = [
            *jobs.list(namespace=ns.maintenance_jobs, status="PENDING", limit=50),
            *jobs.list(namespace=ns.maintenance_jobs, status="DOING", limit=50),
        ]
        if any(
            isinstance(getattr(job, "payload", None), Mapping)
            and str((job.payload or {}).get("maintenance_kind") or "")
            == "knowledge_compaction"
            for job in queued
        ):
            return None
        try:
            with _temporary_namespace(self.engines.kg, ns.curated_kg_space):
                # No extra metadata filter here on purpose: not every curated row
                # carries ``graph_space``, so narrowing the read would silently
                # drop rows the cluster detector is meant to see. Namespace
                # isolation and limit truncation are the core read path's job --
                # it constrains by the engine namespace, which
                # ``WriteSubsystem._attach_graph_namespace`` stamps on every
                # projection row.
                nodes = list(self.engines.kg.read.get_nodes(limit=500))
        except Exception as exc:
            logger.warning("Compaction detection degraded: %s", exc)
            return None
        clusters = detect_compaction_clusters(
            nodes,
            similarity_threshold=state.compaction_similarity_threshold,
            max_clusters=state.compaction_max_clusters_per_cycle,
        )
        if not clusters:
            return None
        now_ms = int(time.time() * 1000)
        fingerprint = stable_id(
            "compaction_clusters",
            self.workspace_id,
            *(node_id for cluster in clusters for node_id in cluster.node_ids),
        )
        job_id = str(
            stable_id(
            "compaction_job", self.workspace_id, str(now_ms), str(fingerprint)
            )
        )
        payload: dict[str, object] = {
            "workspace_id": self.workspace_id,
            "maintenance_kind": "knowledge_compaction",
            "mode": "background",
            "maintenance_origin": "background",
            "supersede_mode": state.compaction_supersede_mode,
            "compaction_clusters": [
                {
                    "node_ids": list(cluster.node_ids),
                    "score": cluster.score,
                    "reason": cluster.reason,
                }
                for cluster in clusters
            ],
            "budgets": {"max_llm_calls": 2 * len(clusters)},
        }
        jobs.enqueue(
            job_id=job_id,
            namespace=ns.maintenance_jobs,
            entity_kind="maintenance_job",
            entity_id=job_id,
            job_kind="maintenance_job:knowledge_compaction",
            payload=payload,
            max_retries=1,
        )
        self._worker._emit_trace(
            "maintenance_compaction_cycle_scheduled",
            workspace_id=self.workspace_id,
            job_id=job_id,
            cluster_count=len(clusters),
            supersede_mode=state.compaction_supersede_mode,
        )
        return job_id

    def _persist_orchestrator_cycle_state(self, now_ms: int) -> None:
        """Merge the orchestrator cadence marker into the shared background state."""

        path = self._background_state_path
        if path is None:
            return
        payload: dict[str, object] = {}
        try:
            loaded = json.loads(path.read_text(encoding="utf-8"))
            if isinstance(loaded, dict):
                payload = loaded
        except (OSError, json.JSONDecodeError):
            payload = {}
        payload["last_orchestrator_cycle_at_ms"] = int(now_ms)
        try:
            path.parent.mkdir(parents=True, exist_ok=True)
            temporary = path.with_suffix(".tmp")
            temporary.write_text(json.dumps(payload, sort_keys=True) + "\n", encoding="utf-8")
            temporary.replace(path)
        except OSError as exc:
            logger.warning("Orchestrator cycle state persist degraded: %s", exc)
        self._background_state = payload

    def _maybe_enqueue_orchestrator_cycle(
        self, state: MaintenanceControlState
    ) -> str | None:
        """Enqueue one bounded orchestrator triage job when the knob is on.

        Detection is read-only: the worker strategy performs the actual
        inspection and decides which child jobs to issue. Returns the enqueued
        job id, or ``None`` when the orchestrator is disabled, a triage job is
        already queued or running, or the interval has not elapsed.
        """

        if not state.orchestrator_enabled:
            return None
        now_ms = int(time.time() * 1000)
        last_cycle_at_ms = int(getattr(self, "_last_orchestrator_cycle_at_ms", 0) or 0)
        if last_cycle_at_ms and now_ms - last_cycle_at_ms < state.orchestrator_interval_seconds * 1000:
            return None
        ns = WorkspaceNamespaces(self.workspace_id)
        jobs = self.engines.conversation.jobs
        queued = [
            *jobs.list(namespace=ns.maintenance_jobs, status="PENDING", limit=50),
            *jobs.list(namespace=ns.maintenance_jobs, status="DOING", limit=50),
        ]
        if any(
            isinstance(getattr(job, "payload", None), Mapping)
            and str((job.payload or {}).get("maintenance_kind") or "")
            == "document_orchestrator_triage"
            for job in queued
        ):
            return None
        job_id = str(
            stable_id(
                "orchestrator_triage_job",
                self.workspace_id,
                str(now_ms),
            )
        )
        payload: dict[str, object] = {
            "workspace_id": self.workspace_id,
            "maintenance_kind": "document_orchestrator_triage",
            "mode": "background",
            "maintenance_origin": "background",
            "orchestrator": {
                "max_tasks_per_cycle": int(state.orchestrator_max_tasks_per_cycle),
                "min_parse_coverage": float(state.orchestrator_min_parse_coverage),
                "retrieval_limit": int(state.orchestrator_retrieval_limit),
                "recent_change_limit": int(state.orchestrator_recent_change_limit),
                "oplog_path": state.orchestrator_oplog_path,
                "max_llm_calls_per_task": int(state.orchestrator_max_llm_calls_per_task),
                "task_time_limit_seconds": float(state.orchestrator_task_time_limit_seconds),
            },
            "budgets": {"max_steps": 1, "max_llm_calls": 0},
        }
        jobs.require_available(enqueue=True)
        jobs.enqueue(
            job_id=job_id,
            namespace=ns.maintenance_jobs,
            entity_kind="maintenance_job",
            entity_id=job_id,
            job_kind="maintenance_job:document_orchestrator_triage",
            payload=payload,
            max_retries=1,
        )
        self._persist_orchestrator_cycle_state(now_ms)
        self._last_orchestrator_cycle_at_ms = now_ms
        self._worker._emit_trace(
            "maintenance_orchestrator_cycle_scheduled",
            workspace_id=self.workspace_id,
            job_id=job_id,
        )
        return job_id

    def _emit_daemon_started(self) -> None:
        """Emit lifecycle and configured pacing fields without changing startup."""

        parser = self.provider_settings.parser
        emit_trace = getattr(self._worker, "_emit_trace", None)
        if not callable(emit_trace):
            return
        emit_trace(
            "maintenance_daemon_started",
            workspace_id=self.workspace_id,
            instance_id=self._instance_id,
            provider=getattr(parser, "provider", None),
            model=getattr(parser, "model", None),
            proposal_mode=getattr(self.provider_settings, "proposal_mode", None),
            poll_interval_seconds=self.poll_interval,
            background_interval_seconds=self.background_interval,
            profile=getattr(self.control_state, "profile", None),
            request_enabled=getattr(self.control_state, "request_enabled", True),
            background_enabled=getattr(self.control_state, "background_enabled", True),
            compaction_enabled=getattr(self.control_state, "compaction_enabled", True),
            orchestrator_enabled=getattr(self.control_state, "orchestrator_enabled", True),
            maintenance_call_interval_ms=int(
                getattr(self.control_state, "maintenance_call_interval_ms", 0)
            ),
            maintenance_job_cooldown_ms=int(
                getattr(self.control_state, "maintenance_job_cooldown_ms", 0)
            ),
            effective_maintenance_call_interval_ms=int(
                getattr(self._worker, "maintenance_call_interval_ms", 0)
            ),
            effective_maintenance_job_cooldown_ms=int(
                getattr(self._worker, "maintenance_job_cooldown_ms", 0)
            ),
        )

    def _emit_daemon_stopped(self) -> None:
        """Emit the daemon stop lifecycle marker."""

        emit_trace = getattr(self._worker, "_emit_trace", None)
        if not callable(emit_trace):
            return
        emit_trace(
            "maintenance_daemon_stopped",
            workspace_id=self.workspace_id,
            instance_id=self._instance_id,
        )

    def run(self) -> None:
        """Block and poll until ``stop()`` is called."""
        logger.info(
            "MaintenanceDaemon started - workspace=%s interval=%.1fs",
            self.workspace_id,
            self.poll_interval,
        )
        self._emit_daemon_started()
        _log_startup_recovery("MaintenanceDaemon", self.recover_startup_state())
        if self.control:
            self.control.serve(self._stop_event)
        while not self._stop_event.is_set():
            try:
                previous_state = self.control_state
                if self.control:
                    self.control_state = self.control.get()
                state_changed = self.control_state != previous_state
                self._apply_interval_overrides()
                had_work = self._queue_has_work()
                _heartbeat_service_health(
                    self.engines,
                    workspace_id=self.workspace_id,
                    service_kind="maintenance_daemon",
                    instance_id=self._instance_id,
                )
                if self.control_state.request_enabled or self.control_state.background_enabled:
                    self._schedule_background_cycle(self.control_state)
                if self.control_state.compaction_enabled:
                    self._maybe_enqueue_compaction_cycle(self.control_state)
                if self.control_state.orchestrator_enabled:
                    self._maybe_enqueue_orchestrator_cycle(self.control_state)
                self._apply_control_to_worker()
                if self.control_state.request_enabled or self.control_state.background_enabled:
                    selected_profile = self._select_profile_level(self.control_state)
                    ladder_exhausted = bool(self._effective_profile_ladder(self.control_state)) and not selected_profile.profile.enabled
                    if ladder_exhausted:
                        self._last_profile_reason = selected_profile.reason
                    else:
                        self._worker.process_pending_jobs(self.workspace_id)
                else:
                    self._last_profile_reason = "both_modes_disabled_worker_paused"
                if had_work or state_changed:
                    self._empty_poll_streak = 0
                else:
                    self._empty_poll_streak += 1
            except Exception as exc:
                _heartbeat_service_health(
                    self.engines,
                    workspace_id=self.workspace_id,
                    service_kind="maintenance_daemon",
                    instance_id=self._instance_id,
                    status="failed",
                    last_error=f"{type(exc).__name__}: {exc}",
                )
                logger.exception("MaintenanceDaemon: unhandled error in poll cycle")
            self._stop_event.wait(timeout=self._current_poll_interval())
        self._stop_service_health()
        self._emit_daemon_stopped()
        logger.info("MaintenanceDaemon stopped - workspace=%s", self.workspace_id)


__all__ = ["MaintenanceDaemonRuntime"]
