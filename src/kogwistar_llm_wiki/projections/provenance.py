"""Read-side provenance projection adapters for llm-wiki."""

from __future__ import annotations

from collections.abc import Iterable, Mapping
from dataclasses import replace
from typing import Literal, cast

from kogwistar.json_types import JsonValue
from kogwistar.provenance import (
    ProvenancePrincipal,
    ProvenanceResolver,
    ProvenanceSnapshot,
    ProvenanceViewV1,
    RedactionEventV1,
    parse_provenance_reference,
)
from kogwistar_obsidian_sink.core.models import ProjectionEntity, SemanticRelationship

_PROVENANCE_ID_LIST_FIELDS = frozenset(
    {
        "source_node_ids",
        "derived_from_ids",
        "lineage_node_ids",
        "lineage_edge_ids",
        "depends_on_ids",
        "source_document_ids",
        "evidence_run_ids",
        "replaces_ids",
    }
)
_PROVENANCE_ID_FIELDS = frozenset({"source_document_id", "parse_generation_member_id"})


def build_provenance_view(
    *,
    nodes: Iterable[object],
    edges: Iterable[object],
    root_id: str,
    principal_id: str,
    view: Literal["internal", "external"] = "external",
    workspace_id: str | None = None,
    documents: Iterable[object] = (),
    redaction_events: Iterable[RedactionEventV1] = (),
    max_depth: int = 8,
    max_steps: int = 64,
    require_complete: bool = False,
) -> ProvenanceViewV1:
    """Resolve a graph root without fetching any external resource."""

    snapshot = ProvenanceSnapshot.from_graph(
        nodes=nodes,
        edges=edges,
        documents=cast(Iterable, documents),
        redaction_events=redaction_events,
    )
    resolver = ProvenanceResolver(snapshot, max_depth=max_depth, max_steps=max_steps)
    return resolver.resolve(
        parse_provenance_reference(root_id),
        principal=ProvenancePrincipal(principal_id=principal_id, security_scope=workspace_id),
        view=view,
        require_complete=require_complete,
    )


def _filtered_ids(value: object, visible_ids: set[str]) -> list[JsonValue]:
    if isinstance(value, str) and value:
        return [value] if value in visible_ids else []
    if isinstance(value, (list, tuple, set, frozenset)):
        return cast(list[JsonValue], sorted({str(item) for item in value if str(item) in visible_ids}))
    return []


def _safe_metadata(metadata: Mapping[str, JsonValue], visible_ids: set[str]) -> dict[str, JsonValue]:
    result = dict(metadata)
    for key in _PROVENANCE_ID_LIST_FIELDS:
        if key in result:
            result[key] = _filtered_ids(result[key], visible_ids)
    for key in _PROVENANCE_ID_FIELDS:
        if key in result and str(result[key] or "") not in visible_ids:
            result.pop(key, None)
    if "source_uri" in result:
        source_ids = set(_filtered_ids(result.get("source_document_ids"), visible_ids))
        source_id = str(result.get("source_document_id") or "")
        if source_id:
            source_ids.add(source_id) if source_id in visible_ids else None
        if not source_ids:
            result.pop("source_uri", None)
    return result


def _safe_relationship(relationship: SemanticRelationship, visible_ids: set[str]) -> SemanticRelationship:
    return replace(relationship, properties=_safe_metadata(relationship.properties, visible_ids))


def sanitize_projection_entity(entity: ProjectionEntity, *, visible_ids: set[str]) -> ProjectionEntity:
    """Keep the legacy entity shape while removing non-visible lineage data."""

    return replace(
        entity,
        metadata=_safe_metadata(entity.metadata, visible_ids),
        relationships=[_safe_relationship(item, visible_ids) for item in entity.relationships],
    )


__all__ = ["build_provenance_view", "sanitize_projection_entity"]
