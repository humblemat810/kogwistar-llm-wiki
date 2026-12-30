"""Frozen acceptance batch for versioned document_edit and history reads.

The batch covers the downstream append-only-redirect issue in one place:

* ``document_edit`` can supersede or tombstone a node through the ontology
  resolver and the canonical maintenance write subsystem.
* Node event history exposes ADD/REPLACE/TOMBSTONE versions and redirect chains.
* The semantic lens can request an ``as_of`` projection time.
* The MCP catalog and schemas expose the new read tools and lifecycle edits.

Digest and stable-ID constants are shared with the Rust port in
``rust/crates/kogwistar-llm-wiki-port/tests/versioned_document_edit.rs``.
"""

from __future__ import annotations

from datetime import UTC, datetime
from types import SimpleNamespace

import pytest
from kogwistar.engine_core.models import Grounding, Node, Span

from kogwistar_llm_wiki import build_in_memory_namespace_engines
from kogwistar_llm_wiki.agent.document_edit_apply import apply_document_edit
from kogwistar_llm_wiki.agent.document_edit_tools import (
    AgentDocumentEditToolsMixin,
    DocumentEditProposal,
    build_document_edit_proposal,
    compute_document_edit_digest,
)
from kogwistar_llm_wiki.agent.mcp_server import _tool_specs
from kogwistar_llm_wiki.agent.node_history_tools import (
    AgentVersionHistoryToolsMixin,
    build_knowledge_diff_payload,
    build_node_history_payload,
    collect_workspace_events,
    parse_as_of_ms,
)
from kogwistar_llm_wiki.agent.tool_policy import END_USER_ALLOWED_TOOLS
from kogwistar_llm_wiki.configuration.workspace import WorkspaceNamespaces
from kogwistar_llm_wiki.ontology.resolver import (
    EditValidationResult,
    OntologyResolver,
    _compacted_into_edge_id,
)
from kogwistar_llm_wiki.workbench.semantic_lens import (
    SemanticLensRequest,
    SemanticLensService,
    _as_of_datetime,
)
from kogwistar_llm_wiki.workbench.workbench_api import _lens_request


_WORKSPACE = "ws-ver-edit"
_LEGACY_DIGEST = "sha256:c4f8bdcbf83c74173190e566da08d0e2ae4f737d56ae58aff0a4e799262ec36f"
_REDIRECT_DIGEST = "sha256:fb260a156d30edea1ee0247963345f82c5949a0699863db2efada25d7053c63b"
_TOMBSTONE_DIGEST = "sha256:57c71d80191cfdb924088da08246eb26f362b0ddd5ff5cae1241821d6e686bbd"
_COMPACTED_INTO_EDGE_ID = "ws:ws-ver-edit:edge:compacted_into:bc55037e-ff2a-50e0-99d7-c18e9654a4ce"


def _span(doc_id: str, excerpt: str) -> Span:
    return Span.model_validate(
        {
            "collection_page_url": f"collection/{doc_id}",
            "document_page_url": f"document/{doc_id}",
            "doc_id": doc_id,
            "insertion_method": "manual",
            "page_number": 1,
            "start_char": 0,
            "end_char": max(1, len(excerpt)),
            "excerpt": excerpt,
            "context_before": "",
            "context_after": "",
            "chunk_id": None,
            "source_cluster_id": None,
        }
    )


def _page_node(workspace_id: str, node_id: str) -> Node:
    return Node(
        id=node_id,
        label=node_id,
        type="entity",
        summary=node_id,
        doc_id="doc-versioned",
        mentions=[Grounding(spans=[_span("doc-versioned", node_id)])],
        metadata={
            "workspace_id": workspace_id,
            "graph_space": "source",
            "semantic_node_type": "PAGE",
        },
    )


def _seed_page(engines, namespace: str, workspace_id: str, node_id: str) -> None:
    from kogwistar_llm_wiki.utils import _temporary_namespace

    with _temporary_namespace(engines.kg, namespace):
        engines.kg.write.add_node(_page_node(workspace_id, node_id))


def _lifecycle_validation(
    operation: str,
    *,
    target_node_id: str | None = None,
    replacement_node_id: str | None = None,
    reason: str = "manual versioned edit",
) -> EditValidationResult:
    resolver = OntologyResolver.load_from_file()
    return resolver.validate_edit(
        workspace_id=_WORKSPACE,
        operation=operation,
        document_id="doc-versioned",
        target_node_id=target_node_id,
        replacement_node_id=replacement_node_id,
        reason=reason,
    )


