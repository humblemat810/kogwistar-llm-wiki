from __future__ import annotations

import logging
import threading
import time
import uuid
from abc import ABC, abstractmethod
from collections.abc import Mapping

from kg_doc_parser.workflow_ingest.providers import WorkflowProviderSettings
from kogwistar.runtime.resolvers import MappingStepResolver
from kogwistar.runtime.runtime import WorkflowRuntime

from .configuration.workspace import WorkspaceNamespaces
from .curation_guideline import PromptGuidance
from .disambiguation.contact_book import (
    ContactScanObservationProvider,
    compose_contact_scan_observation_providers,
)
from .disambiguation.contact_matching import AuthorizeContactStream
from .maintenance import (
    MaintenanceJobExecutionContext,
    build_default_maintenance_strategy_registry,
)
from .maintenance import worker_selection as _worker_selection
from .maintenance.job_dispatch import MaintenanceJobDispatchMixin
from .maintenance.maintenance_designs import (
    materialize_maintenance_designs,  # noqa: F401
)
from .maintenance.maintenance_patch_apply import (
    apply_maintenance_patch_for_scope,  # noqa: F401
)
from .maintenance.maintenance_strategies import (
    ContactObservationProvider as MaintenanceContactObservationProvider,
)
from .maintenance.maintenance_strategies import (
    CompactionCritic,
    CompactionProposer,
    CrosslinkCritic,
    CrosslinkProposer,
    LayeredMaintenanceParser,
    MaintenanceContextLimitSink,
    MaintenanceDocumentParser,
    MaintenanceObservationCritic,
    MaintenanceTraceSink,
    MaintenanceUsageSink,
)
from .maintenance.observation_critic import (
    build_observation_critic,
    is_context_window_error,
)
from .maintenance.state import (
    durable_maintenance_usage as _durable_maintenance_usage,  # noqa: F401 - legacy test seam
)
from .maintenance.state import (
    maintenance_budget_state as _maintenance_budget_state,  # noqa: F401 - legacy test seam
)
from .maintenance.worker_contacts import ContactDisambiguationWorkerMixin
from .maintenance.worker_derived import DerivedMaintenanceWorkerMixin
from .maintenance.worker_execution import MaintenanceExecutionWorkerMixin
from .maintenance.worker_observation import MaintenanceObservationWorkerMixin
from .maintenance.worker_orchestrator import MaintenanceOrchestratorWorkerMixin
from .maintenance.worker_parse import DurableParseMaintenanceWorkerMixin
from .maintenance.worker_runtime import MaintenanceRuntimeWorkerMixin
from .maintenance.worker_selection import MaintenanceSelectionWorkerMixin
from .models import NamespaceEngines
from .otel import LlmWikiTelemetry
from .policies.rules import LlmWikiPolicies, build_default_policies
from .providers.role_config import resolve_maintenance_provider_settings
from .utils import _temporary_namespace

logger = logging.getLogger(__name__)


class BaseWorker(ABC):
    """Base class for background workers polling the Kogwistar artifact stream."""

    engines: NamespaceEngines

    def __init__(self, engines: NamespaceEngines) -> None:
        self.engines = engines

    def run_forever(self, workspace_id: str, interval: float = 5.0) -> None:
        """Main daemon loop."""
        logger.info(f"Starting worker loop for workspace {workspace_id}")
        while True:
            try:
                self.process_pending_jobs(workspace_id)
            except Exception:
                logger.exception("Worker error in workspace %s", workspace_id)
            time.sleep(interval)

    @abstractmethod
    def process_pending_jobs(self, workspace_id: str) -> None:
        """Subclasses implement specific polling/processing logic."""


