"""Frozen batch — ADR step 3 (llm-wiki side): extraction guideline at parser seams.

Covers the frozen test shape of
``doc/adr_curation_guideline_soft_prompt_layer.md`` for rollout step 3
(parser-side guidance injection + extraction-scope wiring):

* ``IngestPipeline`` accepts and defaults the ``prompt_guidance`` resolver seam;
* guideline absent ⇒ ``WorkflowProviderSettings`` is untouched at every parser
  dispatch point (byte-identical prompts downstream);
* guideline present ⇒ the rendered extraction-scope block is set on the
  settings handed to ``run_workflow_layered_parse`` and to the direct parser;
* the extraction scope never leaks the curation section, and workspace A's
  guideline never reaches workspace B's parser settings;
* resolver failure ⇒ degrades to an absent guideline so parsing never depends
  on guideline resolution;
* backward compatibility ⇒ a ``WorkflowProviderSettings`` build without the
  ``guidance`` field never receives guidance and never crashes;
* the durable maintenance parse worker forwards its ``prompt_guidance`` to the
  ``IngestPipeline`` it constructs.

Tests asserting the appended block are skipped when the installed
kg-doc-parser build lacks ``WorkflowProviderSettings.guidance`` (they run in
CI once the parser pin carries the field); this is recorded honestly as
skipped, never as passed.

Frozen selectors (denominator 12):

1. tests/unit/test_extraction_guideline_injection.py::test_ingest_pipeline_defaults_prompt_guidance_to_none
2. tests/unit/test_extraction_guideline_injection.py::test_ingest_pipeline_stores_prompt_guidance
3. tests/unit/test_extraction_guideline_injection.py::test_layered_parse_provider_settings_unchanged_without_guideline
4. tests/unit/test_extraction_guideline_injection.py::test_layered_parse_appends_extraction_guidance_block
5. tests/unit/test_extraction_guideline_injection.py::test_layered_parse_falls_back_to_shared_guideline_without_extraction_section
6. tests/unit/test_extraction_guideline_injection.py::test_direct_parser_provider_settings_unchanged_without_guideline
7. tests/unit/test_extraction_guideline_injection.py::test_direct_parser_appends_extraction_guidance_block
8. tests/unit/test_extraction_guideline_injection.py::test_guidance_resolver_failure_degrades_to_unchanged_settings
9. tests/unit/test_extraction_guideline_injection.py::test_extraction_scope_resolved_only_through_resolver_seam
10. tests/unit/test_extraction_guideline_injection.py::test_parser_prompt_never_contains_other_workspace_guideline
11. tests/unit/test_extraction_guideline_injection.py::test_backcompat_guard_skips_guidance_when_settings_lack_field
12. tests/unit/test_extraction_guideline_injection.py::test_maintenance_worker_parse_forwards_prompt_guidance_to_pipeline
"""

from __future__ import annotations

import contextlib
from types import SimpleNamespace
from typing import Any

import pytest
from kg_doc_parser.workflow_ingest.providers import WorkflowProviderSettings

import kogwistar_llm_wiki.ingest.source_parsing as source_parsing_module
import kogwistar_llm_wiki.maintenance.worker_parse as worker_parse_module
from kogwistar_llm_wiki import IngestPipeline, IngestPipelineRequest
from kogwistar_llm_wiki.curation_guideline import (
    CurationGuidelineStore,
    build_curation_guideline,
)
from kogwistar_llm_wiki.maintenance.maintenance_strategies import (
    MaintenanceJobExecutionContext,
)
from kogwistar_llm_wiki.maintenance.worker_parse import (
    DurableParseMaintenanceWorkerMixin,
)

_HAS_GUIDANCE_FIELD = "guidance" in WorkflowProviderSettings.model_fields
_needs_guidance_field = pytest.mark.skipif(
    not _HAS_GUIDANCE_FIELD,
    reason="installed kg-doc-parser build lacks WorkflowProviderSettings.guidance",
)

WORKSPACE = "ws-extract"
EXTRACTION_TEXT = "focus on concept entities and their relationships"
CURATION_TEXT = "curation-only attention text"
SHARED_TEXT = "shared base extraction attention"