def _lifecycle_proposal(
    operation: str,
    *,
    target_node_id: str,
    replacement_node_id: str | None = None,
    reason: str = "manual versioned edit",
) -> DocumentEditProposal:
    validation = _lifecycle_validation(
        operation,
        target_node_id=target_node_id,
        replacement_node_id=replacement_node_id,
        reason=reason,
    )
    assert validation.valid is True, validation.errors
    return build_document_edit_proposal(
        workspace_id=_WORKSPACE,
        operation=operation,
        document_id="doc-versioned",
        page_node_ids=(),
        source_cluster_id=None,
        validation=validation,
        target_node_id=target_node_id,
        replacement_node_id=replacement_node_id,
    )


def _event(
    seq: int,
    op: str,
    *,
    entity_id: str = "page-old",
    created_at_ms: int = 100,
    **payload: object,
) -> dict[str, object]:
    return {
        "namespace": f"ws:{_WORKSPACE}:source",
        "seq": seq,
        "entity_kind": "node",
        "entity_id": entity_id,
        "op": op,
        "created_at_ms": created_at_ms,
        "payload": payload,
    }


def test_redirect_resolver_emits_lineage_first_mutations() -> None:
    validation = _lifecycle_validation(
        "redirect_node",
        target_node_id="page-old",
        replacement_node_id="node-new",
        reason="superseded_by_summary",
    )

    assert validation.valid is True, validation.errors
    assert len(validation.proposed_mutations) == 2
    lineage, redirect = validation.proposed_mutations
    assert lineage["operation"] == "add_edge"
    assert lineage["relation"] == "compacted_into"
    assert lineage["source_id"] == "page-old"
    assert lineage["target_id"] == "node-new"
    assert lineage["edge_id"] == _COMPACTED_INTO_EDGE_ID
    assert redirect["operation"] == "redirect_node"
    assert redirect["target_node_id"] == "page-old"
    assert redirect["replacement_node_id"] == "node-new"
    assert redirect["reason"] == "superseded_by_summary"


def test_tombstone_resolver_mutation() -> None:
    validation = _lifecycle_validation(
        "tombstone_node",
        target_node_id="page-old",
        reason="duplicate_without_replacement",
    )

    assert validation.valid is True, validation.errors
    assert len(validation.proposed_mutations) == 1
    mutation = validation.proposed_mutations[0]
    assert mutation["operation"] == "tombstone_node"
    assert mutation["target_node_id"] == "page-old"
    assert mutation["reason"] == "duplicate_without_replacement"


def test_lifecycle_resolver_requires_target_and_replacement() -> None:
    redirect = _lifecycle_validation("redirect_node", target_node_id="page-old")
    tombstone = _lifecycle_validation("tombstone_node")

    assert redirect.valid is False
    assert "replacement_node_id_required_for_redirect" in redirect.errors
    assert tombstone.valid is False
    assert "target_node_id_required_for_tombstone" in tombstone.errors


def test_lifecycle_resolver_ops_do_not_require_page_node_ids() -> None:
    validation = _lifecycle_validation(
        "redirect_node",
        target_node_id="page-old",
        replacement_node_id="node-new",
    )

    assert validation.valid is True, validation.errors
    assert "empty_page_node_ids" not in validation.errors


def test_legacy_digest_stable_with_lifecycle_params() -> None:
    digest = compute_document_edit_digest(
        "ws-1",
        "mark_same_document",
        "doc-a",
        ("n1",),
        "c-1",
        version=1,
        target_node_id=None,
        replacement_node_id=None,
    )

    assert digest == _LEGACY_DIGEST


def test_cross_language_digest_constants() -> None:
    redirect = compute_document_edit_digest(
        "ws-1",
        "redirect_node",
        "doc-a",
        ("n1",),
        "c-1",
        version=1,
        target_node_id="page-old",
        replacement_node_id="node-new",
    )
    tombstone = compute_document_edit_digest(
        "ws-1",
        "tombstone_node",
        "doc-a",
        ("n1",),
        "c-1",
        version=1,
        target_node_id="page-old",
        replacement_node_id=None,
    )

    assert redirect == _REDIRECT_DIGEST
    assert tombstone == _TOMBSTONE_DIGEST


def test_compacted_into_edge_id_matches_rust_parity() -> None:
    assert _compacted_into_edge_id(_WORKSPACE, "page-old", "node-new") == _COMPACTED_INTO_EDGE_ID


