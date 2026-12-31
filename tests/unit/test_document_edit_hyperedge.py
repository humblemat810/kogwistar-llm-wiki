"""Frozen tests for N-ary document grouping (ADR D2/D3/D5).

Contract under test (``doc/adr_cross_namespace_document_edit.md``):

- ``MaintenancePatchOperation`` accepts ``from_node_ids``/``to_node_ids``
  list forms; mixing scalar and list on one side, empty lists, and blank
  ids are rejected (D3).
- ``validate_maintenance_patch`` checks *every* endpoint of every form
  against active-or-created nodes (D3).
- Applying an N-ary patch persists one core edge with multi-element
  ``source_ids`` (D3).
- ``group_pages`` validates against the bundled ontology and emits one
  ``document_group`` node plus one N-ary ``member_of_document`` edge
  (D2/D5); cardinality bounds come from the ontology package and violations
  produce the frozen ``edge_cardinality_violation:<relation>:<side>`` code.
- Legacy ``mark_same_document`` proposal digests stay byte-stable (D2).
"""

from __future__ import annotations

import json
from pathlib import Path

import pytest
from kogwistar.engine_core.models import Grounding, Node, Span

from kogwistar_llm_wiki import build_in_memory_namespace_engines
from kogwistar_llm_wiki.agent.document_edit_tools import (
    compute_document_edit_digest,
)
from kogwistar_llm_wiki.configuration.workspace import WorkspaceNamespaces
from kogwistar_llm_wiki.maintenance.maintenance_patch_apply import (
    apply_maintenance_patch,
)
from kogwistar_llm_wiki.maintenance.maintenance_patches import (
    MaintenanceIntent,
    MaintenanceOperationKind,
    MaintenancePatch,
    MaintenancePatchOperation,
    MaintenanceProvenance,
    validate_maintenance_patch,
)
from kogwistar_llm_wiki.ontology.config import BUNDLED_ONTOLOGY_PACKAGE_PATH
from kogwistar_llm_wiki.ontology.resolver import (
    OntologyResolver,
    _package_content_digest,
    _parse_ontology_package,
)
from kogwistar_llm_wiki.utils import _temporary_namespace

_WORKSPACE = "ws-hyperedge"

# Frozen cross-language constant: the legacy proposal digest (mirrors
# tests/unit/test_document_edit.py::test_cross_language_digest_constant and
# the Rust port in rust/crates/kogwistar-llm-wiki-port/src/document_edit.rs).
_LEGACY_DIGEST = "sha256:c4f8bdcbf83c74173190e566da08d0e2ae4f737d56ae58aff0a4e799262ec36f"


def _provenance() -> MaintenanceProvenance:
    return MaintenanceProvenance(
        source_document_id="doc-hyper",
        source_pointers=[
            {
                "doc_id": "doc-hyper",
                "start_char": 0,
                "end_char": 4,
                "excerpt": "page",
                "source_cluster_id": "cluster-hyper",
            }
        ],
        maintenance_run_id="run-hyperedge",
        confidence=1.0,
    )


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


def _node(node_id: str) -> Node:
    return Node(
        id=node_id,
        label=node_id,
        type="entity",
        summary=node_id,
        doc_id="doc-hyper",
        mentions=[Grounding(spans=[_span("doc-hyper", node_id)])],
        metadata={"workspace_id": _WORKSPACE, "graph_space": "curated_kg"},
    )


def _binary_package_without_cardinality(path: Path) -> Path:
    """Bundled-derived package with member_of_document capped at one source."""
    raw = json.loads(BUNDLED_ONTOLOGY_PACKAGE_PATH.read_text(encoding="utf-8"))
    for shape in raw["edge_shapes"]:
        if shape["relation"] == "member_of_document":
            shape.pop("max_source_endpoints", None)
            shape.pop("max_target_endpoints", None)
    raw.pop("content_digest", None)
    package = _parse_ontology_package(raw)
    raw["content_digest"] = _package_content_digest(package)
    assert _parse_ontology_package(raw).verify_digest()
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(raw, indent=2) + "\n", encoding="utf-8")
    return path


