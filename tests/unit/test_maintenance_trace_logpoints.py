from __future__ import annotations

from types import SimpleNamespace

from kogwistar_llm_wiki.daemons.maintenance_daemon import MaintenanceDaemonRuntime
from kogwistar_llm_wiki.maintenance.compaction import CompactionCycleOutcome
from kogwistar_llm_wiki.worker import MaintenanceWorker


def _worker(events: list[dict[str, object]]) -> MaintenanceWorker:
    worker = object.__new__(MaintenanceWorker)
    worker.trace_sink = events.append
    worker.lease_seconds = 150
    worker.lease_renew_interval_seconds = 0
    worker._last_progress_monotonic = 0.0
    worker._claim_lost = SimpleNamespace(set=lambda: None)
    return worker


def test_daemon_start_and_stop_events_carry_lifecycle_and_control_fields() -> None:
    events: list[dict[str, object]] = []
    worker = _worker(events)
    worker.maintenance_call_interval_ms = 20_000
    worker.maintenance_job_cooldown_ms = 15_000
    daemon = object.__new__(MaintenanceDaemonRuntime)
    daemon._worker = worker
    daemon.workspace_id = "ws-demo"
    daemon._instance_id = "maintenance-test"
    daemon.poll_interval = 1.0
    daemon.background_interval = 600.0
    daemon.provider_settings = SimpleNamespace(
        parser=SimpleNamespace(provider="fake", model="fake-model")
    )
    daemon.control_state = SimpleNamespace(
        profile="standard",
        request_enabled=True,
        background_enabled=True,
        compaction_enabled=False,
        orchestrator_enabled=True,
        maintenance_call_interval_ms=20_000,
        maintenance_job_cooldown_ms=15_000,
    )

    daemon._emit_daemon_started()
    daemon._emit_daemon_stopped()

    started = events[0]
    stopped = events[1]
    assert started["event"] == "maintenance_daemon_started"
    assert started["workspace_id"] == "ws-demo"
    assert started["instance_id"] == "maintenance-test"
    assert started["provider"] == "fake"
    assert started["model"] == "fake-model"
    assert started["poll_interval_seconds"] == 1.0
    assert started["background_interval_seconds"] == 600.0
    assert started["profile"] == "standard"
    assert started["maintenance_call_interval_ms"] == 20_000
    assert started["maintenance_job_cooldown_ms"] == 15_000
    assert started["effective_maintenance_call_interval_ms"] == 20_000
    assert started["effective_maintenance_job_cooldown_ms"] == 15_000
    assert started["request_enabled"] is True
    assert started["background_enabled"] is True
    assert started["orchestrator_enabled"] is True
    assert stopped["event"] == "maintenance_daemon_stopped"
    assert stopped["workspace_id"] == "ws-demo"
    assert stopped["instance_id"] == "maintenance-test"


def test_claim_event_includes_lease_and_claim_identity() -> None:
    events: list[dict[str, object]] = []
    worker = _worker(events)
    job = SimpleNamespace(job_id="job-claim", claim_token="claim-token")
    claims = [[job], []]
    worker.engines = SimpleNamespace(
        conversation=SimpleNamespace(
            jobs=SimpleNamespace(
                require_available=lambda **_kwargs: None,
                claim=lambda **_kwargs: claims.pop(0),
            )
        )
    )
    worker.fair_scheduling = False
    worker.request_enabled = True
    worker.background_enabled = True
    worker._enforce_job_cooldown = lambda: None
    worker._handle_job = lambda _workspace_id, _job: None

    worker.process_pending_jobs("ws-demo")

    event = next(item for item in events if item["event"] == "maintenance_jobs_claimed")
    assert event["claimed_count"] == 1
    assert event["job_ids"] == ["job-claim"]
    assert event["claim_tokens"] == ["claim-token"]
    assert event["claim_tokens_present"] == [True]
    assert event["lease_seconds"] == 150
    assert isinstance(event["lease_expires_at_ms"], int)


