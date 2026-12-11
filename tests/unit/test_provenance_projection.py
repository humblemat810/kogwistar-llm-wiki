from __future__ import annotations

import socket
import sqlite3
from dataclasses import asdict
from types import SimpleNamespace
from urllib import request as urllib_request

import pytest
from kogwistar_obsidian_sink.core.models import ProjectionEntity, SemanticRelationship

from kogwistar_llm_wiki.projections.provenance import (
    build_provenance_view,
    sanitize_projection_entity,
)
from kogwistar_llm_wiki.projections.snapshot import ProjectionSnapshotMixin


def _node(node_id: str, *, visibility: str = "public", owner_id: str | None = None):
    return SimpleNamespace(
        id=node_id,
        label=node_id,
        type="entity",
        summary=f"summary:{node_id}",
        metadata={
            "visibility": visibility,
            "owner_id": owner_id,
            "workspace_id": "ws",
            "lifecycle_status": "active",
        },
        source_ids=[],
        target_ids=[],
        relation=None,
    )


def _edge(source: str, target: str, relation: str = "derived_from"):
    return SimpleNamespace(
        id=f"{relation}:{source}:{target}",
        source_ids=[source],
        target_ids=[target],
        relation=relation,
        metadata={"workspace_id": "ws"},
        summary="lineage",
    )


def _projection_entity() -> ProjectionEntity:
    return ProjectionEntity(
        kg_id="derived",
        title="derived",
        entity_type="entity",
        summary="derived summary",
        metadata={
            "source_node_ids": ["private:a", "public:b"],
            "derived_from_ids": ["private:a"],
            "source_document_ids": ["private:doc"],
            "source_uri": "https://private.example/report",
            "visibility": "projection",
        },
        source_ids=["public:b"],
        target_ids=[],
        relation=None,
        relationships=[
            SemanticRelationship(
                source_id="derived",
                target_id="public:b",
                relation_type="derived_from",
                properties={"derived_from_ids": ["private:a"], "safe": "kept"},
            )
        ],
        body="derived summary",
    )


def test_external_view_redacts_derived_private_sources() -> None:
    nodes = [_node("derived", visibility="projection"), _node("private:a", visibility="private"), _node("public:b")]
    edges = [_edge("derived", "private:a"), _edge("derived", "public:b")]
    view = build_provenance_view(
        nodes=nodes,
        edges=edges,
        root_id="derived",
        principal_id="alice",
        view="external",
        workspace_id="ws",
    )

    assert view.visible_source_count == 1
    assert view.redacted_source_count == 1
    assert "private:a" not in view.model_dump_json()
    assert "public:b" in view.model_dump_json()

    class Harness(ProjectionSnapshotMixin):
        def __init__(self) -> None:
            self.engines = SimpleNamespace(
                conversation=SimpleNamespace(meta_sqlite=sqlite3.connect(":memory:"))
            )

        def _read_workspace_nodes(self, **_kwargs: object) -> list[object]:
            return nodes

        def _read_workspace_edges(self, **_kwargs: object) -> list[object]:
            return edges

    from kogwistar_llm_wiki.configuration.workspace import GraphSpace

    pipeline_view = Harness().build_provenance_view(
        "ws",
        "derived",
        principal_id="alice",
        graph_spaces=[GraphSpace.CURATED_KG],
    )
    assert pipeline_view.visible_source_count == 1
    assert pipeline_view.redacted_source_count == 1


def test_public_summary_does_not_declassify_sources() -> None:
    view = build_provenance_view(
        nodes=[_node("public-summary", visibility="projection"), _node("private:a", visibility="private")],
        edges=[_edge("public-summary", "private:a", "summarizes")],
        root_id="public-summary",
        principal_id="alice",
        view="external",
        workspace_id="ws",
    )

    assert view.items[0].reference is not None
    assert view.redacted_source_count == 1
    assert view.complete is False


def test_snapshot_metadata_redaction_preserves_projection_shape() -> None:
    entity = _projection_entity()

    sanitized = sanitize_projection_entity(entity, visible_ids={"derived", "public:b"})

    assert sanitized.metadata["source_node_ids"] == ["public:b"]
    assert sanitized.metadata["derived_from_ids"] == []
    assert sanitized.metadata["source_document_ids"] == []
    assert "source_uri" not in sanitized.metadata
    assert sanitized.metadata["visibility"] == "projection"
    assert sanitized.source_ids == ["public:b"]
    assert set(asdict(sanitized)) == set(asdict(entity))


def test_relationship_properties_are_sanitized() -> None:
    sanitized = sanitize_projection_entity(_projection_entity(), visible_ids={"derived", "public:b"})

    assert sanitized.relationships[0].properties["derived_from_ids"] == []
    assert sanitized.relationships[0].properties["safe"] == "kept"


def test_legacy_projection_shape_remains_parseable() -> None:
    entity = _projection_entity()

    sanitized = sanitize_projection_entity(entity, visible_ids={"derived", "public:b"})
    import json

    restored = ProjectionEntity(**json.loads(json.dumps(asdict(sanitized))))

    assert asdict(restored) == asdict(sanitized)


def test_no_network_fetch_during_resolution(monkeypatch: pytest.MonkeyPatch) -> None:
    def tripwire(*args: object, **kwargs: object) -> None:
        raise AssertionError("network access is forbidden during provenance resolution")

    monkeypatch.setattr(socket, "create_connection", tripwire)
    monkeypatch.setattr(urllib_request, "urlopen", tripwire)

    view = build_provenance_view(
        nodes=[_node("root"), _node("https://example.test/source")],
        edges=[_edge("root", "https://example.test/source")],
        root_id="root",
        principal_id="alice",
        view="external",
        workspace_id="ws",
    )

    assert view.complete is True
