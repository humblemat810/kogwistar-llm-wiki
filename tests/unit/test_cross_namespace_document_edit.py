"""Frozen tests for cross-namespace document_edit apply (ADR D1).

Contract under test (``doc/adr_cross_namespace_document_edit.md`` D1):

- ``resolve_document_edit_endpoints`` unions active node ids across the
  ontology-declared graph spaces (default source/base_kg/curated), records
  the owning namespace per id, and reports ids that resolve nowhere.
- The union is filtered by the caller's authorized (readable) namespaces;
  resolution never widens write scope.
- ``apply_document_edit`` groups pending (``maintenance_first``) pages that
  live in the ``source`` namespace: endpoints resolve cross-namespace while
  the ``document_group`` node and the N-ary ``member_of_document`` edge are
  written into ``curated_kg`` (append-only; raw pages stay untouched).
- Unknown endpoint ids still fail with ``missing_edge_endpoint``.
- The resolution namespace set follows the ontology package's
  ``endpoint_resolution`` declaration (configurable per workspace JSON).
"""

from __future__ import annotations

import json
from collections.abc import Sequence
from pathlib import Path
from types import SimpleNamespace

import pytest
from kogwistar.engine_core.models import Grounding, Node, Span

from kogwistar_llm_wiki import build_in_memory_namespace_engines
from kogwistar_llm_wiki.agent.document_edit_apply import (
    apply_document_edit,
    resolve_document_edit_endpoints,
)
from kogwistar_llm_wiki.agent.document_edit_tools import build_document_edit_proposal
from kogwistar_llm_wiki.configuration.workspace import WorkspaceNamespaces
from kogwistar_llm_wiki.ontology.config import BUNDLED_ONTOLOGY_PACKAGE_PATH
from kogwistar_llm_wiki.ontology.resolver import (
    OntologyResolver,
    _package_content_digest,
    _parse_ontology_package,
)
from kogwistar_llm_wiki.utils import _temporary_namespace

_WORKSPACE = "ws-cross-namespace"


# --- Namespace-aware fake ------------------------------------------------
# The in-memory test backend does not isolate unfiltered reads per storage
# namespace. The fakes below emulate the production backends' storage-scoped
# namespace isolation so the union / owner-map / RBAC logic of
# ``resolve_document_edit_endpoints`` is verified against the same contract
# the maintenance applier relies on in production.


class _FakeNode:
    __slots__ = ("id",)

    def __init__(self, node_id: str) -> None:
        self.id = node_id


class _FakeNamespaceRead:
    """Read boundary honoring the scoped engine's ``namespace`` attribute."""

    def __init__(self, engine: "_FakeNamespaceEngine") -> None:
        self._e = engine

    def get_nodes(
        self,
        *,
        ids: Sequence[str] | None = None,
        resolve_mode: str = "active_only",
    ) -> list[_FakeNode]:
        """Return only projected active ids, plus exact-ID recovery records."""
        if ids is not None:
            node_ids = [node_id for node_id in ids if node_id in self._e._direct]
        else:
            node_ids = self._e._data.get(self._e.namespace, ())
        return [
            _FakeNode(node_id)
            for node_id in node_ids
        ]


class _FakeNamespaceEngine:
    def __init__(self, data: dict[str, tuple[str, ...]]) -> None:
        self.namespace = "unscoped"
        self.read = _FakeNamespaceRead(self)
        self._data = data
        self._direct: set[str] = set()

    def add_direct(self, namespace: str, node_id: str) -> None:
        self._direct.add(node_id)
        self._data.setdefault(namespace, ())
        self._data[namespace] = (*self._data[namespace], node_id)


def _resolution_engines(data: dict[str, tuple[str, ...]]):
    return SimpleNamespace(kg=_FakeNamespaceEngine(data))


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
        doc_id="doc-cross-namespace",
        mentions=[Grounding(spans=[_span("doc-cross-namespace", node_id)])],
        metadata={
            "workspace_id": workspace_id,
            "graph_space": "source",
            "semantic_node_type": "PAGE",
        },
    )


def _seed_page(engines, namespace: str, workspace_id: str, node_id: str) -> None:
    with _temporary_namespace(engines.kg, namespace):
        engines.kg.write.add_node(_page_node(workspace_id, node_id))


