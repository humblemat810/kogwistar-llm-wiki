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
from kogwistar_llm_wiki import worker as wiki_worker_module
from kogwistar_llm_wiki.cli.argument_parser import build_argument_parser
from kogwistar_llm_wiki.maintenance import worker_execution as worker_execution_module
from kogwistar_llm_wiki.maintenance.crosslink_proposals import CrosslinkEvidence
from kogwistar_llm_wiki.maintenance.maintenance_control import MaintenanceControlState
from kogwistar_llm_wiki.maintenance.maintenance_strategies import MaintenanceJobExecutionContext
from kogwistar_llm_wiki.maintenance.worker_execution import (
    MaintenanceExecutionWorkerMixin,
)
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

    def time(self) -> float:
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


def _build_crosslink_pacing_worker(
    monkeypatch: pytest.MonkeyPatch,
    fake: _FakeTime,
    *,
    invoke_result: object = None,
    invoke_error: BaseException | None = None,
) -> tuple[MaintenanceExecutionWorkerMixin, MaintenanceJobExecutionContext, CrosslinkEvidence]:
    """Build a worker whose default crosslink provider path paces with ``fake``."""

    class Structured:
        def invoke(self, _messages, *, config):
            fake.now += 2.0  # Simulated provider call duration.
            if invoke_error is not None:
                raise invoke_error
            return invoke_result

    class ChatModel:
        def with_structured_output(self, _schema):
            return Structured()

    monkeypatch.setattr(
        "kg_doc_parser.workflow_ingest.build_chat_model_for_role",
        lambda *_args: ChatModel(),
    )
    monkeypatch.setattr(worker_execution_module, "time", fake)

    class Worker(MaintenanceExecutionWorkerMixin):
        pass

    worker = object.__new__(Worker)
    worker.provider_settings = SimpleNamespace(
        parser=SimpleNamespace(provider="fake", model="fake-model")
    )
    worker.crosslink_proposer = None
    worker.crosslink_critic = None
    worker.maintenance_call_interval_ms = 20000
    worker._last_provider_call_monotonic = fake.now
    worker._reserve_crosslink_provider_call = lambda _ctx, _reason: None
    worker._crosslink_prompt_context = lambda _evidence, _ctx: {
        "nodes": [],
        "edges": [],
        "omitted_nodes": 0,
        "omitted_edges": 0,
        "estimated_tokens": 0,
        "characters": 0,
        "budget": {"max_nodes": 0, "max_edges": 0},
    }
    ctx = MaintenanceJobExecutionContext(
        workspace_id="ws-pacing",
        job=None,
        job_id="job-pacing",
        payload={"workspace_id": "ws-pacing"},
        request_node=None,
        request_node_id="req-pacing",
        lane_message_id="",
        maintenance_kind="document_propose_crosslinks",
    )
    evidence = CrosslinkEvidence(
        evidence_id="evidence-pacing",
        node_id="node-pacing",
        source_document_id="logical-pacing",
        source_revision_id="revision-pacing",
        revision_document_id="revision-document-pacing",
        source_digest="a" * 64,
        start_char=0,
        end_char=5,
        excerpt="usage",
    )
    return worker, ctx, evidence


