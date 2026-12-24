from __future__ import annotations

from types import SimpleNamespace

import pytest
from pydantic import ValidationError

import kogwistar_llm_wiki.maintenance.observation_critic as critic_module
from kogwistar_llm_wiki.daemons.maintenance_daemon import MaintenanceDaemonRuntime
from kogwistar_llm_wiki.maintenance.maintenance_control import MaintenanceControl
from kogwistar_llm_wiki.maintenance.maintenance_observation import (
    MaintenanceObservationFrame,
    ObservationFinding,
    ObservationSubject,
    assess_observation_frame,
    build_observation_frame,
)
from kogwistar_llm_wiki.maintenance.observation_critic import (
    ObservationCriticOutput,
    build_observation_critic,
    is_context_window_error,
    safe_observation_critic_error_code,
)
from kogwistar_llm_wiki.maintenance.worker_observation import (
    MaintenanceObservationWorkerMixin,
)
from kogwistar_llm_wiki.worker import MaintenanceWorker


class _StructuredResponse:
    def __init__(self, output: object) -> None:
        self.output = output

    def invoke(self, _messages: object) -> dict[str, object]:
        return {"parsed": self.output}


class _Model:
    def __init__(self, output: object) -> None:
        self.output = output
        self.schema: type | None = None

    def with_structured_output(self, schema: type) -> _StructuredResponse:
        self.schema = schema
        return _StructuredResponse(self.output)


class _FailingResponse:
    def __init__(self, error: Exception) -> None:
        self.error = error

    def invoke(self, _messages: object) -> object:
        raise self.error


class _FailingModel:
    def __init__(self, error: Exception) -> None:
        self.error = error

    def with_structured_output(self, _schema: type) -> _FailingResponse:
        return _FailingResponse(self.error)


def _frame() -> MaintenanceObservationFrame:
    subject = ObservationSubject(
        kind="node",
        subject_id="node-1",
        workspace_id="demo",
        namespace="ws:demo:g:curated_kg",
    )
    return build_observation_frame(
        subject,
        source_context=[{"id": "node-1", "label": "Unknown chip"}],
    )


def test_provider_critic_returns_only_schema_valid_evidence_bound_findings(monkeypatch) -> None:
    finding = ObservationFinding(
        code="weak_label",
        verdict="weak_label",
        severity="warning",
        subject_id="node-1",
        evidence_ids=("node-1",),
        message="The label is underspecified.",
        recommended_action="review_parent",
    )
    model = _Model({"findings": [finding.model_dump(mode="json")]})
    monkeypatch.setattr(critic_module, "build_chat_model", lambda *_args: model)
    critic = build_observation_critic(SimpleNamespace(parser=object()))

    result = critic(_frame(), SimpleNamespace())

    assert result == {"status": "succeeded", "findings": [finding]}
    assert model.schema is not None


def test_provider_critic_output_is_bounded_to_four_concise_findings() -> None:
    finding = ObservationFinding(
        code="weak_label",
        verdict="weak_label",
        severity="warning",
        subject_id="node-1",
        evidence_ids=("node-1",),
        message="x" * 201,
    )
    with pytest.raises(ValueError, match="must not exceed 200 characters"):
        ObservationCriticOutput(findings=(finding,))

    concise = finding.model_copy(update={"message": "x" * 200})
    with pytest.raises(ValueError):
        ObservationCriticOutput(findings=(concise,) * 5)


@pytest.mark.parametrize(
    "finding_data",
    [
        {
            "code": "weak_label",
            "verdict": "weak_label",
            "severity": "warning",
            "subject_id": "different-node",
            "evidence_ids": ["node-1"],
            "message": "wrong target",
        },
        {
            "code": "ungrounded",
            "verdict": "ungrounded",
            "severity": "error",
            "subject_id": "node-1",
            "evidence_ids": ["invented-id"],
            "message": "invented evidence",
        },
        {
            "code": "weak_label",
            "verdict": "weak_label",
            "severity": "warning",
            "subject_id": "node-1",
            "evidence_ids": [],
            "message": "no cited evidence",
        },
    ],
)
def test_provider_critic_rejects_wrong_subject_or_ungrounded_findings(
    monkeypatch, finding_data: dict[str, object]
) -> None:
    model = _Model({"findings": [finding_data]})
    monkeypatch.setattr(critic_module, "build_chat_model", lambda *_args: model)
    critic = build_observation_critic(SimpleNamespace(parser=object()))

    with pytest.raises(ValueError):
        critic(_frame(), SimpleNamespace())