def _group_pages_proposal(workspace_id: str, page_node_ids: tuple[str, ...]):
    resolver = OntologyResolver.load_from_file()
    validation = resolver.validate_edit(
        workspace_id=workspace_id,
        operation="group_pages",
        document_id="doc-cross-namespace",
        page_node_ids=page_node_ids,
        source_cluster_id="cluster:cross-namespace",
        page_number_map={
            node_id: number
            for number, node_id in enumerate(page_node_ids, start=1)
        },
    )
    assert validation.valid is True, validation.errors
    return build_document_edit_proposal(
        workspace_id=workspace_id,
        operation="group_pages",
        document_id="doc-cross-namespace",
        page_node_ids=page_node_ids,
        source_cluster_id="cluster:cross-namespace",
        validation=validation,
    )


def _write_custom_package(path: Path, *, namespaces: tuple[str, ...]) -> Path:
    """Write a bundled-derived package with overridden resolution namespaces."""
    raw = json.loads(BUNDLED_ONTOLOGY_PACKAGE_PATH.read_text(encoding="utf-8"))
    raw["endpoint_resolution"] = {
        "namespaces": list(namespaces),
        "write_namespace": "curated_kg",
    }
    raw.pop("content_digest", None)
    package = _parse_ontology_package(raw)
    raw["content_digest"] = _package_content_digest(package)
    verified = _parse_ontology_package(raw)
    assert verified.verify_digest()
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(raw, indent=2) + "\n", encoding="utf-8")
    return path


def test_endpoint_resolution_unions_source_base_kg_curated() -> None:
    """The union spans all three declared spaces with an owner map."""
    ns = WorkspaceNamespaces(_WORKSPACE)
    engines = _resolution_engines(
        {
            ns.source_space: ("page-source",),
            ns.base_kg_space: ("page-base",),
            ns.curated_kg_space: ("page-curated",),
        }
    )

    resolution = resolve_document_edit_endpoints(
        engines,
        _WORKSPACE,
        ("page-source", "page-base", "page-curated", "page-ghost"),
    )

    assert {
        "page-source",
        "page-base",
        "page-curated",
    } == resolution.active_node_ids
    assert resolution.owner_namespaces["page-source"] == "source"
    assert resolution.owner_namespaces["page-base"] == "base_kg"
    assert resolution.owner_namespaces["page-curated"] == "curated_kg"
    assert resolution.missing_node_ids == ("page-ghost",)


def test_endpoint_resolution_filtered_by_caller_readable_namespaces() -> None:
    """An authorized-namespaces filter never widens the resolution set."""
    ns = WorkspaceNamespaces(_WORKSPACE)
    engines = _resolution_engines(
        {
            ns.source_space: ("page-source",),
            ns.base_kg_space: ("page-base",),
            ns.curated_kg_space: ("page-curated",),
        }
    )

    resolution = resolve_document_edit_endpoints(
        engines,
        _WORKSPACE,
        ("page-source", "page-base", "page-curated"),
        authorized_namespaces=("source",),
    )

    assert "page-source" in resolution.active_node_ids
    assert "page-base" not in resolution.active_node_ids
    assert "page-curated" not in resolution.active_node_ids
    assert resolution.missing_node_ids == ("page-base", "page-curated")


def test_endpoint_resolution_recovers_uncapped_ids_from_exact_lookup() -> None:
    """Exact-ID reads can recover nodes omitted from a capped projection scan."""
    ns = WorkspaceNamespaces(_WORKSPACE)
    engine = _FakeNamespaceEngine({
        ns.source_space: (),
        ns.base_kg_space: (),
        ns.curated_kg_space: (),
    })
    engine.add_direct(ns.source_space, "page-uncapped")
    engines = SimpleNamespace(kg=engine)

    resolution = resolve_document_edit_endpoints(
        engines,
        _WORKSPACE,
        ("page-uncapped",),
    )

    assert resolution.owner_namespaces == {"page-uncapped": "source"}
    assert resolution.missing_node_ids == ()


