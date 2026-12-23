"""Regression coverage: layered parse gate forwarding.

Downstream report: the maintenance worker builds ``IngestPipeline`` with a
``provider_call_gate`` and the ingest path forwards it through the public
``ingest_pipeline.run_workflow_layered_parse`` seam. That seam resolves to the
``longrun_parser_worker`` facade, which accepted neither nor forwarded the
gate, so every ``workflow_layered`` parse from the maintenance worker failed
with ``TypeError: run_workflow_layered_parse() got an unexpected keyword
argument 'provider_call_gate'`` instead of being paced. These tests freeze the
fix: the facade must accept the gate, forward it to the gated implementation,
keep its existing forwarding contract, and the real facade path must pace
``workflow_provider_call`` events through the configured interval.
"""

from __future__ import annotations

from pathlib import Path
from types import SimpleNamespace
from typing import Any

import pytest
from kg_doc_parser.workflow_ingest import service as workflow_service
from kg_doc_parser.workflow_ingest.providers import (
    ProviderEndpointConfig,
    WorkflowProviderSettings,
)

from kogwistar_llm_wiki import ingest_pipeline
from kogwistar_llm_wiki import longrun_parser_worker as worker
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


def _provider_settings() -> WorkflowProviderSettings:
    return WorkflowProviderSettings(
        parser=ProviderEndpointConfig(provider="fake", model="fake-model"),
    )


def _capture_forwarded_kwargs(
    monkeypatch: pytest.MonkeyPatch,
) -> dict[str, Any]:
    captured: dict[str, Any] = {}

    def fake_run_workflow_layered_parse(**kwargs: Any) -> SimpleNamespace:
        captured.update(kwargs)
        return SimpleNamespace()

    monkeypatch.setattr(
        worker, "_run_workflow_layered_parse", fake_run_workflow_layered_parse
    )
    return captured


def test_ingest_seam_facade_accepts_and_forwards_provider_call_gate(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    captured = _capture_forwarded_kwargs(monkeypatch)

    def gate() -> None:
        return None

    ingest_pipeline.run_workflow_layered_parse(
        source_document_id="doc-1",
        title="Demo",
        raw_text="Alpha",
        provider_settings=_provider_settings(),
        engine_dir=tmp_path / "engine",
        provider_call_gate=gate,
    )

    assert captured["provider_call_gate"] is gate


def test_facade_forwards_gate_none_by_default(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    captured = _capture_forwarded_kwargs(monkeypatch)

    ingest_pipeline.run_workflow_layered_parse(
        source_document_id="doc-1",
        title="Demo",
        raw_text="Alpha",
        provider_settings=_provider_settings(),
        engine_dir=tmp_path / "engine",
    )

    assert "provider_call_gate" in captured
    assert captured["provider_call_gate"] is None


def test_facade_preserves_existing_forwarded_contract(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    captured = _capture_forwarded_kwargs(monkeypatch)
    settings = _provider_settings()
    engine_dir = tmp_path / "engine"

    ingest_pipeline.run_workflow_layered_parse(
        source_document_id="doc-1",
        title="Demo",
        raw_text="Alpha",
        provider_settings=settings,
        engine_dir=engine_dir,
        trace=None,
        conversation_persistence_mode="two_stage",
    )

    assert captured["source_document_id"] == "doc-1"
    assert captured["title"] == "Demo"
    assert captured["raw_text"] == "Alpha"
    assert captured["provider_settings"] is settings
    assert captured["engine_dir"] == engine_dir
    assert captured["conversation_persistence_mode"] == "two_stage"
    assert captured["build_callbacks"] is worker.build_layerwise_llm_callbacks
    assert (
        captured["basic_sense_eval"] is worker._basic_sense_eval_from_graph_payload
    )


def test_real_facade_paces_provider_call_events_via_gate(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    fake_time = _FakeTime()
    monkeypatch.setattr(call_pacing, "time", fake_time)
    pacer = IntervalProviderCallPacer(200)

    captured: dict[str, Any] = {}

    def fake_build_layerwise_llm_callbacks(provider_settings, *, event_sink=None, **kwargs):
        captured["event_sink"] = event_sink
        return {
            "propose_layer_fn": lambda **kw: SimpleNamespace(
                children=[],
                satisfied=True,
                reasoning_history=[],
                metadata={"proposal_source": "llm"},
            ),
            "review_layer_fn": lambda **kw: SimpleNamespace(
                updated_result=kw["current_layer_result"],
                coverage_ok=True,
                satisfied=True,
                strategy_used=kw["split_strategy"],
                review_notes=[],
            ),
            "max_depth": 2,
            "allow_review": True,
        }

    class FakeEngine:
        def close(self) -> None:
            return None

    def fake_build_default_engines(engine_dir, *, provider_settings, **kwargs):
        return FakeEngine(), FakeEngine(), FakeEngine()

    def fake_run_ingest_workflow(**kwargs):
        event_sink = captured["event_sink"]
        assert callable(event_sink)
        event_sink("workflow_provider_call", success=True)
        event_sink("workflow_provider_call", success=True)
        event_sink("workflow_provider_call", success=True)
        event_sink("workflow_layered_parse_summary_ready")
        return (
            SimpleNamespace(
                status="succeeded",
                run_id="run-1",
                final_state={"parse_session": {"mode": "workflow_layered"}},
            ),
            SimpleNamespace(graph_payload={"nodes": [], "edges": []}),
        )

    monkeypatch.setattr(
        worker, "build_layerwise_llm_callbacks", fake_build_layerwise_llm_callbacks
    )
    monkeypatch.setattr(
        workflow_service, "build_default_engines", fake_build_default_engines
    )
    monkeypatch.setattr(
        workflow_service, "run_ingest_workflow", fake_run_ingest_workflow
    )

    result = ingest_pipeline.run_workflow_layered_parse(
        source_document_id="doc-1",
        title="Demo",
        raw_text="Alpha",
        provider_settings=_provider_settings(),
        engine_dir=tmp_path / "engine",
        provider_call_gate=pacer.enforce,
    )

    assert result.workflow_status == "succeeded"
    provider_calls = [
        entry
        for entry in result.layer_log
        if entry["stage"] == "workflow_provider_call"
    ]
    assert len(provider_calls) == 3
    # The first provider-call record is free; each subsequent one pays the
    # configured gap, and non-provider stages never pace.
    assert fake_time.slept == [pytest.approx(0.2), pytest.approx(0.2)]