def test_operation_accepts_list_endpoints_and_rejects_mixed_forms() -> None:
    """List forms normalize; mixing scalar and list on one side fails."""
    operation = MaintenancePatchOperation(
        operation_id="op-list",
        kind=MaintenanceOperationKind.ADD_EDGE,
        edge_id=f"ws:{_WORKSPACE}:edge:member-hyper",
        from_node_ids=["page-a", "page-b", "page-c"],
        to_node_id="group-1",
        relation="member_of_document",
        provenance=_provenance(),
    )
    assert operation.edge_source_ids == ("page-a", "page-b", "page-c")
    assert operation.edge_target_ids == ("group-1",)

    scalar = MaintenancePatchOperation(
        operation_id="op-scalar",
        kind=MaintenanceOperationKind.ADD_EDGE,
        edge_id=f"ws:{_WORKSPACE}:edge:member-legacy",
        from_node_id="page-a",
        to_node_id="group-1",
        relation="member_of_document",
        provenance=_provenance(),
    )
    assert scalar.edge_source_ids == ("page-a",)

    with pytest.raises(ValueError):
        MaintenancePatchOperation(
            operation_id="op-mixed",
            kind=MaintenanceOperationKind.ADD_EDGE,
            edge_id=f"ws:{_WORKSPACE}:edge:mixed",
            from_node_id="page-a",
            from_node_ids=["page-b"],
            to_node_id="group-1",
            relation="member_of_document",
            provenance=_provenance(),
        )
    with pytest.raises(ValueError):
        MaintenancePatchOperation(
            operation_id="op-mixed-target",
            kind=MaintenanceOperationKind.ADD_EDGE,
            edge_id=f"ws:{_WORKSPACE}:edge:mixed-target",
            from_node_id="page-a",
            to_node_id="group-1",
            to_node_ids=["group-2"],
            relation="member_of_document",
            provenance=_provenance(),
        )
    with pytest.raises(ValueError):
        MaintenancePatchOperation(
            operation_id="op-blank",
            kind=MaintenanceOperationKind.ADD_EDGE,
            edge_id=f"ws:{_WORKSPACE}:edge:blank",
            from_node_ids=["page-a", ""],
            to_node_id="group-1",
            relation="member_of_document",
            provenance=_provenance(),
        )
    with pytest.raises(ValueError):
        MaintenancePatchOperation(
            operation_id="op-missing",
            kind=MaintenanceOperationKind.ADD_EDGE,
            edge_id=f"ws:{_WORKSPACE}:edge:missing",
            relation="member_of_document",
            provenance=_provenance(),
        )


def test_validator_checks_every_endpoint() -> None:
    """Every list endpoint is checked; the scalar form still works."""
    patch = MaintenancePatch(
        patch_id="patch-hyper-validate",
        intent=MaintenanceIntent.DERIVE_ENTITY,
        scope={"workspace_id": _WORKSPACE},
        operations=[
            MaintenancePatchOperation(
                operation_id="op-hyper",
                kind=MaintenanceOperationKind.ADD_EDGE,
                edge_id=f"ws:{_WORKSPACE}:edge:member-hyper",
                from_node_ids=["page-ok", "page-ghost"],
                to_node_id="group-1",
                relation="member_of_document",
                provenance=_provenance(),
            )
        ],
    )
    report = validate_maintenance_patch(
        patch,
        active_node_ids={"page-ok", "group-1"},
        active_edge_ids=set(),
        namespace_prefix=f"ws:{_WORKSPACE}:",
    )
    assert report.valid is False
    endpoint_issues = [
        issue for issue in report.issues if issue.code == "missing_edge_endpoint"
    ]
    assert len(endpoint_issues) == 1
    assert "page-ghost" in endpoint_issues[0].message


