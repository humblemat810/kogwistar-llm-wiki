from __future__ import annotations

from types import SimpleNamespace

import pytest

from kogwistar_llm_wiki.daemons.maintenance_daemon import MaintenanceDaemonRuntime
from kogwistar_llm_wiki.maintenance.maintenance_control import (
    MaintenanceControl,
    MaintenanceControlState,
)


def test_control_state_parses_rate_limit_fields_with_env_defaults(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.delenv("LLM_WIKI_MAINTENANCE_CALL_INTERVAL_MS", raising=False)
    monkeypatch.delenv("LLM_WIKI_MAINTENANCE_JOB_COOLDOWN_MS", raising=False)

    state = MaintenanceControlState.from_mapping({})
    assert state.maintenance_call_interval_ms == 0
    assert state.maintenance_job_cooldown_ms == 0

    monkeypatch.setenv("LLM_WIKI_MAINTENANCE_CALL_INTERVAL_MS", "250")
    state = MaintenanceControlState.from_mapping({})
    assert state.maintenance_call_interval_ms == 250

    state = MaintenanceControlState.from_mapping({"maintenance_job_cooldown_ms": "75"})
    assert state.maintenance_job_cooldown_ms == 75


def test_control_update_persists_rate_limit_fields(tmp_path) -> None:
    control = MaintenanceControl(tmp_path)
    state = control.update(
        maintenance_call_interval_ms=120,
        maintenance_job_cooldown_ms=30,
        actor="test",
    )
    assert state.maintenance_call_interval_ms == 120
    assert state.maintenance_job_cooldown_ms == 30

    reloaded = MaintenanceControl(tmp_path).get()
    assert reloaded.maintenance_call_interval_ms == 120
    assert reloaded.maintenance_job_cooldown_ms == 30


def test_runtime_applies_control_rate_limits_to_worker() -> None:
    runtime = MaintenanceDaemonRuntime.__new__(MaintenanceDaemonRuntime)
    worker = SimpleNamespace(
        request_enabled=False,
        background_enabled=False,
        fair_scheduling=False,
        maintenance_call_interval_ms=0,
        maintenance_job_cooldown_ms=0,
    )
    runtime._worker = worker
    runtime.control_state = MaintenanceControlState(
        request_enabled=True,
        background_enabled=True,
        maintenance_call_interval_ms=200,
        maintenance_job_cooldown_ms=50,
    )
    runtime._effective_profile_ladder = lambda _state: False

    runtime._apply_control_to_worker()

    assert worker.request_enabled is True
    assert worker.background_enabled is True
    assert worker.fair_scheduling is False
    assert worker.maintenance_call_interval_ms == 200
    assert worker.maintenance_job_cooldown_ms == 50
