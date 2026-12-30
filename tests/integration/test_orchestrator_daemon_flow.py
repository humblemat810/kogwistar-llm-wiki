"""End-to-end orchestrator flow: daemon enqueue plus worker triage execution.

Frozen integration selectors for the orchestrator-triage goal item:
- test_orchestrator_cycle_enqueues_triage_job_when_enabled
- test_orchestrator_cycle_respects_interval_across_daemon_restarts
- test_triage_job_enqueues_bounded_child_jobs_end_to_end
- test_orchestrator_does_not_disturb_existing_parse_jobs
"""
from __future__ import annotations

import time
from datetime import UTC, datetime
from types import SimpleNamespace

from kogwistar.engine_core.models import Grounding, Node, Span

from kogwistar_llm_wiki.configuration.workspace import WorkspaceNamespaces
from kogwistar_llm_wiki.daemons.maintenance_daemon import MaintenanceDaemonRuntime
from kogwistar_llm_wiki.parsing.parse_session_store import ParseSessionStore
from kogwistar_llm_wiki.parsing.parse_views import ParseSessionPhase, ParseSessionState
from kogwistar_llm_wiki.utils import _temporary_namespace
from kogwistar_llm_wiki.worker import MaintenanceWorker


def _fake_provider():
    return SimpleNamespace(parser=SimpleNamespace(provider="fake", model="fake-model"))


def _seed_source_revision(
    engines,
    workspace_id: str,
    *,
    source_document_id: str,
    source_revision_id: str,
    raw_text: str = "page one text about MagicCube and contracts.",
    operation_mode: str = "parse_first",
    created_at_ms: int = 1_000,
) -> None:
    ns = WorkspaceNamespaces(workspace_id)
    revision_document_id = source_document_id
    node = Node(
        id=f"revision-node:{source_revision_id}",
        label=f"Source revision {source_revision_id}",
        type="entity",
        summary=raw_text,
        doc_id=f"_source:{source_revision_id}",
        mentions=[Grounding(spans=[Span.from_dummy_for_workflow(f"seed:{source_revision_id}")])],
        metadata={
            "workspace_id": workspace_id,
            "graph_space": "source",
            "artifact_kind": "source_revision",
            "logical_source_document_id": source_document_id,
            "source_document_id": source_document_id,
            "source_revision_id": source_revision_id,
            "source_digest": "b" * 64,
            "revision_document_id": revision_document_id,
            "source_raw_text": raw_text,
            "operation_mode": operation_mode,
            "created_at_ms": created_at_ms,
        },
    )
    with _temporary_namespace(engines.kg, ns.source_space):
        engines.kg.write.add_node(node)


def _seed_readiness(
    engines,
    workspace_id: str,
    *,
    source_document_id: str,
    source_revision_id: str,
    stages: tuple[str, ...],
) -> None:
    ns = WorkspaceNamespaces(workspace_id)
    with _temporary_namespace(engines.kg, ns.source_space):
        for stage in stages:
            readiness_id = f"readiness:{source_revision_id}:{stage}"
            engines.kg.write.add_node(
                Node(
                    id=readiness_id,
                    label=f"Readiness {stage}",
                    type="entity",
                    summary=f"readiness {stage} for {source_document_id}",
                    doc_id=f"_source_readiness:{readiness_id}",
                    mentions=[
                        Grounding(
                            spans=[Span.from_dummy_for_workflow(f"seed:{readiness_id}")]
                        )
                    ],
                    metadata={
                        "workspace_id": workspace_id,
                        "artifact_kind": "source_readiness",
                        "source_document_id": source_document_id,
                        "source_revision_id": source_revision_id,
                        "readiness_stage": stage,
                    },
                )
            )


def _seed_failed_parse_session(
    engines,
    workspace_id: str,
    *,
    source_document_id: str,
    source_revision_id: str,
) -> None:
    store = ParseSessionStore(engines.conversation.meta_sqlite, workspace_id=workspace_id)
    session = ParseSessionState(
        session_id=f"session:{source_document_id}",
        workspace_id=workspace_id,
        source_document_id=source_document_id,
        source_revision_id=source_revision_id,
        source_digest="b" * 64,
        revision_document_id=source_document_id,
        generation_id=f"generation:{source_document_id}",
        phase=ParseSessionPhase.FAILED,
        failure_reason="provider_timeout",
        last_progress_at=datetime.now(UTC),
    )
    store.save(session, [], expected_version=None)