def test_lease_renewal_events_carry_claim_and_expiry_fields() -> None:
    events: list[dict[str, object]] = []
    worker = _worker(events)
    waits = [False, True]
    stop = SimpleNamespace(wait=lambda _seconds: waits.pop(0))
    ctx = SimpleNamespace(
        job=SimpleNamespace(claim_token="claim-token"),
        job_id="job-lease",
    )
    worker.engines = SimpleNamespace(
        conversation=SimpleNamespace(
            jobs=SimpleNamespace(renew_lease=lambda *_args, **_kwargs: True)
        )
    )

    worker._renew_claim_while_progressing(ctx, stop)

    event = events[0]
    assert event["event"] == "maintenance_lease_renewed"
    assert event["claim_token_present"] is True
    assert event["lease_seconds"] == 150
    assert isinstance(event["lease_expires_at_ms"], int)


def test_lease_failure_event_carries_claim_presence() -> None:
    events: list[dict[str, object]] = []
    worker = _worker(events)
    waits = [False, True]
    stop = SimpleNamespace(wait=lambda _seconds: waits.pop(0))
    ctx = SimpleNamespace(
        job=SimpleNamespace(claim_token=None),
        job_id="job-lease-failed",
    )
    worker.engines = SimpleNamespace(
        conversation=SimpleNamespace(
            jobs=SimpleNamespace(
                renew_lease=lambda *_args, **_kwargs: (_ for _ in ()).throw(
                    RuntimeError("lease backend unavailable")
                )
            )
        )
    )

    worker._renew_claim_while_progressing(ctx, stop)

    event = events[0]
    assert event["event"] == "maintenance_lease_renewal_failed"
    assert event["claim_token_present"] is False


def test_candidate_selection_event_contains_seeds_and_near_miss_reason() -> None:
    events: list[dict[str, object]] = []
    worker = _worker(events)
    ctx = SimpleNamespace(
        workspace_id="ws-demo",
        job_id="job-selection",
        payload={"selection_strategy": "connected_semantic_evidence_history"},
    )

    worker._emit_selection_trace(
        ctx,
        seed_node_ids=["node-1", "node-2"],
        selected=[
            {"candidate_id": "candidate-1", "reason": "shared_evidence", "score": 0.75}
        ],
        namespaces_scanned=["curated_kg", "source"],
    )
    worker._emit_selection_trace(
        ctx,
        seed_node_ids=[],
        selected=[],
        namespaces_scanned=["curated_kg", "source"],
    )

    selected_event = events[0]
    empty_event = events[1]
    assert selected_event["event"] == "maintenance_candidates_selected"
    assert selected_event["candidate_count"] == 1
    assert selected_event["candidate_ids"] == ["candidate-1"]
    assert selected_event["candidate_score_by_id"] == {"candidate-1": 0.75}
    assert selected_event["seed_node_ids"] == ["node-1", "node-2"]
    assert selected_event["namespaces_scanned"] == ["curated_kg", "source"]
    assert selected_event["near_miss_reason"] is None
    assert empty_event["candidate_count"] == 0
    assert empty_event["seed_node_ids"] == []
    assert empty_event["near_miss_reason"] == "no_seeds"


def test_parse_start_event_carries_resolved_provider_fields() -> None:
    events: list[dict[str, object]] = []
    worker = _worker(events)
    worker.provider_settings = SimpleNamespace(
        parser=SimpleNamespace(provider="fake", model="fake-model")
    )
    ctx = SimpleNamespace(
        workspace_id="ws-demo",
        payload={"source_document_id": "doc-1"},
        request_node_id="request-1",
        job_id="job-parse",
        maintenance_kind="document_parse_graph",
    )

    worker._emit_parse_start(ctx)

    event = events[0]
    assert event["event"] == "maintenance_parse_start"
    assert event["source_document_id"] == "doc-1"
    assert event["llm_provider"] == "fake"
    assert event["llm_model"] == "fake-model"
    assert event["provider_resolved"] is True