class _RecordingGuidance:
    """PromptGuidance tripwire: records every resolution attempt."""

    def __init__(self, guideline: Any = None, error: Exception | None = None) -> None:
        self.calls: list[str] = []
        self._guideline = guideline
        self._error = error

    def curation_guideline(self, workspace_id: str) -> Any:
        self.calls.append(workspace_id)
        if self._error is not None:
            raise self._error
        return self._guideline


class _SpyStore(CurationGuidelineStore):
    """Store that records every workspace it was asked about."""

    def __init__(self, root: Any) -> None:
        super().__init__(root)
        self.calls: list[str] = []

    def curation_guideline(self, workspace_id: str) -> Any:
        self.calls.append(workspace_id)
        return self.read(workspace_id)


def _store_with(tmp_path: Any, workspace_id: str, **sections: str) -> CurationGuidelineStore:
    store = CurationGuidelineStore(tmp_path)
    store.write(
        build_curation_guideline(
            workspace_id=workspace_id, guideline=sections.pop("guideline", SHARED_TEXT), **sections
        )
    )
    return store


def _layered_request(workspace_id: str = WORKSPACE) -> IngestPipelineRequest:
    return IngestPipelineRequest(
        workspace_id=workspace_id,
        source_uri="file:///contracts/acme.txt",
        title="Acme Contract",
        raw_text="Acme shall pay within 30 days.",
        parser_mode="openai",
        parser_lane="workflow_layered",
        llm_provider="azure_openai",
        llm_model="gpt4o",
    )


def _direct_request(workspace_id: str = WORKSPACE) -> IngestPipelineRequest:
    return IngestPipelineRequest(
        workspace_id=workspace_id,
        source_uri="file:///contracts/acme.txt",
        title="Acme Contract",
        raw_text="Acme shall pay within 30 days.",
        parser_mode="openai",
        parser_lane="page_index",
        llm_provider="azure_openai",
        llm_model="gpt4o",
    )


def _fake_layered_parse(captured: dict[str, Any]):
    def fake_run_workflow_layered_parse(**kwargs: Any) -> Any:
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


def _captured_guidance(captured: dict[str, Any]) -> Any:
    settings = captured["provider_settings"]
    return getattr(settings, "guidance", None)


# 1. IngestPipeline defaults the resolver seam to None.


def test_ingest_pipeline_defaults_prompt_guidance_to_none(namespace_engines: Any) -> None:
    pipeline = IngestPipeline(namespace_engines)
    assert pipeline.prompt_guidance is None


# 2. IngestPipeline stores an explicit resolver seam.


def test_ingest_pipeline_stores_prompt_guidance(namespace_engines: Any, tmp_path: Any) -> None:
    store = _store_with(tmp_path, WORKSPACE)
    pipeline = IngestPipeline(namespace_engines, prompt_guidance=store)
    assert pipeline.prompt_guidance is store


# 3. Without a guideline the layered dispatch leaves settings untouched.


def test_layered_parse_provider_settings_unchanged_without_guideline(
    namespace_engines: Any, monkeypatch: pytest.MonkeyPatch
) -> None:
    captured: dict[str, Any] = {}
    monkeypatch.setattr(
        "kogwistar_llm_wiki.ingest_pipeline.run_workflow_layered_parse",
        _fake_layered_parse(captured),
    )
    pipeline = IngestPipeline(namespace_engines)
    pipeline.parse_source(request=_layered_request(), source_document_id="doc-1")
    assert _captured_guidance(captured) is None


# 4. With a guideline the layered dispatch sets the extraction-scope block.


@_needs_guidance_field
def test_layered_parse_appends_extraction_guidance_block(
    namespace_engines: Any, tmp_path: Any, monkeypatch: pytest.MonkeyPatch
) -> None:
    captured: dict[str, Any] = {}
    monkeypatch.setattr(
        "kogwistar_llm_wiki.ingest_pipeline.run_workflow_layered_parse",
        _fake_layered_parse(captured),
    )
    store = _store_with(
        tmp_path,
        WORKSPACE,
        guideline=SHARED_TEXT,
        extraction_guideline=EXTRACTION_TEXT,
        curation_guideline=CURATION_TEXT,
    )
    pipeline = IngestPipeline(namespace_engines, prompt_guidance=store)
    pipeline.parse_source(request=_layered_request(), source_document_id="doc-1")
    guidance = _captured_guidance(captured)
    assert guidance is not None
    assert EXTRACTION_TEXT in guidance
    assert CURATION_TEXT not in guidance