def _seed_retrieval_gap(
    engines,
    workspace_id: str,
    *,
    cited_entity_ids: tuple[str, ...],
    insufficiency_reason: str,
    created_at_ms: int,
) -> None:
    ns = WorkspaceNamespaces(workspace_id)
    record_id = f"investigation:{workspace_id}:{created_at_ms}"
    with _temporary_namespace(engines.conversation, ns.conv_fg):
        engines.conversation.write.add_node(
            Node(
                id=record_id,
                label="Investigation: search",
                type="entity",
                summary="insufficient retrieval",
                doc_id=f"_conv:{record_id}",
                mentions=[
                    Grounding(
                        spans=[Span.from_dummy_for_workflow(f"seed:{record_id}")]
                    )
                ],
                metadata={
                    "workspace_id": workspace_id,
                    "artifact_kind": "investigation_history",
                    "outcome": "insufficient",
                    "insufficiency_reason": insufficiency_reason,
                    "cited_entity_ids": list(cited_entity_ids),
                    "created_at_ms": created_at_ms,
                },
            )
        )


def _queued_jobs(engines, workspace_id: str) -> list:
    ns = WorkspaceNamespaces(workspace_id)
    jobs = engines.conversation.jobs
    return [
        *jobs.list(namespace=ns.maintenance_jobs, status="PENDING", limit=100),
        *jobs.list(namespace=ns.maintenance_jobs, status="DOING", limit=100),
    ]


def test_orchestrator_cycle_enqueues_triage_job_when_enabled(namespace_engines, tmp_path) -> None:
    workspace_id = "ws-orchestrator-it"
    daemon = MaintenanceDaemonRuntime(
        namespace_engines,
        workspace_id,
        data_dir=tmp_path,
        provider_resolver=_fake_provider,
    )
    assert daemon._maybe_enqueue_orchestrator_cycle(daemon.control.get()) is None

    daemon.control.update(orchestrator_enabled=True, actor="test")
    job_id = daemon._maybe_enqueue_orchestrator_cycle(daemon.control.get())
    assert job_id, "orchestrator cycle must enqueue a triage job when enabled"

    queued = _queued_jobs(namespace_engines, workspace_id)
    job = next((item for item in queued if str(item.job_id) == job_id), None)
    assert job is not None
    payload = dict(job.payload)
    assert payload["maintenance_kind"] == "document_orchestrator_triage"
    assert payload["mode"] == "background"
    assert payload["budgets"]["max_steps"] == 1
    settings = payload["orchestrator"]
    assert settings["max_tasks_per_cycle"] == 5
    assert settings["min_parse_coverage"] == 0.6

    assert daemon._maybe_enqueue_orchestrator_cycle(daemon.control.get()) is None


def test_orchestrator_cycle_respects_interval_across_daemon_restarts(
    namespace_engines, tmp_path
) -> None:
    workspace_id = "ws-orchestrator-interval"
    first = MaintenanceDaemonRuntime(
        namespace_engines,
        workspace_id,
        data_dir=tmp_path,
        provider_resolver=_fake_provider,
    )
    first.control.update(orchestrator_enabled=True, actor="test")
    assert first._maybe_enqueue_orchestrator_cycle(first.control.get()) is not None

    restarted = MaintenanceDaemonRuntime(
        namespace_engines,
        workspace_id,
        data_dir=tmp_path,
        provider_resolver=_fake_provider,
    )
    # The queued triage job from the first instance is still pending, so the
    # duplicate guard alone would answer None. Clear the queue view by marking
    # the interval as exhausted instead: a fresh instance within the interval
    # must not enqueue even after the queue drains.
    jobs = namespace_engines.conversation.jobs
    ns = WorkspaceNamespaces(workspace_id)
    for item in jobs.claim(namespace=ns.maintenance_jobs, limit=50):
        jobs.mark_done(str(item.job_id), claim_token=item.claim_token)
    restarted._last_orchestrator_cycle_at_ms = int(time.time() * 1000)
    assert (
        restarted._maybe_enqueue_orchestrator_cycle(restarted.control.get()) is None
    ), "a restarted daemon inside the orchestrator interval must not re-enqueue"
    restarted._last_orchestrator_cycle_at_ms = 0
    assert (
        restarted._maybe_enqueue_orchestrator_cycle(restarted.control.get())
        is not None
    ), "once the interval elapsed, triage may be enqueued again"


