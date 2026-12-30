"""Frozen unit batch for the maintenance orchestrator triage feature.

Selectors (frozen before implementation):
- test_orchestrator_control_defaults_are_disabled
- test_orchestrator_control_env_and_update_roundtrip
- test_orchestrator_control_update_rejects_out_of_range_values
- test_policy_routes_orchestrator_kind
- test_triage_issues_parse_retry_for_failed_session
- test_triage_skips_parse_for_redirected_sources
- test_triage_issues_crosslink_task_for_retrieval_insufficiency
- test_triage_issues_finer_parse_for_coarse_coverage
- test_triage_caps_tasks_orders_by_recent_activity_and_dedupes
"""
from __future__ import annotations

import pytest

from kogwistar_llm_wiki.maintenance.maintenance_control import (
    ORCHESTRATOR_ENABLED_ENV,
    ORCHESTRATOR_INTERVAL_SECONDS_ENV,
    ORCHESTRATOR_MAX_LLM_CALLS_PER_TASK_ENV,
    ORCHESTRATOR_MAX_TASKS_PER_CYCLE_ENV,
    ORCHESTRATOR_MIN_PARSE_COVERAGE_ENV,
    ORCHESTRATOR_OPLOG_PATH_ENV,
    ORCHESTRATOR_RECENT_CHANGE_LIMIT_ENV,
    ORCHESTRATOR_RETRIEVAL_LIMIT_ENV,
    ORCHESTRATOR_TASK_TIME_LIMIT_SECONDS_ENV,
    MaintenanceControl,
    MaintenanceControlState,
)
from kogwistar_llm_wiki.maintenance.maintenance_policy import (
    ORCHESTRATOR_MAINTENANCE_KINDS,
    workflow_id_for_maintenance_kind,
)
from kogwistar_llm_wiki.maintenance.orchestrator_triage import (
    OrchestratorRevision,
    OrchestratorTriageInput,
    RetrievalGap,
    SourceTriageSnapshot,
    triage_maintenance_work,
)

_ORCHESTRATOR_ENV_NAMES = (
    ORCHESTRATOR_ENABLED_ENV,
    ORCHESTRATOR_INTERVAL_SECONDS_ENV,
    ORCHESTRATOR_MAX_TASKS_PER_CYCLE_ENV,
    ORCHESTRATOR_MIN_PARSE_COVERAGE_ENV,
    ORCHESTRATOR_RETRIEVAL_LIMIT_ENV,
    ORCHESTRATOR_RECENT_CHANGE_LIMIT_ENV,
    ORCHESTRATOR_MAX_LLM_CALLS_PER_TASK_ENV,
    ORCHESTRATOR_TASK_TIME_LIMIT_SECONDS_ENV,
    ORCHESTRATOR_OPLOG_PATH_ENV,
)


def _revision(source_document_id: str = "src-1") -> OrchestratorRevision:
    return OrchestratorRevision(
        source_revision_id="rev-1",
        source_digest="a" * 64,
        revision_document_id=source_document_id,
    )


def _snapshot(**overrides: object) -> SourceTriageSnapshot:
    values: dict[str, object] = {
        "source_document_id": "src-1",
        "operation_mode": "parse_first",
        "raw_text_length": 1000,
        "revision": _revision(),
        "session_phase": "parsed_graph_persisted",
        "session_id": "session-1",
        "active_session_id": "session-1",
        "pending_frontier_items": 0,
        "active_view_coverage": 1.0,
        "uncovered_region": None,
        "redirected": False,
        "last_activity_ms": 100,
    }
    values.update(overrides)
    return SourceTriageSnapshot(**values)  # type: ignore[arg-type]


def _triage(sources: list[SourceTriageSnapshot], **overrides: object):
    gaps: list[RetrievalGap] = list(overrides.pop("retrieval_gaps", []))  # type: ignore[arg-type]
    return triage_maintenance_work(
        OrchestratorTriageInput(
            sources=tuple(sources),
            retrieval_gaps=tuple(gaps),
            recent_change_count=int(overrides.pop("recent_change_count", 0)),
        ),
        max_tasks=int(overrides.pop("max_tasks", 5)),
        min_parse_coverage=float(overrides.pop("min_parse_coverage", 0.6)),
        max_llm_calls_per_task=int(overrides.pop("max_llm_calls_per_task", 8)),
        task_time_limit_seconds=float(overrides.pop("task_time_limit_seconds", 600.0)),
    )


def test_orchestrator_control_defaults_are_disabled(monkeypatch) -> None:
    for name in _ORCHESTRATOR_ENV_NAMES:
        monkeypatch.delenv(name, raising=False)
    state = MaintenanceControlState()
    assert state.orchestrator_enabled is False
    assert state.orchestrator_max_tasks_per_cycle == 5
    assert state.orchestrator_min_parse_coverage == 0.6
    assert state.orchestrator_interval_seconds == 900.0
    assert state.orchestrator_oplog_path is None
    assert MaintenanceControlState.from_mapping({}).orchestrator_enabled is False