def test_redirect_writes_lineage_edge_and_lifecycle() -> None:
    engines = build_in_memory_namespace_engines()
    try:
        from kogwistar_llm_wiki.utils import _temporary_namespace

        ns = WorkspaceNamespaces(_WORKSPACE)
        _seed_page(engines, ns.source_space, _WORKSPACE, "page-old")
        _seed_page(engines, ns.source_space, _WORKSPACE, "node-new")
        proposal = _lifecycle_proposal(
            "redirect_node",
            target_node_id="page-old",
            replacement_node_id="node-new",
            reason="superseded_by_summary",
        )

        result = apply_document_edit(engines, proposal)

        assert result["applied"] is True, result
        assert result["applied_count"] == 2
        with _temporary_namespace(engines.kg, ns.source_space):
            superseded = engines.kg.read.get_nodes(
                ids=["page-old"], resolve_mode="include_tombstones"
            )[0]
        metadata = superseded.metadata
        assert metadata["lifecycle_status"] == "tombstoned"
        assert metadata["redirect_to_id"] == "node-new"
        assert metadata["delete_reason"] == "superseded_by_summary"
        assert str(metadata["deleted_by"]).startswith("document_edit:")

        with _temporary_namespace(engines.kg, ns.curated_kg_space):
            edges = engines.kg.read.get_edges(
                where={"workspace_id": _WORKSPACE},
                resolve_mode="active_only",
            )
        lineage = [edge for edge in edges if edge.relation == "compacted_into"]
        assert len(lineage) == 1
        assert lineage[0].source_ids == ["page-old"]
        assert lineage[0].target_ids == ["node-new"]
    finally:
        engines.close()


def test_tombstone_node_soft_deletes() -> None:
    engines = build_in_memory_namespace_engines()
    try:
        from kogwistar_llm_wiki.utils import _temporary_namespace

        ns = WorkspaceNamespaces(_WORKSPACE)
        _seed_page(engines, ns.source_space, _WORKSPACE, "page-old")
        proposal = _lifecycle_proposal(
            "tombstone_node",
            target_node_id="page-old",
            reason="duplicate_without_replacement",
        )

        result = apply_document_edit(engines, proposal)

        assert result["applied"] is True, result
        with _temporary_namespace(engines.kg, ns.source_space):
            tombstoned = engines.kg.read.get_nodes(
                ids=["page-old"], resolve_mode="include_tombstones"
            )[0]
        metadata = tombstoned.metadata
        assert metadata["lifecycle_status"] == "tombstoned"
        assert metadata["delete_reason"] == "duplicate_without_replacement"
        assert str(metadata["deleted_by"]).startswith("document_edit:")
        assert not metadata.get("redirect_to_id")
    finally:
        engines.close()


def test_redirect_rejects_unknown_target() -> None:
    engines = build_in_memory_namespace_engines()
    try:
        _seed_page(engines, WorkspaceNamespaces(_WORKSPACE).source_space, _WORKSPACE, "node-new")
        proposal = _lifecycle_proposal(
            "redirect_node",
            target_node_id="ghost-page",
            replacement_node_id="node-new",
        )

        result = apply_document_edit(engines, proposal)

        assert result["applied"] is False
        codes = {issue["code"] for issue in result["validation"]["issues"]}
        assert "missing_redirect_target" in codes
        assert result["endpoint_resolution"]["missing_node_ids"] == ["ghost-page"]
    finally:
        engines.close()


def test_unknown_mutation_fails_closed() -> None:
    engines = build_in_memory_namespace_engines()
    try:
        proposal = DocumentEditProposal(
            workspace_id=_WORKSPACE,
            operation="mystery",
            document_id="doc-versioned",
            page_node_ids=(),
            source_cluster_id=None,
            validation=EditValidationResult(
                valid=True,
                proposed_mutations=({"operation": "mystery"},),
            ),
            digest="sha256:unknown",
            updated_at_ms=1,
        )

        result = apply_document_edit(engines, proposal)

        assert result["applied"] is False
        assert result["apply_errors"] == ["no_applicable_mutations"]
    finally:
        engines.close()