# 5. Without an extraction section the shared guideline text is the fallback.


@_needs_guidance_field
def test_layered_parse_falls_back_to_shared_guideline_without_extraction_section(
    namespace_engines: Any, tmp_path: Any, monkeypatch: pytest.MonkeyPatch
) -> None:
    captured: dict[str, Any] = {}
    monkeypatch.setattr(
        "kogwistar_llm_wiki.ingest_pipeline.run_workflow_layered_parse",
        _fake_layered_parse(captured),
    )
    store = _store_with(tmp_path, WORKSPACE, guideline=SHARED_TEXT)
    pipeline = IngestPipeline(namespace_engines, prompt_guidance=store)
    pipeline.parse_source(request=_layered_request(), source_document_id="doc-1")
    guidance = _captured_guidance(captured)
    assert guidance is not None
    assert SHARED_TEXT in guidance


# 6. Without a guideline the direct parser dispatch leaves settings untouched.


def test_direct_parser_provider_settings_unchanged_without_guideline(
    namespace_engines: Any,
) -> None:
    captured: dict[str, Any] = {}

    def _capture_parser(**kwargs: Any) -> Any:
        captured.update(kwargs)
        return None

    pipeline = IngestPipeline(namespace_engines, parser=_capture_parser)
    pipeline.parse_source(request=_direct_request(), source_document_id="doc-1")
    assert _captured_guidance(captured) is None


# 7. With a guideline the direct parser dispatch sets the extraction-scope block.


@_needs_guidance_field
def test_direct_parser_appends_extraction_guidance_block(
    namespace_engines: Any, tmp_path: Any
) -> None:
    captured: dict[str, Any] = {}

    def _capture_parser(**kwargs: Any) -> Any:
        captured.update(kwargs)
        return None

    store = _store_with(tmp_path, WORKSPACE, extraction_guideline=EXTRACTION_TEXT)
    pipeline = IngestPipeline(namespace_engines, parser=_capture_parser, prompt_guidance=store)
    pipeline.parse_source(request=_direct_request(), source_document_id="doc-1")
    guidance = _captured_guidance(captured)
    assert guidance is not None
    assert EXTRACTION_TEXT in guidance


# 8. A resolver failure degrades to an absent guideline; parsing proceeds.


def test_guidance_resolver_failure_degrades_to_unchanged_settings(
    namespace_engines: Any, monkeypatch: pytest.MonkeyPatch
) -> None:
    captured: dict[str, Any] = {}
    monkeypatch.setattr(
        "kogwistar_llm_wiki.ingest_pipeline.run_workflow_layered_parse",
        _fake_layered_parse(captured),
    )
    resolver = _RecordingGuidance(error=RuntimeError("guideline store unreadable"))
    pipeline = IngestPipeline(namespace_engines, prompt_guidance=resolver)
    pipeline.parse_source(request=_layered_request(), source_document_id="doc-1")
    assert resolver.calls == [WORKSPACE]
    assert _captured_guidance(captured) is None


# 9. The extraction scope is resolved only through the resolver seam.


def test_extraction_scope_resolved_only_through_resolver_seam(
    namespace_engines: Any, monkeypatch: pytest.MonkeyPatch
) -> None:
    captured: dict[str, Any] = {}
    monkeypatch.setattr(
        "kogwistar_llm_wiki.ingest_pipeline.run_workflow_layered_parse",
        _fake_layered_parse(captured),
    )
    silent = IngestPipeline(namespace_engines)
    silent.parse_source(request=_layered_request(), source_document_id="doc-1")

    resolver = _RecordingGuidance(guideline=None)
    pipeline = IngestPipeline(namespace_engines, prompt_guidance=resolver)
    pipeline.parse_source(request=_layered_request(), source_document_id="doc-2")
    assert resolver.calls == [WORKSPACE]
    assert _captured_guidance(captured) is None