def test_orchestrator_control_env_and_update_roundtrip(tmp_path, monkeypatch) -> None:
    for name in _ORCHESTRATOR_ENV_NAMES:
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setenv(ORCHESTRATOR_ENABLED_ENV, "1")
    monkeypatch.setenv(ORCHESTRATOR_MAX_TASKS_PER_CYCLE_ENV, "3")
    assert MaintenanceControlState.from_mapping({}).orchestrator_enabled is True
    assert MaintenanceControlState.from_mapping({}).orchestrator_max_tasks_per_cycle == 3

    control = MaintenanceControl(tmp_path)
    updated = control.update(
        orchestrator_enabled=True,
        orchestrator_max_tasks_per_cycle=4,
        orchestrator_min_parse_coverage=0.4,
        orchestrator_interval_seconds=60,
        orchestrator_oplog_path=str(tmp_path / "changes.jsonl"),
        actor="test",
    )
    assert updated.orchestrator_enabled is True
    assert updated.orchestrator_max_tasks_per_cycle == 4
    assert updated.orchestrator_min_parse_coverage == 0.4
    assert updated.orchestrator_interval_seconds == 60.0
    assert updated.orchestrator_oplog_path == str(tmp_path / "changes.jsonl")

    reloaded = MaintenanceControl(tmp_path).get()
    assert reloaded.orchestrator_enabled is True
    assert reloaded.orchestrator_max_tasks_per_cycle == 4
    assert reloaded.orchestrator_oplog_path == str(tmp_path / "changes.jsonl")


def test_orchestrator_control_update_rejects_out_of_range_values(tmp_path) -> None:
    control = MaintenanceControl(tmp_path)
    with pytest.raises(ValueError):
        control.update(orchestrator_max_tasks_per_cycle=0, actor="test")
    with pytest.raises(ValueError):
        control.update(orchestrator_min_parse_coverage=1.5, actor="test")
    with pytest.raises(ValueError):
        control.update(orchestrator_interval_seconds=0, actor="test")


def test_policy_routes_orchestrator_kind() -> None:
    assert "document_orchestrator_triage" in ORCHESTRATOR_MAINTENANCE_KINDS
    assert (
        workflow_id_for_maintenance_kind("document_orchestrator_triage")
        == "maintenance.orchestrator_triage.v1"
    )


def test_triage_issues_parse_retry_for_failed_session() -> None:
    report = _triage([_snapshot(session_phase="failed", session_id="session-1")])
    assert len(report.tasks) == 1
    task = report.tasks[0]
    assert task.kind == "document_parse_graph"
    assert task.source_document_id == "src-1"
    assert task.reason == "parse_session_failed"
    assert task.prompt_guidance
    assert task.budgets["max_llm_calls"] == 8
    assert task.time_limit_seconds == 600.0
    assert report.skipped == ()


def test_triage_skips_parse_for_redirected_sources() -> None:
    report = _triage(
        [
            _snapshot(
                session_phase="failed",
                redirected=True,
            )
        ]
    )
    assert report.tasks == ()
    assert any(
        skip.source_document_id == "src-1" and skip.reason == "projection_redirected"
        for skip in report.skipped
    )


def test_triage_issues_crosslink_task_for_retrieval_insufficiency() -> None:
    report = _triage(
        [_snapshot()],
        retrieval_gaps=[
            RetrievalGap(
                source_document_id="src-1",
                insufficiency_reason="no_direct_answer",
                created_at_ms=200,
            )
        ],
    )
    crosslink_tasks = [
        task for task in report.tasks if task.kind == "document_propose_crosslinks"
    ]
    assert len(crosslink_tasks) == 1
    task = crosslink_tasks[0]
    assert task.source_document_id == "src-1"
    assert task.reason.startswith("retrieval_insufficient")
    assert "no_direct_answer" in task.prompt_guidance
    assert task.quota["max_items"] == 1


def test_triage_issues_finer_parse_for_coarse_coverage() -> None:
    report = _triage(
        [
            _snapshot(
                session_phase="parsed_graph_persisted",
                active_view_coverage=0.2,
                uncovered_region=(200, 800),
            )
        ]
    )
    assert len(report.tasks) == 1
    task = report.tasks[0]
    assert task.kind == "document_reparse_region"
    assert task.reason == "parse_coverage_below_threshold"
    assert task.region == (200, 800)


def test_triage_caps_tasks_orders_by_recent_activity_and_dedupes() -> None:
    sources = [
        _snapshot(source_document_id="src-old", session_phase="failed", last_activity_ms=10),
        _snapshot(source_document_id="src-new", session_phase="failed", last_activity_ms=900),
        _snapshot(source_document_id="src-mid", session_phase="review_required", last_activity_ms=500),
        _snapshot(source_document_id="src-new", session_phase="failed", last_activity_ms=900),
        _snapshot(
            source_document_id="src-coarse",
            session_phase="parsed_graph_persisted",
            active_view_coverage=0.1,
            uncovered_region=(0, 900),
            last_activity_ms=950,
        ),
    ]
    report = _triage(sources, max_tasks=2)
    assert len(report.tasks) == 2
    assert report.tasks[0].source_document_id == "src-new"
    assert report.tasks[1].source_document_id == "src-mid"
    kinds = {task.source_document_id: task.kind for task in report.tasks}
    assert kinds == {"src-new": "document_parse_graph", "src-mid": "document_parse_graph"}