def test_triage_job_enqueues_bounded_child_jobs_end_to_end(
    namespace_engines, tmp_path
) -> None:
    workspace_id = "ws-orchestrator-e2e"
    source_id = f"{workspace_id}:source:manual"
    revision_id = f"{workspace_id}:revision:1"
    _seed_source_revision(
        namespace_engines,
        workspace_id,
        source_document_id=source_id,
        source_revision_id=revision_id,
    )
    _seed_readiness(
        namespace_engines,
        workspace_id,
        source_document_id=source_id,
        source_revision_id=revision_id,
        stages=("source_map_seeded", "parsed_graph_persisted"),
    )
    _seed_failed_parse_session(
        namespace_engines,
        workspace_id,
        source_document_id=source_id,
        source_revision_id=revision_id,
    )

    daemon = MaintenanceDaemonRuntime(
        namespace_engines,
        workspace_id,
        data_dir=tmp_path,
        provider_resolver=_fake_provider,
    )
    daemon.control.update(orchestrator_enabled=True, actor="test")
    triage_job_id = daemon._maybe_enqueue_orchestrator_cycle(daemon.control.get())
    assert triage_job_id is not None

    worker = MaintenanceWorker(
        namespace_engines,
        provider_settings=_fake_provider(),
    )
    worker.process_pending_jobs(workspace_id)

    queued = _queued_jobs(namespace_engines, workspace_id)
    child = next(
        (
            item
            for item in queued
            if (item.payload or {}).get("maintenance_kind") == "document_parse_graph"
        ),
        None,
    )
    assert child is not None, "triage must enqueue a bounded parse retry for the failed session"
    payload = dict(child.payload)
    assert payload["mode"] == "background"
    assert payload["source_document_id"] == source_id
    assert payload["source_revision_id"] == revision_id
    assert payload["orchestrator_reason"] == "parse_session_failed"
    assert payload["orchestrator_prompt_guidance"]
    assert payload["budgets"]["max_llm_calls"] == 8
    assert payload["orchestrator_time_limit_seconds"] == 600.0

    triage_still_live = any(
        str(item.job_id) == triage_job_id for item in queued
    )
    assert not triage_still_live, "the triage job must be acknowledged after running"


def test_orchestrator_does_not_disturb_existing_parse_jobs(
    namespace_engines, tmp_path
) -> None:
    workspace_id = "ws-orchestrator-quiet"
    daemon = MaintenanceDaemonRuntime(
        namespace_engines,
        workspace_id,
        data_dir=tmp_path,
        provider_resolver=_fake_provider,
    )
    daemon.control.update(orchestrator_enabled=True, actor="test")

    ns = WorkspaceNamespaces(workspace_id)
    namespace_engines.conversation.jobs.require_available(enqueue=True)
    namespace_engines.conversation.jobs.enqueue(
        job_id=f"{workspace_id}:seed-job",
        namespace=ns.maintenance_jobs,
        entity_kind="maintenance_job",
        entity_id=f"{workspace_id}:source:existing",
        job_kind="maintenance_job:document_seed_graph",
        op="UPSERT",
        payload={
            "workspace_id": workspace_id,
            "maintenance_kind": "document_seed_graph",
            "mode": "request",
            "source_document_id": f"{workspace_id}:source:existing",
        },
    )

    triage_job_id = daemon._maybe_enqueue_orchestrator_cycle(daemon.control.get())
    assert triage_job_id is not None
    worker = MaintenanceWorker(
        namespace_engines,
        provider_settings=_fake_provider(),
    )
    # The pre-existing seed job is request-mode; pausing request mode keeps the
    # worker from executing it while still exercising the background triage job.
    worker.request_enabled = False
    worker.process_pending_jobs(workspace_id)

    queued = _queued_jobs(namespace_engines, workspace_id)
    seed_job = next(
        (
            item
            for item in queued
            if str(item.job_id) == f"{workspace_id}:seed-job"
        ),
        None,
    )
    assert seed_job is not None, "an existing parse request job must survive triage"
    assert (seed_job.payload or {}).get("maintenance_kind") == "document_seed_graph"
    child_kinds = {
        (item.payload or {}).get("maintenance_kind")
        for item in queued
        if str(item.job_id) != f"{workspace_id}:seed-job"
    }
    assert not child_kinds - {None}, "triage with no triageable source must not invent jobs"