def test_apply_groups_pending_pages_into_curated_document_group() -> None:
    """Pending source-namespace pages group without re-ingest or mutation."""
    engines = build_in_memory_namespace_engines()
    try:
        ns = WorkspaceNamespaces(_WORKSPACE)
        page_ids = ("page-one", "page-two", "page-three")
        for page_id in page_ids:
            _seed_page(engines, ns.source_space, _WORKSPACE, page_id)
        pages_before = {}
        with _temporary_namespace(engines.kg, ns.source_space):
            for node in engines.kg.read.get_nodes(ids=list(page_ids)):
                pages_before[node.id] = node.model_dump()
        assert len(pages_before) == 3

        proposal = _group_pages_proposal(_WORKSPACE, page_ids)
        result = apply_document_edit(engines, proposal)

        assert result["applied"] is True, result
        assert result["endpoint_resolution"]["missing_node_ids"] == []

        group_mutations = [
            mutation
            for mutation in proposal.validation.proposed_mutations
            if mutation.get("operation") == "add_node"
            and mutation.get("node_class") == "document_group"
        ]
        assert len(group_mutations) == 1
        group_id = group_mutations[0]["node"]["node_id"]

        with _temporary_namespace(engines.kg, ns.curated_kg_space):
            persisted_group = engines.kg.read.get_nodes(ids=[group_id])
            persisted_edges = engines.kg.read.get_edges(
                where={"workspace_id": _WORKSPACE},
                resolve_mode="active_only",
            )
        assert len(persisted_group) == 1
        membership = [
            edge
            for edge in persisted_edges
            if edge.relation == "member_of_document"
        ]
        assert len(membership) == 1
        assert sorted(membership[0].source_ids) == sorted(page_ids)
        assert list(membership[0].target_ids) == [group_id]
        # N-ary edge: three sources plus one target is a true hyperedge.
        assert len(membership[0].source_ids) + len(membership[0].target_ids) > 2

        # Append-only: the raw source pages are untouched.
        with _temporary_namespace(engines.kg, ns.source_space):
            pages_after = {
                node.id: node.model_dump()
                for node in engines.kg.read.get_nodes(ids=list(page_ids))
            }
        assert pages_after == pages_before
    finally:
        engines.close()


def test_unknown_endpoint_still_rejected() -> None:
    """Ids that resolve nowhere fail with missing_edge_endpoint."""
    engines = build_in_memory_namespace_engines()
    try:
        proposal = _group_pages_proposal(_WORKSPACE, ("ghost-one", "ghost-two"))
        result = apply_document_edit(engines, proposal)

        assert result["applied"] is False
        assert result["endpoint_resolution"]["missing_node_ids"] == [
            "ghost-one",
            "ghost-two",
        ]
        codes = {issue["code"] for issue in result["validation"]["issues"]}
        assert "missing_edge_endpoint" in codes
    finally:
        engines.close()


def test_resolution_namespaces_from_ontology_config_override(
    tmp_path: Path,
) -> None:
    """A custom JSON package narrows the resolution namespace set."""
    package_path = _write_custom_package(
        tmp_path / "custom_ontology.json", namespaces=("base_kg",)
    )
    resolver = OntologyResolver.load_from_file(package_path)
    assert resolver.package is not None
    assert resolver.package.endpoint_resolution is not None
    assert resolver.package.endpoint_resolution.namespaces == ("base_kg",)

    ns = WorkspaceNamespaces(_WORKSPACE)
    engines = _resolution_engines(
        {
            ns.source_space: ("page-source",),
            ns.base_kg_space: ("page-base",),
        }
    )

    # With the override, only base_kg resolves: the source-namespace page
    # is missing and resolution fails closed for it.
    restricted = resolve_document_edit_endpoints(
        engines,
        _WORKSPACE,
        ("page-source", "page-base"),
        namespaces=resolver.package.endpoint_resolution.namespaces,
    )
    assert "page-base" in restricted.active_node_ids
    assert "page-source" not in restricted.active_node_ids
    assert restricted.missing_node_ids == ("page-source",)

    # The full default set resolves both pages.
    full = resolve_document_edit_endpoints(
        engines,
        _WORKSPACE,
        ("page-source", "page-base"),
    )
    assert full.missing_node_ids == ()


if __name__ == "__main__":  # pragma: no cover - manual invocation
    raise SystemExit(pytest.main([__file__, "-v", "-p", "no:cacheprovider"]))