def test_crosslink_proposer_default_path_enforces_call_interval_after_call(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    fake = _FakeTime()
    worker, ctx, evidence = _build_crosslink_pacing_worker(
        monkeypatch, fake, invoke_result={"parsed": {"groups": []}}
    )

    result = worker._invoke_crosslink_proposer([evidence], ctx)

    assert result == {"groups": []}
    assert fake.slept == [pytest.approx(18.0)]
    assert worker._last_provider_call_monotonic == pytest.approx(1020.0)


def test_crosslink_proposer_default_path_enforces_interval_when_invoke_fails(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    fake = _FakeTime()
    worker, ctx, evidence = _build_crosslink_pacing_worker(
        monkeypatch, fake, invoke_error=RuntimeError("provider unavailable")
    )

    with pytest.raises(RuntimeError, match="provider unavailable"):
        worker._invoke_crosslink_proposer([evidence], ctx)

    assert fake.slept == [pytest.approx(18.0)]


def test_crosslink_critic_default_path_enforces_interval_on_invalid_result(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    fake = _FakeTime()
    worker, ctx, evidence = _build_crosslink_pacing_worker(
        monkeypatch, fake, invoke_result="garbage"
    )

    with pytest.raises(TypeError, match="crosslink critic returned an invalid structured result"):
        worker._invoke_crosslink_critic(
            {"group_id": "group-pacing"},
            [evidence.model_dump(mode="json")],
            ctx,
        )

    assert fake.slept == [pytest.approx(18.0)]


class _FakeJobs:
    def __init__(self, batches: list[list[object]]) -> None:
        self.batches = list(batches)

    def require_available(self, claim: bool = False) -> None:
        return None

    def claim(self, *, limit: int, lease_seconds: int, namespace: object) -> list[object]:
        if self.batches:
            return self.batches.pop(0)
        return []

    def requeue_at_tail(self, job: object, delay_seconds: int = 1) -> None:
        return None


def _build_cooldown_worker(
    monkeypatch: pytest.MonkeyPatch,
    fake: _FakeTime,
    *,
    cooldown_ms: int,
) -> tuple[object, list[object]]:
    jobs = _FakeJobs(
        [
            [
                SimpleNamespace(job_id="job-1", payload={}, claim_token="token-1"),
                SimpleNamespace(job_id="job-2", payload={}, claim_token="token-2"),
            ]
        ]
    )
    worker = object.__new__(wiki_worker_module.MaintenanceWorker)
    worker.engines = SimpleNamespace(conversation=SimpleNamespace(jobs=jobs))
    worker._emit_trace = lambda *_args, **_kwargs: None
    worker.fair_scheduling = False
    worker.maintenance_job_cooldown_ms = cooldown_ms
    worker._last_job_completed_monotonic = 0.0
    worker.lease_seconds = 150
    worker.background_enabled = True
    worker.request_enabled = True
    handled: list[object] = []
    worker._handle_job = lambda workspace_id, job: handled.append(job)
    monkeypatch.setattr(wiki_worker_module, "time", fake)
    return worker, handled


def test_maintenance_job_cooldown_applies_between_jobs_in_claim_batch(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    fake = _FakeTime()
    worker, handled = _build_cooldown_worker(monkeypatch, fake, cooldown_ms=5000)

    worker.process_pending_jobs("ws-cooldown")

    assert [job.job_id for job in handled] == ["job-1", "job-2"]
    assert fake.slept == [pytest.approx(5.0)]
    assert worker._last_job_completed_monotonic == pytest.approx(1005.0 * 1000)


def test_maintenance_job_cooldown_disabled_never_sleeps(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    fake = _FakeTime()
    worker, handled = _build_cooldown_worker(monkeypatch, fake, cooldown_ms=0)

    worker.process_pending_jobs("ws-cooldown")

    assert [job.job_id for job in handled] == ["job-1", "job-2"]
    assert fake.slept == []


def test_daemon_cli_maintenance_flags_read_env_defaults(
    tmp_path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("LLM_WIKI_MAINTENANCE_CALL_INTERVAL_MS", "20000")
    monkeypatch.setenv("LLM_WIKI_MAINTENANCE_JOB_COOLDOWN_MS", "7000")
    parser = build_argument_parser(defaultdict(lambda: lambda args: None))
    args = parser.parse_args(
        ["--data-dir", str(tmp_path), "daemon", "maintenance", "--workspace", "ws-env"]
    )
    assert args.maintenance_call_interval_ms == 20000
    assert args.maintenance_job_cooldown_ms == 7000


def test_control_state_explicit_zero_overrides_env_default(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A persisted control value wins over the deployment env default."""

    monkeypatch.setenv("LLM_WIKI_MAINTENANCE_CALL_INTERVAL_MS", "250")
    state = MaintenanceControlState.from_mapping({"maintenance_call_interval_ms": 0})
    assert state.maintenance_call_interval_ms == 0