def test_llm_usage_event_carries_usage_and_attempt_identity() -> None:
    events: list[dict[str, object]] = []
    worker = _worker(events)
    worker.provider_settings = SimpleNamespace(
        parser=SimpleNamespace(provider="fake", model="fake-model")
    )
    ctx = SimpleNamespace(
        workspace_id="ws-demo",
        job_id="job-usage",
        request_node_id="request-usage",
        maintenance_kind="document_parse_graph",
    )

    worker._emit_llm_usage_recorded(
        ctx,
        attempt_id="attempt-1",
        input_tokens=12.0,
        output_tokens=7.0,
        total_cost=0.02,
    )

    event = events[0]
    assert event["event"] == "maintenance_llm_usage_recorded"
    assert event["job_id"] == "job-usage"
    assert event["attempt_id"] == "attempt-1"
    assert event["input_tokens"] == 12.0
    assert event["output_tokens"] == 7.0
    assert event["total_tokens"] == 19.0
    assert event["money"] == 0.02
    assert event["provider"] == "fake"
    assert event["model"] == "fake-model"


def test_compaction_cycle_event_contains_lineage_and_supersede_mode() -> None:
    events: list[dict[str, object]] = []
    worker = _worker(events)
    ctx = SimpleNamespace(workspace_id="ws-demo", job_id="job-compaction")
    outcome = CompactionCycleOutcome(
        status="applied",
        summary_node_id="summary-1",
        superseded_ids=("node-1", "node-2"),
        lineage_edge_ids=("edge-1", "edge-2"),
        reason="duplicate_cluster",
    )

    worker._emit_compaction_cycle_trace(ctx, outcome, "supersede")

    event = events[0]
    assert event["event"] == "maintenance_compaction_cycle"
    assert event["supersede_mode"] == "supersede"
    assert event["superseded_ids"] == ["node-1", "node-2"]
    assert event["lineage_edge_ids"] == ["edge-1", "edge-2"]


def test_readiness_event_contains_document_revision_and_stage() -> None:
    events: list[dict[str, object]] = []
    worker = _worker(events)
    ctx = SimpleNamespace(
        workspace_id="ws-demo",
        payload={"source_document_id": "doc-1"},
        job_id="job-readiness",
    )
    session = SimpleNamespace(
        source_document_id="doc-1",
        revision_document_id="revision-doc-1",
    )

    worker._emit_parse_readiness_trace(ctx, session, "parsed_graph_persisted")

    event = events[0]
    assert event["event"] == "maintenance_parse_readiness_recorded"
    assert event["source_document_id"] == "doc-1"
    assert event["source_revision_id"] == "revision-doc-1"
    assert event["stage"] == "parsed_graph_persisted"


def test_runtime_failure_and_budget_events_carry_retry_claim_fields() -> None:
    events: list[dict[str, object]] = []
    worker = _worker(events)
    worker.engines = SimpleNamespace(
        conversation=SimpleNamespace(
            jobs=SimpleNamespace(mark_failed=lambda *_args, **_kwargs: None)
        )
    )
    job = SimpleNamespace(
        job_id="job-failed",
        claim_token="claim-token",
        retry_count=2,
        max_retries=4,
    )
    ctx = SimpleNamespace(
        workspace_id="ws-demo",
        payload={"source_document_id": "doc-1"},
        request_node_id="request-failed",
        job=job,
        job_id="job-failed",
        maintenance_kind="document_parse_graph",
    )

    worker._retry_or_fail_maintenance_job(
        job,
        "maintenance_budget_exhausted: max_tokens budget exhausted",
        workspace_id="ws-demo",
        maintenance_kind="document_parse_graph",
    )
    worker._emit_runtime_attempt_failed(ctx, RuntimeError("provider failed"), 250)

    budget_event = events[0]
    runtime_event = events[1]
    assert budget_event["event"] == "maintenance_job_failed_budget"
    assert budget_event["retry_count"] == 2
    assert budget_event["max_retries"] == 4
    assert budget_event["claim_token_present"] is True
    assert isinstance(budget_event["lease_expires_at_ms"], int)
    assert runtime_event["event"] == "maintenance_runtime_attempt_failed"
    assert runtime_event["error_type"] == "RuntimeError"
    assert runtime_event["duration_ms"] == 250
    assert runtime_event["retry_count"] == 2
    assert runtime_event["max_retries"] == 4
    assert runtime_event["claim_token_present"] is True
    assert isinstance(runtime_event["lease_expires_at_ms"], int)