# 10. Another workspace's guideline never reaches this workspace's parser settings.


def test_parser_prompt_never_contains_other_workspace_guideline(
    namespace_engines: Any, tmp_path: Any, monkeypatch: pytest.MonkeyPatch
) -> None:
    captured: dict[str, Any] = {}
    monkeypatch.setattr(
        "kogwistar_llm_wiki.ingest_pipeline.run_workflow_layered_parse",
        _fake_layered_parse(captured),
    )
    store = _SpyStore(tmp_path)
    store.write(
        build_curation_guideline(
            workspace_id="ws-other",
            guideline=EXTRACTION_TEXT,
            extraction_guideline=EXTRACTION_TEXT,
        )
    )
    pipeline = IngestPipeline(namespace_engines, prompt_guidance=store)
    pipeline.parse_source(request=_layered_request(), source_document_id="doc-1")
    assert store.calls == [WORKSPACE]
    assert _captured_guidance(captured) is None


# 11. A settings build without the guidance field never receives guidance.


def test_backcompat_guard_skips_guidance_when_settings_lack_field(
    namespace_engines: Any, tmp_path: Any, monkeypatch: pytest.MonkeyPatch
) -> None:
    captured: dict[str, Any] = {}
    monkeypatch.setattr(
        "kogwistar_llm_wiki.ingest_pipeline.run_workflow_layered_parse",
        _fake_layered_parse(captured),
    )

    class _LegacySettings:
        model_fields: dict[str, Any] = {}

    monkeypatch.setattr(source_parsing_module, "WorkflowProviderSettings", _LegacySettings)
    store = _store_with(tmp_path, WORKSPACE, extraction_guideline=EXTRACTION_TEXT)
    pipeline = IngestPipeline(namespace_engines, prompt_guidance=store)
    pipeline.parse_source(request=_layered_request(), source_document_id="doc-1")
    assert _captured_guidance(captured) is None


# 12. The durable parse worker forwards its resolver seam to the pipeline.


class _StopFlow(Exception):
    pass


def test_maintenance_worker_parse_forwards_prompt_guidance_to_pipeline(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    recorded: dict[str, Any] = {}

    class _Recorder:
        def __init__(self, engines: Any, **kwargs: Any) -> None:
            recorded["engines"] = engines
            recorded.update(kwargs)

        def parse_source(self, **kwargs: Any) -> Any:
            raise _StopFlow()

    class _FakeRead:
        def get_document(self, document_id: str) -> Any:
            return SimpleNamespace(
                content="Pinned source text",
                metadata={"source_uri": "https://example.test/a", "title": "A"},
            )

    class _FakeKG:
        read = _FakeRead()

    class _FakeJobs:
        def accepted_candidate(self, job: Any) -> Any:
            return None

    class _FakeConversation:
        jobs = _FakeJobs()

    class _Harness(DurableParseMaintenanceWorkerMixin):
        pass

    worker = object.__new__(_Harness)
    worker.engines = SimpleNamespace(kg=_FakeKG(), conversation=_FakeConversation())
    worker.provider_settings = None
    worker.prompt_guidance = _RecordingGuidance(guideline=None)
    worker._provider_call_gate = lambda: None
    worker._emit_trace = lambda *args: None

    monkeypatch.setattr(worker_parse_module, "IngestPipeline", _Recorder)
    monkeypatch.setattr(
        worker_parse_module,
        "_temporary_namespace",
        lambda engine, namespace: contextlib.nullcontext(),
    )
    monkeypatch.setattr(
        worker_parse_module, "parser_llm_cache_transaction", lambda: contextlib.nullcontext()
    )

    ctx = MaintenanceJobExecutionContext(
        workspace_id=WORKSPACE,
        job=None,
        job_id="job-parse-1",
        payload={"workspace_id": WORKSPACE, "source_document_id": "src-1"},
        request_node=None,
        request_node_id="req-1",
        lane_message_id="",
        maintenance_kind="document_parse_graph",
    )
    with pytest.raises(_StopFlow):
        worker._parse_seeded_document(ctx)

    assert recorded["engines"] is worker.engines
    assert recorded.get("prompt_guidance") is worker.prompt_guidance
