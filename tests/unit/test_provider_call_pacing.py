"""Regression coverage for provider-call pacing on maintenance parse and ingest.

Downstream report: the durable layered parse path issued provider calls
back-to-back because ``maintenance_call_interval_ms`` was only enforced on
the cross-link/review branches. These tests freeze the fix: the parse path
must honour the same interval knob, and the ingest path must expose its own
``ingest_call_interval_ms`` knob.
"""

from __future__ import annotations

from collections import defaultdict
from types import SimpleNamespace

import pytest

from kogwistar_llm_wiki import IngestPipeline, IngestPipelineRequest
from kogwistar_llm_wiki.cli.argument_parser import build_argument_parser
from kogwistar_llm_wiki.maintenance.worker_parse import (
    DurableParseMaintenanceWorkerMixin,
)
from kogwistar_llm_wiki.parsing.layered_workflow import gate_provider_call_events
from kogwistar_llm_wiki.providers import call_pacing
from kogwistar_llm_wiki.providers.call_pacing import IntervalProviderCallPacer


class _FakeTime:
    def __init__(self) -> None:
        self.now = 1000.0
        self.slept: list[float] = []

    def monotonic(self) -> float:
        return self.now

    def sleep(self, seconds: float) -> None:
        self.slept.append(seconds)
        self.now += seconds


def test_interval_pacer_enforces_minimum_gap_between_calls(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    fake = _FakeTime()
    monkeypatch.setattr(call_pacing, "time", fake)
    pacer = IntervalProviderCallPacer(200)

    pacer.enforce()
    assert fake.slept == []

    pacer.enforce()
    assert fake.slept == [pytest.approx(0.2)]

    pacer.enforce()
    assert fake.slept == [pytest.approx(0.2), pytest.approx(0.2)]


def test_interval_pacer_zero_interval_never_sleeps(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    fake = _FakeTime()
    monkeypatch.setattr(call_pacing, "time", fake)
    pacer = IntervalProviderCallPacer(0)

    pacer.enforce()
    pacer.enforce()
    assert fake.slept == []


def test_gate_provider_call_events_gates_only_provider_call_stage() -> None:
    gated_calls: list[int] = []
    recorded: list[tuple[str, dict[str, object]]] = []

    def base(stage: str, **extra: object) -> None:
        recorded.append((stage, extra))

    gated = gate_provider_call_events(base, lambda: gated_calls.append(1))

    gated("workflow_layered_parse_start")
    assert gated_calls == []

    gated("workflow_provider_call", success=True)
    assert gated_calls == [1]
    assert recorded == [
        ("workflow_layered_parse_start", {}),
        ("workflow_provider_call", {"success": True}),
    ]


def test_gate_provider_call_events_passthrough_without_gate() -> None:
    def base(stage: str, **extra: object) -> None:
        return None

    assert gate_provider_call_events(base, None) is base


def _layered_request() -> IngestPipelineRequest:
    return IngestPipelineRequest(
        workspace_id="demo",
        source_uri="file:///contracts/acme.txt",
        title="Acme Contract",
        raw_text="Acme shall pay within 30 days.",
        parser_mode="openai",
        parser_lane="workflow_layered",
        llm_provider="azure_openai",
        llm_model="gpt4o",
    )


def _fake_layered_parse(captured: dict[str, object]):
    def fake_run_workflow_layered_parse(**kwargs):
        captured.update(kwargs)
        return SimpleNamespace(
            semantic_tree=SimpleNamespace(title=kwargs["title"]),
            graph_payload={"nodes": [], "edges": []},
            evaluation={"basic_sense_verdict": "good"},
            diagnostics={"parser_lane": "workflow_layered"},
            usage_summary={},
            usage_events=[],
            layer_log=[],
            parse_session={"mode": "workflow_layered"},
        )

    return fake_run_workflow_layered_parse


def test_parse_source_forwards_ingest_interval_pacer_as_gate(
    namespace_engines,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    captured: dict[str, object] = {}
    monkeypatch.setattr(
        "kogwistar_llm_wiki.ingest_pipeline.run_workflow_layered_parse",
        _fake_layered_parse(captured),
    )
    fake = _FakeTime()
    monkeypatch.setattr(call_pacing, "time", fake)

    pipeline = IngestPipeline(namespace_engines, ingest_call_interval_ms=250)
    pipeline.parse_source(request=_layered_request(), source_document_id="doc-1")

    gate = captured.get("provider_call_gate")
    assert callable(gate)

    gate()
    assert fake.slept == []
    gate()
    assert fake.slept == [pytest.approx(0.25)]


def test_parse_source_without_interval_forwards_no_gate(
    namespace_engines,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    captured: dict[str, object] = {}
    monkeypatch.setattr(
        "kogwistar_llm_wiki.ingest_pipeline.run_workflow_layered_parse",
        _fake_layered_parse(captured),
    )

    pipeline = IngestPipeline(namespace_engines)
    pipeline.parse_source(request=_layered_request(), source_document_id="doc-1")

    assert captured.get("provider_call_gate") is None


class _GateHarness(DurableParseMaintenanceWorkerMixin):
    def __init__(self) -> None:
        self.maintenance_call_interval_ms = 0
        self.enforce_calls = 0

    def _enforce_provider_call_interval(self, ctx=None) -> None:
        self.enforce_calls += 1


def test_maintenance_worker_gate_is_none_when_interval_disabled() -> None:
    harness = _GateHarness()
    assert harness._provider_call_gate() is None


def test_maintenance_worker_gate_delegates_to_worker_throttle() -> None:
    harness = _GateHarness()
    harness.maintenance_call_interval_ms = 500

    gate = harness._provider_call_gate()
    assert callable(gate)

    gate()
    gate()
    assert harness.enforce_calls == 2


def test_cli_exposes_ingest_call_interval_flag(tmp_path) -> None:
    parser = build_argument_parser(defaultdict(lambda: lambda args: None))
    subparsers_action = next(
        action
        for action in parser._subparsers._group_actions
        if hasattr(action, "choices")
    )
    choices = subparsers_action.choices
    for name in ("ingest", "mcp", "serve", "workbench"):
        assert "--ingest-call-interval-ms" in choices[name].format_help(), name

    args = parser.parse_args(
        [
            "--data-dir",
            str(tmp_path),
            "ingest",
            "--workspace",
            "ws",
            "--source",
            "doc.md",
            "--ingest-call-interval-ms",
            "123",
        ]
    )
    assert args.ingest_call_interval_ms == 123


def test_cli_ingest_call_interval_flag_reads_environment_default(
    tmp_path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("LLM_WIKI_INGEST_CALL_INTERVAL_MS", "456")
    parser = build_argument_parser(defaultdict(lambda: lambda args: None))
    args = parser.parse_args(
        ["--data-dir", str(tmp_path), "ingest", "--workspace", "ws", "--source", "doc.md"]
    )
    assert args.ingest_call_interval_ms == 456
