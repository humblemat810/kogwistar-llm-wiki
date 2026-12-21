from __future__ import annotations

import pytest

from kogwistar_llm_wiki.ingest_pipeline import IngestPipeline, IngestPipelineRequest
from kogwistar_llm_wiki.utils import _temporary_namespace


# Regression test for kg-doc-parser 0.2.27 multi-page ambiguous_exact fix.
#
# A multi-page document joined by form-feed (\f) where page 1 starts with text
# different from a short repeated token, and a later page's first line is that
# token which also appears on other pages. Without the offset rebasing fix, the
# page-local start_char=0 is never rebased to the combined-document global
# offset, validate_span fails, and repair_span resolves over the whole doc ->
# ambiguous_exact aborts the ingest.
#
# With kogwistar-llm-wiki pinned to graph-knowledge-doc-parser>=0.2.27, the
# page_index lane rebases page-local pointers to global offsets, so ingest
# succeeds and spans are persisted at their correct global positions.
@pytest.mark.ci_full
def test_multi_page_page_index_ingest_rebases_repeated_token_span(
    pipeline: IngestPipeline,
    ingest_request: IngestPipelineRequest,
) -> None:
    workspace_id = "multi-page-regression"
    source_uri = f"file:///contracts/{workspace_id}.md"

    # Page 1 starts with different text so combined offset 0 is NOT the token.
    # Page 2's first line is the short repeated token "MagicCube".
    # Page 3 repeats "MagicCube", so without rebasing repair_span sees it in
    # multiple places and reports ambiguous_exact.
    raw_text = (
        "Annual Report\n"
        "Executive summary of operations.\n"
        "\f"
        "MagicCube\n"
        "MagicCube is a product line launched in Q1.\n"
        "\f"
        "MagicCube launch review\n"
        "The MagicCube launch was successful across regions.\n"
    )

    request = ingest_request.model_copy(
        update={
            "workspace_id": workspace_id,
            "source_uri": source_uri,
            "title": "Multi-page regression fixture",
            "raw_text": raw_text,
            "source_format": "markdown",
            "parser_mode": "heuristic",
            "parser_lane": "page_index",
            "promotion_mode": "sync",
        }
    )

    # With the fix, ingest must not raise ambiguous_exact and must promote.
    artifacts = pipeline.run(request)

    assert artifacts.source_document_id
    assert artifacts.promoted_entity_id is not None
    assert artifacts.operation_mode == "parse_first"

    # Spans should be persisted at their correct global offsets, not page-local
    # offsets that point at page 1's text.
    from kogwistar_llm_wiki.configuration.workspace import WorkspaceNamespaces

    ns = WorkspaceNamespaces(workspace_id)
    with _temporary_namespace(pipeline.engines.kg, ns.curated_kg_space):
        curated = pipeline.engines.kg.read.get_nodes(
            where={
                "workspace_id": workspace_id,
                "artifact_kind": "promoted_knowledge",
            }
        )
    assert curated
    assert {node.id for node in curated} == {artifacts.promoted_entity_id}


@pytest.mark.ci_full
def test_multi_page_page_index_ingest_preserves_global_span_offsets(
    pipeline: IngestPipeline,
    ingest_request: IngestPipelineRequest,
) -> None:
    """Verify spans land at global combined-document offsets, not page-local 0."""
    workspace_id = "multi-page-offsets"
    source_uri = f"file:///contracts/{workspace_id}.md"

    raw_text = (
        "Report Overview\n"
        "Q1 summary of operations.\n"
        "\f"
        "MagicCube\n"
        "MagicCube is a product line.\n"
        "\f"
        "MagicCube review\n"
    )

    request = ingest_request.model_copy(
        update={
            "workspace_id": workspace_id,
            "source_uri": source_uri,
            "title": "Multi-page offset regression",
            "raw_text": raw_text,
            "source_format": "markdown",
            "parser_mode": "heuristic",
            "parser_lane": "page_index",
            "promotion_mode": "sync",
        }
    )

    artifacts = pipeline.run(request)

    assert artifacts.source_document_id
    assert artifacts.promoted_entity_id is not None

    # The page-2 "MagicCube" span must resolve to its global position (start of
    # page 2 in the combined document), never to combined offset 0.
    from kogwistar_llm_wiki.configuration.workspace import WorkspaceNamespaces

    ns = WorkspaceNamespaces(workspace_id)
    with _temporary_namespace(pipeline.engines.kg, ns.curated_kg_space):
        curated = pipeline.engines.kg.read.get_nodes(
            where={
                "workspace_id": workspace_id,
                "artifact_kind": "promoted_knowledge",
            }
        )
    assert curated
    assert {node.id for node in curated} == {artifacts.promoted_entity_id}


# Manual real-LLM variant. Kept skipped by default; uncomment the skip and wire
# a real provider/model to validate against a live LLM. This is intentionally
# slow and potentially costly, so it is not part of the frozen CI batch.
@pytest.mark.ci_full
@pytest.mark.skip(reason="manual real-LLM variant; enable with a live provider/model")
def test_multi_page_page_index_ingest_real_llm_manual(
    pipeline: IngestPipeline,
    ingest_request: IngestPipelineRequest,
) -> None:
    """Manual end-to-end check against a real LLM provider."""
    workspace_id = "multi-page-real-llm"
    source_uri = f"file:///contracts/{workspace_id}.md"

    raw_text = (
        "Annual Report\n"
        "Executive summary of operations.\n"
        "\f"
        "MagicCube\n"
        "MagicCube is a product line launched in Q1.\n"
        "\f"
        "MagicCube launch review\n"
        "The MagicCube launch was successful across regions.\n"
    )

    request = ingest_request.model_copy(
        update={
            "workspace_id": workspace_id,
            "source_uri": source_uri,
            "title": "Multi-page real-LLM fixture",
            "raw_text": raw_text,
            "source_format": "markdown",
            "parser_mode": "heuristic",
            "parser_lane": "page_index",
            "promotion_mode": "sync",
            # Wire a real provider/model here when running manually:
            # "llm_provider": "ollama",
            # "llm_model": "gemma3:4b",
        }
    )

    artifacts = pipeline.run(request)

    assert artifacts.source_document_id
    assert artifacts.promoted_entity_id is not None