class MaintenanceWorker(
    MaintenanceJobDispatchMixin,
    DurableParseMaintenanceWorkerMixin,
    MaintenanceObservationWorkerMixin,
    MaintenanceExecutionWorkerMixin,
    ContactDisambiguationWorkerMixin,
    MaintenanceOrchestratorWorkerMixin,
    DerivedMaintenanceWorkerMixin,
    MaintenanceRuntimeWorkerMixin,
    MaintenanceSelectionWorkerMixin,
    BaseWorker,
):
    """
    Worker responsible for processing maintenance jobs using the durable job table
    and the graph-native runtime for the actual distillation work.
    """

    engines: NamespaceEngines

    def __init__(
        self,
        engines: NamespaceEngines,
        eager_mode: bool = False,
        *,
        policies: LlmWikiPolicies | None = None,
        provider_settings: WorkflowProviderSettings | None = None,
        fair_scheduling: bool = False,
        maintenance_steps_per_slice: int = 0,
        maintenance_llm_calls_per_slice: int = 0,
        maintenance_seconds_per_slice: int = 0,
        worker_id: str | None = None,
        maintenance_call_interval_ms: int = 0,
        maintenance_job_cooldown_ms: int = 0,
        trace_sink: MaintenanceTraceSink | None = None,
        usage_sink: MaintenanceUsageSink | None = None,
        document_parser: MaintenanceDocumentParser | None = None,
        layered_parser: LayeredMaintenanceParser | None = None,
        observation_critic: MaintenanceObservationCritic | None = None,
        context_limit_sink: MaintenanceContextLimitSink | None = None,
        crosslink_proposer: CrosslinkProposer | None = None,
        crosslink_critic: CrosslinkCritic | None = None,
        compaction_proposer: CompactionProposer | None = None,
        compaction_critic: CompactionCritic | None = None,
        contact_observation_provider: MaintenanceContactObservationProvider | None = None,
        contact_observation_providers: Mapping[str, ContactScanObservationProvider]
        | None = None,
        contact_stream_authorizer: AuthorizeContactStream | None = None,
        prompt_guidance: PromptGuidance | None = None,
    ) -> None:
        """
        Initialize the MaintenanceWorker.

        Args:
            engines: The namespace engines to use.
            eager_mode: If True, the worker may skip certain delays or provide hooks for immediate execution.
        """
        # The cooperative mixins are structural contracts, not runtime bases
        # with initialization semantics.  Initialize the concrete worker base
        # explicitly so the shared engine bundle is always available before
        # runtime construction.
        BaseWorker.__init__(self, engines)
        self.eager_mode = eager_mode
        self.policies = policies or build_default_policies()
        self.provider_settings: WorkflowProviderSettings = provider_settings or resolve_maintenance_provider_settings()
        self.fair_scheduling = bool(fair_scheduling)
        self.maintenance_steps_per_slice = max(0, int(maintenance_steps_per_slice))
        self.maintenance_llm_calls_per_slice = max(0, int(maintenance_llm_calls_per_slice))
        self.maintenance_seconds_per_slice = max(0, int(maintenance_seconds_per_slice))
        self.maintenance_call_interval_ms = max(0, int(maintenance_call_interval_ms))
        self.maintenance_job_cooldown_ms = max(0, int(maintenance_job_cooldown_ms))
        self._last_provider_call_monotonic = 0.0
        self._last_job_completed_monotonic = 0.0
        self.worker_id = str(worker_id or f"maintenance-worker-{uuid.uuid4().hex[:12]}")
        self.lease_seconds = 150
        self.lease_renew_interval_seconds = 30
        self.lease_progress_grace_seconds = 90
        self._last_progress_monotonic = time.monotonic()
        self._claim_lost = threading.Event()
        self.trace_sink = trace_sink
        self.usage_sink = usage_sink
        self.request_enabled = True
        self.background_enabled = True
        self.document_parser = document_parser or self._parse_seeded_document
        # The built-in callback reconstructs its bounded parser request from
        # immutable source evidence. Deployments can still inject a richer
        # layered parser, but absence must never be treated as completion.
        self.layered_parser = layered_parser or self._expand_durable_parse_frontier
        self._uses_default_observation_critic = observation_critic is None
        self.observation_critic = observation_critic or build_observation_critic(
            self.provider_settings, prompt_guidance=prompt_guidance
        )
        self.context_limit_sink = context_limit_sink
        self.crosslink_proposer = crosslink_proposer
        self.crosslink_critic = crosslink_critic
        # Self-compaction seams: injected proposer/critic keep the daemon
        # provider-free; absence falls back to the structured LLM path in
        # _handle_compaction_maintenance_strategy.
        self.compaction_proposer = compaction_proposer
        self.compaction_critic = compaction_critic
        if contact_observation_provider is not None and contact_observation_providers is not None:
            raise ValueError("configure contact_observation_provider or contact_observation_providers, not both")
        if contact_observation_providers is not None:
            if contact_stream_authorizer is None:
                raise ValueError("composed contact sources require an explicit stream authorizer")
            compose = compose_contact_scan_observation_providers(contact_observation_providers)
            self.contact_observation_provider = lambda workspace_id, payload: compose(
                workspace_id, payload, contact_stream_authorizer
            )
        else:
            self.contact_observation_provider = contact_observation_provider
        self.contact_stream_authorizer = contact_stream_authorizer
        # ADR step 2 advisory curation guideline resolver (soft prompt layer).
        # None keeps every prompt byte-identical; the daemon passes a
        # per-workspace CurationGuidelineStore when a data dir is configured.
        self.prompt_guidance = prompt_guidance
        self.telemetry = LlmWikiTelemetry.from_environment()
        self.strategy_registry = build_default_maintenance_strategy_registry()
        self.resolver = MappingStepResolver()
        self.resolver.register("distill")(self._step_distill)
        self.resolver.register("check_done")(self._step_check_done)
        self.resolver.register("distill_from_history")(self.derive_problem_solving_wisdom_from_history)
        self.resolver.register("derive_problem_solving_wisdom_from_history")(self.derive_problem_solving_wisdom_from_history)
        self.resolver.register("noop")(self._step_noop)

        self.runtime = WorkflowRuntime(
            workflow_engine=self.engines.workflow,
            conversation_engine=self.engines.conversation,
            step_resolver=self.resolver,
            predicate_registry={},
            otel_enabled=self.telemetry.enabled,
        )

    def set_provider_settings(self, provider_settings: WorkflowProviderSettings) -> None:
        """Update provider routing and refresh the default lazy critic adapter."""

        self.provider_settings = provider_settings
        if self._uses_default_observation_critic:
            self.observation_critic = build_observation_critic(
                provider_settings, prompt_guidance=getattr(self, "prompt_guidance", None)
            )

    def close(self) -> None:
        """Close runtime observers before the owning engine bundle is closed."""
        close_runtime = getattr(self.runtime, "close", None)
        if callable(close_runtime):
            close_runtime()

    def process_pending_jobs(self, workspace_id: str) -> None:
        """
        Finds and processes maintenance jobs for a given workspace.
        The durable index job table is authoritative; graph nodes are retained only
        as audit artifacts.
        """
        ns = WorkspaceNamespaces(workspace_id)
        poll_started_ms = int(time.time() * 1000)
        self._emit_trace(
            "maintenance_poll_start",
            workspace_id=workspace_id,
            namespace=ns.maintenance_jobs,
            fair_scheduling=self.fair_scheduling,
        )
        self.engines.conversation.jobs.require_available(claim=True)
        claim_limit = 1 if self.fair_scheduling else 50
        while True:
            jobs = self.engines.conversation.jobs.claim(
                limit=claim_limit,
                lease_seconds=getattr(self, "lease_seconds", 150),
                namespace=ns.maintenance_jobs,
            )
            if not jobs:
                self._emit_trace(
                    "maintenance_poll_complete",
                    workspace_id=workspace_id,
                    namespace=ns.maintenance_jobs,
                    duration_ms=int(time.time() * 1000) - poll_started_ms,
                    reason="queue_empty",
                )
                break
            self._emit_trace(
                "maintenance_jobs_claimed",
                workspace_id=workspace_id,
                namespace=ns.maintenance_jobs,
                claim_limit=claim_limit,
                claimed_count=len(jobs),
                job_ids=[str(job.job_id) for job in jobs],
                claim_tokens=[
                    str(getattr(job, "claim_token", None) or "") for job in jobs
                ],
                claim_tokens_present=[
                    bool(getattr(job, "claim_token", None)) for job in jobs
                ],
                lease_seconds=getattr(self, "lease_seconds", 150),
                lease_expires_at_ms=int(time.time() * 1000)
                + int(getattr(self, "lease_seconds", 150)) * 1000,
            )
            for job in jobs:
                self._enforce_job_cooldown()
                job_payload = getattr(job, "payload", {})
                mode = (
                    str(job_payload.get("mode") or "request")
                    if isinstance(job_payload, Mapping)
                    else "request"
                )
                try:
                    mode_disabled = (
                        mode == "background"
                        and not getattr(self, "background_enabled", True)
                    ) or (
                        mode != "background"
                        and not getattr(self, "request_enabled", True)
                    )
                    if mode_disabled:
                        self.engines.conversation.jobs.requeue_at_tail(job, delay_seconds=1)
                        self._emit_trace(
                            "maintenance_job_paused",
                            workspace_id=workspace_id,
                            job_id=str(job.job_id),
                            mode=mode,
                            reason="mode_disabled",
                        )
                        continue
                    self._handle_job(workspace_id, job)
                    self._last_job_completed_monotonic = time.monotonic() * 1000
                except Exception as exc:
                    logger.exception(
                        "Maintenance worker failed to process claimed job for workspace %s",
                        workspace_id,
                    )
                    if is_context_window_error(exc):
                        self.background_enabled = False
                        self.request_enabled = False
                        pause_background = getattr(self, "context_limit_sink", None)
                        if callable(pause_background):
                            try:
                                pause_background()
                            except Exception as pause_error:
                                self._emit_trace(
                                    "maintenance_context_pause_failed",
                                    workspace_id=workspace_id,
                                    job_id=str(job.job_id),
                                    error_type=type(pause_error).__name__,
                                )
                        self.engines.conversation.jobs.mark_failed(
                            str(job.job_id),
                            "blocked_context_window: provider rejected maintenance prompt size",
                            final=True,
                            claim_token=job.claim_token,
                        )
                        self._emit_trace(
                            "maintenance_job_failed_context_limit",
                            workspace_id=workspace_id,
                            job_id=str(job.job_id),
                            mode=mode,
                            error_type=type(exc).__name__,
                        )
                        continue
                    self._retry_or_fail_maintenance_job(
                        job,
                        exc,
                        workspace_id=workspace_id,
                        maintenance_kind=str(
                            job_payload.get("maintenance_kind") or ""
                        )
                        if isinstance(job_payload, Mapping)
                        else "",
                    )
                    raise
                if self.fair_scheduling:
                    self._emit_trace(
                        "maintenance_poll_complete",
                        workspace_id=workspace_id,
                        namespace=ns.maintenance_jobs,
                        duration_ms=int(time.time() * 1000) - poll_started_ms,
                        reason="fair_slice_complete",
                    )
                    return

    def _enforce_job_cooldown(self) -> None:
        """Sleep so consecutive maintenance jobs keep the configured cooldown apart."""
        cooldown_ms = int(getattr(self, "maintenance_job_cooldown_ms", 0))
        if cooldown_ms <= 0:
            return
        last_completed = getattr(self, "_last_job_completed_monotonic", 0.0)
        if not last_completed:
            return
        elapsed_ms = time.monotonic() * 1000 - last_completed
        if elapsed_ms < cooldown_ms:
            time.sleep((cooldown_ms - elapsed_ms) / 1000.0)

    def _attach_request_selection(self, ctx: MaintenanceJobExecutionContext) -> None:
        """Preserve the historical worker-level namespace hook for tests/callers."""
        original = _worker_selection._temporary_namespace
        _worker_selection._temporary_namespace = _temporary_namespace
        try:
            return super()._attach_request_selection(ctx)
        finally:
            _worker_selection._temporary_namespace = original

    def _persist_selection_audit(self, ctx: MaintenanceJobExecutionContext) -> None:
        """Preserve the historical worker-level namespace hook for audit writes."""
        original = _worker_selection._temporary_namespace
        _worker_selection._temporary_namespace = _temporary_namespace
        try:
            return super()._persist_selection_audit(ctx)
        finally:
            _worker_selection._temporary_namespace = original