def test_node_history_returns_version_chain() -> None:
    events = [
        _event(1, "ADD", created_at_ms=100, label="Old page"),
        _event(
            2,
            "REPLACE",
            created_at_ms=200,
            reason="superseded_by_summary",
            deleted_by="tester",
            lifecycle_patch={
                "lifecycle_status": "tombstoned",
                "redirect_to_id": "node-new",
            },
        ),
        _event(3, "ADD", entity_id="node-new", created_at_ms=150, label="New page"),
    ]

    payload = build_node_history_payload(
        "page-old",
        events,
        current={"id": "page-old", "label": "Old page"},
    )

    assert payload["node_id"] == "page-old"
    assert [version["op"] for version in payload["versions"]] == ["ADD", "REPLACE"]
    assert payload["versions"][1]["reason"] == "superseded_by_summary"
    assert payload["versions"][1]["deleted_by"] == "tester"
    assert payload["versions"][1]["redirect_to_id"] == "node-new"
    assert payload["redirect_chain"] == ["node-new"]
    assert payload["tombstoned"] is True
    assert payload["current"] == {"id": "page-old", "label": "Old page"}


def test_node_history_as_of_filters_events() -> None:
    events = [
        _event(1, "ADD", created_at_ms=100, label="Old page"),
        _event(2, "REPLACE", created_at_ms=200, lifecycle_patch={"redirect_to_id": "node-new"}),
    ]

    payload = build_node_history_payload("page-old", events, as_of_ms=150)

    assert payload["versions"][0]["op"] == "ADD"
    assert len(payload["versions"]) == 1
    assert payload["redirect_chain"] == []
    assert payload["tombstoned"] is False
    assert payload["as_of_ms"] == 150


def test_knowledge_diff_classifies_changes() -> None:
    events = [
        _event(1, "ADD", entity_id="n-add", created_at_ms=100),
        _event(2, "REPLACE", entity_id="n-super", created_at_ms=150),
        _event(3, "TOMBSTONE", entity_id="n-dead", created_at_ms=200),
        _event(4, "ADD", entity_id="n-boundary", created_at_ms=250),
        _event(5, "ADD", entity_id="n-after", created_at_ms=300),
    ]

    payload = build_knowledge_diff_payload(events, since_ms=100, until_ms=250)

    assert payload["counts"] == {"added": 2, "superseded": 1, "tombstoned": 1}
    assert {item["entity_id"] for item in payload["added"]} == {"n-add", "n-boundary"}
    assert {item["entity_id"] for item in payload["superseded"]} == {"n-super"}
    assert {item["entity_id"] for item in payload["tombstoned"]} == {"n-dead"}
    assert payload["since_ms"] == 100
    assert payload["until_ms"] == 250


def test_parse_as_of_ms() -> None:
    assert parse_as_of_ms("2026-01-01T00:00:00Z") == 1767225600000
    assert parse_as_of_ms(1767225600000) == 1767225600000
    assert parse_as_of_ms(None) is None
    assert parse_as_of_ms("") is None
    with pytest.raises(ValueError):
        parse_as_of_ms("not-a-time")


def test_collect_workspace_events_reads_lifecycle_event_log() -> None:
    engines = build_in_memory_namespace_engines()
    try:
        from kogwistar_llm_wiki.utils import _temporary_namespace

        ns = WorkspaceNamespaces(_WORKSPACE)
        _seed_page(engines, ns.source_space, _WORKSPACE, "page-old")
        _seed_page(engines, ns.source_space, _WORKSPACE, "node-new")
        with _temporary_namespace(engines.kg, ns.source_space):
            assert engines.kg.lifecycle.redirect_node(
                "page-old",
                "node-new",
                reason="superseded_by_summary",
                deleted_by="tester",
            )

        events = collect_workspace_events(engines, _WORKSPACE)
        redirects = [
            event
            for event in events
            if event["entity_id"] == "page-old" and event["op"] == "REPLACE"
        ]
        assert len(redirects) == 1
        event = redirects[0]
        assert event["namespace"] == ns.source_space
        assert event["entity_kind"] == "node"
        assert event["created_at_ms"] >= 1_000_000_000_000
        assert event["payload"]["reason"] == "superseded_by_summary"
        assert event["payload"]["deleted_by"] == "tester"
        assert event["payload"]["lifecycle_patch"]["redirect_to_id"] == "node-new"
    finally:
        engines.close()