def test_provider_critic_builds_provider_lazily_and_reuses_it(monkeypatch) -> None:
    builds: list[object] = []
    model = _Model({"findings": []})
    monkeypatch.setattr(
        critic_module,
        "build_chat_model",
        lambda *_args: builds.append(object()) or model,
    )
    critic = build_observation_critic(SimpleNamespace(parser=object()))

    assert builds == []
    critic(_frame(), SimpleNamespace())
    critic(_frame(), SimpleNamespace())

    assert len(builds) == 1


def test_critic_disables_adapter_retries_independent_of_provider(monkeypatch) -> None:
    from kg_doc_parser.workflow_ingest.providers import ProviderEndpointConfig

    captured: list[object] = []
    model = _Model({"findings": []})
    monkeypatch.setattr(
        critic_module,
        "build_chat_model",
        lambda spec: captured.append(spec) or model,
    )
    critic = build_observation_critic(
        SimpleNamespace(parser=ProviderEndpointConfig(provider="openai", max_retries=4))
    )

    critic(_frame(), SimpleNamespace())

    assert captured[0].provider == "openai"
    assert captured[0].max_retries == 0


def test_provider_change_rebuilds_default_critic_but_preserves_injected_critic(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    built_for: list[tuple[object, dict[str, object]]] = []

    def replacement_critic(*_args: object, **_kwargs: object) -> dict[str, object]:
        return {"status": "succeeded", "findings": []}

    monkeypatch.setattr(
        "kogwistar_llm_wiki.worker.build_observation_critic",
        lambda settings, **kwargs: built_for.append((settings, kwargs))
        or replacement_critic,
    )
    provider_settings = SimpleNamespace(parser=object())

    default_worker = SimpleNamespace(_uses_default_observation_critic=True)
    MaintenanceWorker.set_provider_settings(default_worker, provider_settings)
    assert default_worker.provider_settings is provider_settings
    assert default_worker.observation_critic is replacement_critic
    assert built_for == [(provider_settings, {"prompt_guidance": None})]

    def custom_critic(*_args: object) -> dict[str, object]:
        return {"status": "succeeded", "findings": []}

    injected_worker = SimpleNamespace(
        _uses_default_observation_critic=False,
        observation_critic=custom_critic,
    )
    MaintenanceWorker.set_provider_settings(injected_worker, provider_settings)
    assert injected_worker.observation_critic is custom_critic


@pytest.mark.parametrize(
    "message",
    [
        "maximum context length is 4768 tokens",
        "prompt is too long for this model",
        "request exceeds the available context size (n_ctx)",
        "input token count exceeds the maximum number of tokens",
    ],
)
def test_context_window_errors_are_detected_across_provider_wording(message: str) -> None:
    assert is_context_window_error(RuntimeError(message))


def test_context_error_in_cause_is_detected() -> None:
    try:
        try:
            raise ValueError("maximum context length exceeded")
        except ValueError as cause:
            raise RuntimeError("provider request failed") from cause
    except RuntimeError as error:
        assert is_context_window_error(error)


def test_provider_specific_context_overflow_exception_type_is_detected() -> None:
    class AnthropicContextOverflowError(Exception):
        pass

    assert is_context_window_error(AnthropicContextOverflowError("request rejected"))


def test_truncated_length_finish_is_output_limit_not_context_blocker() -> None:
    class LengthFinishReasonError(Exception):
        pass

    error = LengthFinishReasonError("Could not parse response content as the length limit was reached")
    assert not is_context_window_error(error)
    assert safe_observation_critic_error_code(error) == "output_token_limit"


def test_critic_failure_diagnostics_are_safe_and_classified() -> None:
    with pytest.raises(ValidationError) as captured:
        ObservationCriticOutput.model_validate(
            {"findings": [{"untrusted_field": "private model response"}]}
        )

    assert safe_observation_critic_error_code(captured.value) == "structured_schema_validation"
    assert (
        safe_observation_critic_error_code(
            ValueError("critic finding must cite evidence IDs present in the observation frame")
        )
        == "finding_evidence_unmatched"
    )
    assert safe_observation_critic_error_code(ValueError("private model response")) == (
        "invalid_critic_output"
    )


def test_observation_critic_rejects_wrong_top_level_provider_shape() -> None:
    with pytest.raises(ValidationError):
        ObservationCriticOutput.model_validate(
            {"semantic_boundaries": {"blocks": []}}
        )


def test_context_limit_blocks_critic_and_pauses_durable_background_control(
    monkeypatch: pytest.MonkeyPatch, tmp_path
) -> None:
    monkeypatch.setattr(
        critic_module,
        "build_chat_model",
        lambda *_args: _FailingModel(RuntimeError("maximum context length exceeded")),
    )
    critic = build_observation_critic(SimpleNamespace(parser=object()))
    control = MaintenanceControl(tmp_path)
    control.update(background_enabled=True)
    traces: list[dict[str, object]] = []
    worker = SimpleNamespace(
        observation_critic=critic,
        context_limit_sink=lambda: MaintenanceDaemonRuntime._stop_for_context_limit(
            SimpleNamespace(
                control=control,
                control_state=control.get(),
                _worker=SimpleNamespace(),
            )
        ),
        _emit_trace=lambda event, **fields: traces.append({"event": event, **fields}),
    )
    ctx = SimpleNamespace(
        workspace_id="demo",
        job_id="job-context-overflow",
        payload={"budgets": {"max_llm_calls": 1}},
    )

    status, _ = MaintenanceObservationWorkerMixin._run_observation_critic(worker, ctx, _frame())
    assessment = assess_observation_frame(_frame(), critic_status=status)

    persisted = MaintenanceControl(tmp_path).get()
    assert status == "blocked_context"
    assert assessment.critic_status == "blocked_context"
    assert assessment.continuation_allowed is False
    assert persisted.background_enabled is False
    assert persisted.request_enabled is False
    assert persisted.status_reason == "blocked_context_window"
    restarted_control = MaintenanceControl(tmp_path)
    assert restarted_control.get().request_enabled is False
    assert restarted_control.get().background_enabled is False
    assert any(item["event"] == "maintenance_observation_context_limit_blocked" for item in traces)


def test_output_token_limit_fails_critic_without_pausing_background_control(
    monkeypatch: pytest.MonkeyPatch, tmp_path
) -> None:
    class LengthFinishReasonError(Exception):
        pass

    monkeypatch.setattr(
        critic_module,
        "build_chat_model",
        lambda *_args: _FailingModel(LengthFinishReasonError("completion was truncated")),
    )
    critic = build_observation_critic(SimpleNamespace(parser=object()))
    control = MaintenanceControl(tmp_path)
    control.update(background_enabled=True)
    traces: list[dict[str, object]] = []
    worker = SimpleNamespace(
        observation_critic=critic,
        context_limit_sink=lambda: MaintenanceDaemonRuntime._stop_for_context_limit(
            SimpleNamespace(
                control=control,
                control_state=control.get(),
                _worker=SimpleNamespace(),
            )
        ),
        _emit_trace=lambda event, **fields: traces.append({"event": event, **fields}),
    )
    ctx = SimpleNamespace(
        workspace_id="demo",
        job_id="job-output-limit",
        payload={"budgets": {"max_llm_calls": 1}},
    )

    status, findings = MaintenanceObservationWorkerMixin._run_observation_critic(
        worker, ctx, _frame()
    )

    assert status == "failed"
    assert findings == ()
    assert MaintenanceControl(tmp_path).get().background_enabled is True
    assert any(
        item.get("event") == "maintenance_observation_critic_failed"
        and item.get("error_code") == "output_token_limit"
        for item in traces
    )
    assert not any(
        item.get("event") == "maintenance_observation_context_limit_blocked"
        for item in traces
    )


def test_parser_context_overflow_marks_job_final_and_does_not_retry() -> None:
    job = SimpleNamespace(
        job_id="job-parse-overflow",
        payload={"mode": "background"},
        claim_token="claim-parse-overflow",
    )
    queued_request = SimpleNamespace(
        job_id="job-request-after-overflow",
        payload={"mode": "request"},
        claim_token="claim-request-after-overflow",
    )
    failed: list[tuple[object, ...]] = []
    retried: list[object] = []
    requeued: list[object] = []
    paused: list[bool] = []
    traces: list[dict[str, object]] = []

    class Jobs:
        def __init__(self) -> None:
            self.claims = [[job, queued_request], []]

        def require_available(self, **_kwargs: object) -> None:
            return None

        def claim(self, **_kwargs: object) -> list[object]:
            return self.claims.pop(0)

        def mark_failed(self, *args: object, **kwargs: object) -> None:
            failed.append((*args, kwargs))

        def retry_or_fail(self, claimed_job: object, _error: Exception) -> None:
            retried.append(claimed_job)

        def requeue_at_tail(self, queued_job: object, *, delay_seconds: int) -> None:
            assert delay_seconds == 1
            requeued.append(queued_job)

    worker = object.__new__(MaintenanceWorker)
    jobs = Jobs()
    worker.engines = SimpleNamespace(conversation=SimpleNamespace(jobs=jobs))
    worker.fair_scheduling = False
    worker.background_enabled = True
    worker.request_enabled = True
    worker.context_limit_sink = lambda: paused.append(True)
    worker._emit_trace = lambda event, **fields: traces.append({"event": event, **fields})
    worker._handle_job = lambda *_args: (_ for _ in ()).throw(
        RuntimeError("maximum context length exceeded (llama.cpp n_ctx)")
    )

    MaintenanceWorker.process_pending_jobs(worker, "demo")

    assert len(failed) == 1
    assert failed[0][0] == "job-parse-overflow"
    assert failed[0][2] == {"final": True, "claim_token": "claim-parse-overflow"}
    assert retried == []
    assert requeued == [queued_request]
    assert paused == [True]
    assert worker.background_enabled is False
    assert worker.request_enabled is False
    assert any(item["event"] == "maintenance_job_failed_context_limit" for item in traces)


def test_worker_observation_critic_consumes_job_call_budget_once() -> None:
    calls: list[object] = []
    traces: list[dict[str, object]] = []
    worker = SimpleNamespace(
        observation_critic=lambda _frame, _ctx: calls.append(object())
        or {"status": "succeeded", "findings": []},
        _emit_trace=lambda event, **fields: traces.append({"event": event, **fields}),
    )
    ctx = SimpleNamespace(
        workspace_id="demo",
        job_id="job-1",
        payload={"budgets": {"max_llm_calls": 1}},
    )

    first_status, first_findings = MaintenanceObservationWorkerMixin._run_observation_critic(
        worker, ctx, _frame()
    )
    second_status, second_findings = MaintenanceObservationWorkerMixin._run_observation_critic(
        worker, ctx, _frame()
    )

    assert first_status == "succeeded" and first_findings == ()
    assert second_status == "failed" and second_findings == ()
    assert len(calls) == 1
    assert ctx.payload["maintenance_budget_state"]["call_used"] == 1
    assert traces[0]["event"] == "maintenance_observation_critic_budget_exhausted"


def test_worker_critic_failure_trace_excludes_exception_text() -> None:
    traces: list[dict[str, object]] = []
    worker = SimpleNamespace(
        observation_critic=lambda *_args: (_ for _ in ()).throw(
            ValueError("untrusted provider response must not be logged")
        ),
        _emit_trace=lambda event, **fields: traces.append({"event": event, **fields}),
    )
    ctx = SimpleNamespace(
        workspace_id="demo",
        job_id="job-failed-critic",
        payload={"budgets": {"max_llm_calls": 1}},
    )

    status, findings = MaintenanceObservationWorkerMixin._run_observation_critic(
        worker, ctx, _frame()
    )

    failure = next(item for item in traces if item["event"] == "maintenance_observation_critic_failed")
    assert status == "failed" and findings == ()
    assert failure["error_code"] == "invalid_critic_output"
    assert "untrusted provider response" not in str(failure)


def test_unavailable_expansion_session_does_not_enqueue_continuation() -> None:
    traces: list[dict[str, object]] = []
    worker = SimpleNamespace(
        _emit_trace=lambda event, **fields: traces.append({"event": event, **fields}),
    )
    ctx = SimpleNamespace(
        workspace_id="demo",
        request_node_id="request-1",
        job_id="job-1",
        payload={
            "maintenance_round": 0,
            "maintenance_max_rounds": 2,
            "budgets": {"max_steps": 2},
            "maintenance_budget_state": {"step_used": 0},
        },
    )

    scheduled = MaintenanceObservationWorkerMixin._schedule_observation_continuation(
        worker, ctx, "expand_children", True
    )

    assert scheduled is False
    assert traces == [
        {
            "event": "maintenance_observation_continuation_blocked",
            "workspace_id": "demo",
            "job_id": "job-1",
            "action": "expand_children",
            "reason": "durable_parse_session_missing",
        }
    ]