def test_hyperedge_apply_persists_multi_source_edge() -> None:
    """An N-ary patch writes one core edge with all source endpoints."""
    engines = build_in_memory_namespace_engines()
    try:
        ns = WorkspaceNamespaces(_WORKSPACE)
        page_ids = ("page-a", "page-b", "page-c")
        group_id = f"ws:{_WORKSPACE}:node:document_group:hyper"
        with _temporary_namespace(engines.kg, ns.curated_kg_space):
            for node_id in (*page_ids, group_id):
                engines.kg.write.add_node(_node(node_id))

        edge_id = f"ws:{_WORKSPACE}:edge:member-hyper"
        patch = MaintenancePatch(
            patch_id="patch-hyper-apply",
            intent=MaintenanceIntent.DERIVE_ENTITY,
            scope={"workspace_id": _WORKSPACE},
            operations=[
                MaintenancePatchOperation(
                    operation_id="op-hyper",
                    kind=MaintenanceOperationKind.ADD_EDGE,
                    edge_id=edge_id,
                    from_node_ids=list(page_ids),
                    to_node_id=group_id,
                    relation="member_of_document",
                    provenance=_provenance(),
                )
            ],
        )
        # The applier writes under the ambient namespace by design; the
        # production scope wrapper opens the curated space first. Mirror it so
        # the edge and the read-back below share one graph space.
        with _temporary_namespace(engines.kg, ns.curated_kg_space):
            result = apply_maintenance_patch(
                engines.kg,
                patch,
                active_node_ids={*page_ids, group_id},
                namespace_prefix=f"ws:{_WORKSPACE}:",
            )
            assert result.status.value == "applied", result.validation.model_dump()
            persisted = engines.kg.read.get_edges(ids=[edge_id])
        assert len(persisted) == 1
        edge = persisted[0]
        assert edge.relation == "member_of_document"
        assert sorted(edge.source_ids) == sorted(page_ids)
        assert list(edge.target_ids) == [group_id]
    finally:
        engines.close()


def test_cardinality_violation_rejected(tmp_path: Path) -> None:
    """Ontology cardinality bounds fail closed with the frozen code."""
    package_path = _binary_package_without_cardinality(
        tmp_path / "binary_member.json"
    )
    resolver = OntologyResolver.load_from_file(package_path)
    result = resolver.validate_edit(
        workspace_id=_WORKSPACE,
        operation="group_pages",
        document_id="doc-hyper",
        page_node_ids=("page-a", "page-b"),
        source_cluster_id="cluster-hyper",
    )
    assert result.valid is False
    assert "edge_cardinality_violation:member_of_document:source" in result.errors


def test_group_pages_emits_group_node_and_hyperedge() -> None:
    """group_pages emits one group node plus one N-ary membership edge."""
    resolver = OntologyResolver.load_from_file()
    page_ids = ("page-a", "page-b", "page-c")
    result = resolver.validate_edit(
        workspace_id=_WORKSPACE,
        operation="group_pages",
        document_id="doc-hyper",
        page_node_ids=page_ids,
        source_cluster_id="cluster-hyper",
        page_number_map={"page-a": 1, "page-b": 2, "page-c": 3},
    )
    assert result.valid is True, result.errors

    group_nodes = [
        mutation
        for mutation in result.proposed_mutations
        if mutation.get("operation") == "add_node"
        and mutation.get("node_class") == "document_group"
    ]
    assert len(group_nodes) == 1
    group_id = group_nodes[0]["node"]["node_id"]
    assert group_nodes[0]["node"]["page_count"] == 3

    membership = [
        mutation
        for mutation in result.proposed_mutations
        if mutation.get("operation") == "add_edge"
        and mutation.get("relation") == "member_of_document"
    ]
    assert len(membership) == 1
    assert list(membership[0]["source_ids"]) == list(page_ids)
    assert membership[0]["target_id"] == group_id
    assert membership[0]["hyperedge"] is True

    next_page = [
        mutation
        for mutation in result.proposed_mutations
        if mutation.get("operation") == "add_edge"
        and mutation.get("relation") == "next_page"
    ]
    assert [
        (edge["source_id"], edge["target_id"]) for edge in next_page
    ] == [("page-a", "page-b"), ("page-b", "page-c")]

    summaries = [
        mutation
        for mutation in result.proposed_mutations
        if mutation.get("operation") == "document_group"
    ]
    assert len(summaries) == 1
    assert summaries[0]["group_id"] == group_id


def test_legacy_mark_same_document_digest_stable() -> None:
    """Legacy digests are frozen; the new operation changes only its own."""
    legacy = compute_document_edit_digest(
        workspace_id="ws-1",
        operation="mark_same_document",
        document_id="doc-a",
        page_node_ids=("n1",),
        source_cluster_id="c-1",
    )
    assert legacy == _LEGACY_DIGEST

    grouping = compute_document_edit_digest(
        workspace_id="ws-1",
        operation="group_pages",
        document_id="doc-a",
        page_node_ids=("n1",),
        source_cluster_id="c-1",
    )
    assert grouping != legacy


if __name__ == "__main__":  # pragma: no cover - manual invocation
    raise SystemExit(pytest.main([__file__, "-v", "-p", "no:cacheprovider"]))