def test_semantic_lens_as_of_threading() -> None:
    captured: dict[str, object] = {}

    def search_nodes_as_of_scored(**kwargs: object) -> list[tuple[Node, float]]:
        captured.update(kwargs)
        return []

    engines = SimpleNamespace(
        kg=SimpleNamespace(
            read=SimpleNamespace(search_nodes_as_of_scored=search_nodes_as_of_scored)
        )
    )
    service = SemanticLensService(engines, query_service=SimpleNamespace())
    request = SemanticLensRequest(
        workspace_id=_WORKSPACE,
        query_text="historical question",
        as_of="2026-01-01T00:00:00Z",
    )

    service._vector_results(request)

    assert captured["as_of_ts"] == datetime(2026, 1, 1, tzinfo=UTC)
    assert _as_of_datetime("1767225600000") == datetime(2026, 1, 1, tzinfo=UTC)
    threaded = _lens_request({"workspace_id": _WORKSPACE, "as_of": "2026-01-01T00:00:00Z"})
    assert threaded.as_of == "2026-01-01T00:00:00Z"


def test_mcp_tool_catalog_exposes_version_history_tools(pipeline) -> None:
    from kogwistar_llm_wiki.agent.gateway import AgentGateway
    from kogwistar_llm_wiki.workbench.workbench_api import WorkbenchApi

    gateway = AgentGateway(WorkbenchApi(pipeline))
    try:
        assert gateway.mcp_tool_names() == (
            "query",
            "search",
            "ingest",
            "source",
            "reingest",
            "maintain",
            "status",
            "hypergraph_search",
            "history",
            "memory_recall",
            "memory_capture",
            "memory_review",
            "multimodal_capture",
            "multimodal_index",
            "multimodal_search",
            "multimodal_status",
            "propose",
            "confirm",
            "curation_guideline",
            "document_edit",
            "node_history",
            "knowledge_diff",
            "personal_write",
        )
        assert END_USER_ALLOWED_TOOLS == frozenset(
            {"query", "search", "hypergraph_search", "personal_write"}
        )
    finally:
        gateway.api.close()
        pipeline.engines.close()


def test_mcp_specs_cover_lifecycle_ops_and_history_tools() -> None:
    specs = {name: (description, schema) for name, description, schema in _tool_specs()}

    document_edit = specs["document_edit"][1]
    operations = document_edit["properties"]["operation"]["enum"]
    assert "redirect_node" in operations
    assert "tombstone_node" in operations
    for name in ("target_node_id", "replacement_node_id", "reason"):
        assert name in document_edit["properties"]

    node_history = specs["node_history"][1]
    assert node_history["required"] == ["workspace_id", "node_id"]
    assert "as_of" in node_history["properties"]

    knowledge_diff = specs["knowledge_diff"][1]
    assert knowledge_diff["required"] == ["workspace_id"]
    assert "since_ms" in knowledge_diff["properties"]
    assert "until_ms" in knowledge_diff["properties"]


def test_document_edit_mixin_forwards_lifecycle_arguments() -> None:
    captured: dict[str, object] = {}

    class _Resolver:
        package = None

        def validate_edit(self, **kwargs: object) -> EditValidationResult:
            captured.update(kwargs)
            return EditValidationResult(
                valid=True,
                proposed_mutations=(
                    {
                        "operation": "redirect_node",
                        "target_node_id": kwargs["target_node_id"],
                        "replacement_node_id": kwargs["replacement_node_id"],
                    },
                ),
            )

    class _Store:
        def write(self, proposal: DocumentEditProposal) -> None:
            captured["store_key"] = f"{proposal.operation}:{proposal.document_id or 'all'}"

    host = SimpleNamespace(
        document_edit_store=_Store(),
        ontology_resolver=_Resolver(),
        api=SimpleNamespace(pipeline=SimpleNamespace(engines=SimpleNamespace())),
    )

    result = AgentDocumentEditToolsMixin.document_edit(
        host,
        {
            "workspace_id": _WORKSPACE,
            "operation": "redirect_node",
            "target_node_id": "page-old",
            "replacement_node_id": "node-new",
            "reason": "superseded_by_summary",
            "apply": False,
        },
    )

    assert result["valid"] is True
    assert captured["target_node_id"] == "page-old"
    assert captured["replacement_node_id"] == "node-new"
    assert captured["reason"] == "superseded_by_summary"
    assert captured["store_key"] == "redirect_node:all"


def test_version_history_mixin_returns_payload_shapes() -> None:
    host = SimpleNamespace()

    missing = AgentVersionHistoryToolsMixin.node_history(
        host,
        {"workspace_id": _WORKSPACE},
    )
    assert missing == {"errors": ["node_id_required"]}


if __name__ == "__main__":  # pragma: no cover - manual invocation
    raise SystemExit(pytest.main([__file__, "-v", "-p", "no:cacheprovider"]))
