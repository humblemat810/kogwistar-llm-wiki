"""Workspace-scoped ontology resolution and document edit validation.

This module resolves the page-document-assembler ontology for a workspace
and validates ``document_edit`` proposals before they reach the mutation path.

It mirrors the kogwistar core ontology contract
(:mod:`kogwistar.ogwistar.ontology.models`) without modifying core: all
ontology definitions live here in the llm-wiki app layer so the package can
be vendored into a separate repo later with no API breakage.

Curated topology edits (``assert_topic_link``, ``assert_contradiction``,
``assert_supports``) resolve cited spans through the borrowed kg-doc-parser
pipeline: caller-supplied offsets are authoritative when the source slice
agrees, otherwise an exact-then-fuzzy search relocates the span and the
excerpt is rehydrated from the authoritative slice. Offsets follow core
``kogwistar.engine_core.span_models.Span`` semantics (exclusive ``end_char``,
``-1`` marks end-of-source); fuzzy search reuses the core
``kogwistar.fuzzy_offsets`` mechanism that llm-wiki already depends on.
"""

from __future__ import annotations

import hashlib
import json
import logging
from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Literal
from uuid import UUID

from kogwistar.fuzzy_offsets import find_best_fuzzy_span
from kogwistar.id_provider import stable_id

logger = logging.getLogger(__name__)

_ONTOLOGY_PATH = Path(__file__).with_name("page_document_assembler.json")

# Offsets follow core ``Span``: ``end_char`` is exclusive; ``-1`` marks
# end-of-source and is resolved against the excerpt length.
END_OF_SOURCE_SENTINEL = -1

PointerScope = Literal["total", "aggregate"]
RepairMethod = Literal["authoritative", "exact", "fuzzy"]


@dataclass(frozen=True, slots=True)
class OntologyClassDescriptor:
    """Declares an allowed node class shape in the assembler ontology."""

    name: str
    description: str
    required_fields: tuple[str, ...] = ()
    optional_fields: tuple[str, ...] = ()

    def validate_node(self, node: Mapping[str, Any]) -> list[str]:
        errors: list[str] = []
        for field_name in self.required_fields:
            if field_name not in node:
                errors.append(f"missing required field: {field_name}")
        return errors


@dataclass(frozen=True, slots=True)
class OntologyRelationDescriptor:
    """Declares an allowed edge relation shape."""

    name: str
    description: str
    source_role: str
    target_role: str


@dataclass(frozen=True, slots=True)
class OntologyEdgeShapeDescriptor:
    """Declares valid endpoint role combinations for an edge type."""

    relation: str
    allowed_source_roles: tuple[str, ...]
    allowed_target_roles: tuple[str, ...]
    # Cardinality bounds per side; 1 (the default when absent from JSON)
    # means binary-only, 0 means unbounded, N means at most N endpoints.
    # Mirrored by the Rust port ``OntologyEdgeShapeDescriptor`` in
    # ``rust/crates/kogwistar-llm-wiki-port/src/document_edit.rs``.
    max_source_endpoints: int = 1
    max_target_endpoints: int = 1


@dataclass(frozen=True, slots=True)
class OntologyEndpointResolution:
    """Declares which graph spaces document_edit endpoints resolve in.

    Mirrors the JSON ``endpoint_resolution`` object and the Rust port
    ``OntologyEndpointResolution`` (ADR
    ``doc/adr_cross_namespace_document_edit.md`` D5).
    """

    namespaces: tuple[str, ...] = ("source", "base_kg", "curated_kg")
    write_namespace: str = "curated_kg"


@dataclass(frozen=True, slots=True)
class OntologyPackage:
    """Self-verifying ontology package mirroring core's OntologyPackage."""

    version: int
    name: str
    description: str
    classes: tuple[OntologyClassDescriptor, ...]
    relations: tuple[OntologyRelationDescriptor, ...]
    edge_shapes: tuple[OntologyEdgeShapeDescriptor, ...]
    content_digest: str
    endpoint_resolution: OntologyEndpointResolution | None = None

    def verify_digest(self) -> bool:
        return _package_content_digest(self) == self.content_digest


def _normalized_package_payload(package: OntologyPackage) -> dict[str, Any]:
    """Return the frozen digest-normalization subset of ``package``.

    The normalization is a contract: the Rust port renders this exact
    payload byte-identically (see ``python_digest_payload`` in
    ``rust/crates/kogwistar-llm-wiki-port/src/document_edit.rs``).
    Cardinality bounds and ``endpoint_resolution`` enter the digest only
    when non-default so existing packages keep their historical digests.
    """
    payload: dict[str, Any] = {
        "version": package.version,
        "name": package.name,
        "classes": [
            {"name": c.name, "required_fields": c.required_fields}
            for c in package.classes
        ],
        "relations": [
            {
                "name": r.name,
                "source_role": r.source_role,
                "target_role": r.target_role,
            }
            for r in package.relations
        ],
        "edge_shapes": [
            {
                "relation": e.relation,
                "allowed_source_roles": e.allowed_source_roles,
                "allowed_target_roles": e.allowed_target_roles,
                **({} if e.max_source_endpoints == 1 else {"max_source_endpoints": e.max_source_endpoints}),
                **({} if e.max_target_endpoints == 1 else {"max_target_endpoints": e.max_target_endpoints}),
            }
            for e in package.edge_shapes
        ],
    }
    if package.endpoint_resolution is not None:
        payload["endpoint_resolution"] = {
            "namespaces": list(package.endpoint_resolution.namespaces),
            "write_namespace": package.endpoint_resolution.write_namespace,
        }
    return payload


def _package_content_digest(package: OntologyPackage) -> str:
    """Return the frozen content digest of ``package``."""
    return hashlib.sha256(
        json.dumps(_normalized_package_payload(package), sort_keys=True).encode("utf-8")
    ).hexdigest()


@dataclass(frozen=True, slots=True)
class EditValidationResult:
    """Outcome of validating a document_edit proposal."""

    valid: bool
    errors: tuple[str, ...] = ()
    proposed_mutations: tuple[dict[str, Any], ...] = ()
    source_cluster_id: str | None = None


@dataclass(frozen=True, slots=True)
class CitedSpan:
    """A caller-supplied span citation for curated topology edits.

    Mirrors the offset fields of core ``kogwistar.engine_core.span_models.Span``
    (``doc_id``, ``start_char``, exclusive ``end_char``, ``excerpt``,
    ``source_cluster_id``). ``start_char``/``end_char`` are optional hints:
    when the authoritative source slice agrees with the excerpt the offsets
    are accepted as-is (kg-doc-parser ``correct_and_validate_pointer``'s
    "valid range is authoritative" rule); otherwise resolution falls back to
    exact-then-fuzzy relocation (kg-doc-parser ``resolve_pointer``).
    """

    doc_id: str | None = None
    excerpt: str = ""
    start_char: int | None = None
    end_char: int | None = None
    source_cluster_id: str | None = None


@dataclass(frozen=True, slots=True)
class ResolvedSpan:
    """A span resolved against the authoritative source text.

    ``pointer_scope`` follows the kg-doc-parser ``SemanticNode`` split between
    ``total_content_pointers`` (content the node owns) and
    ``aggregate_content_pointers`` (structural evidence the node cites).
    Curated topic/claim citations are always ``aggregate``: the citing node
    owns its own description, never the cited page's leaf content.
    """

    node_id: str
    doc_id: str
    start_char: int
    end_char: int
    excerpt: str
    source_cluster_id: str | None
    pointer_scope: PointerScope
    repair_method: RepairMethod

    def to_payload(self) -> dict[str, Any]:
        """Return the span payload carried by an add_edge mutation."""
        return {
            "doc_id": self.doc_id,
            "start_char": self.start_char,
            "end_char": self.end_char,
            "excerpt": self.excerpt,
            "source_cluster_id": self.source_cluster_id,
            "pointer_scope": self.pointer_scope,
            "repair_method": self.repair_method,
        }


def _normalize_for_fuzzy_filter(text: str) -> str:
    return " ".join(text.split()).strip().lower()


def _resolve_cited_span(
    *,
    node_id: str,
    citation: CitedSpan,
    content: str,
    document_id: str | None,
    origin_start: int = 0,
) -> tuple[ResolvedSpan | None, str | None]:
    """Resolve one cited span; returns ``(resolved_span, error_code)``.

    Borrowed from kg-doc-parser ``workflow_ingest.page_index_tree.resolve_pointer``
    and ``workflow_ingest.semantics.correct_and_validate_pointer``:

    1. In-bounds caller offsets whose slice equals the excerpt are
       authoritative; the excerpt is rehydrated from the source slice.
    2. Otherwise exactly one exact occurrence in the content relocates it.
    3. Otherwise core ``find_best_fuzzy_span`` (threshold-gated internally)
       repairs a near miss; the canonical slice is rehydrated.
    4. Anything else fails closed with a deterministic error code.
    """
    excerpt = citation.excerpt.strip()
    if not excerpt:
        return None, f"span_excerpt_required:{node_id}"

    doc_id = citation.doc_id or document_id
    if not doc_id:
        return None, f"span_doc_id_required:{node_id}"

    offsets_out_of_bounds = False
    if citation.start_char is not None and citation.end_char is not None:
        start = citation.start_char
        end = citation.end_char
        if end == END_OF_SOURCE_SENTINEL:
            end = start + len(excerpt)
        if start < 0 or end <= start or end > len(content):
            offsets_out_of_bounds = True
        else:
            # Strict final gate mirroring kg-doc-parser
            # ``pointer_source_validation_error``: an in-bounds range whose
            # slice disagrees with the excerpt fails closed instead of being
            # silently rehydrated or relocated.
            if content[start:end] != excerpt:
                return None, f"span_excerpt_mismatch:{node_id}"
            return (
                ResolvedSpan(
                    node_id=node_id,
                    doc_id=doc_id,
                    start_char=start,
                    end_char=end,
                    excerpt=content[start:end],
                    source_cluster_id=citation.source_cluster_id,
                    pointer_scope="aggregate",
                    repair_method="authoritative",
                ),
                None,
            )

    occurrences = _count_exact_occurrences(content, excerpt)
    if occurrences == 1:
        start = content.index(excerpt)
        return (
            ResolvedSpan(
                node_id=node_id,
                doc_id=doc_id,
                start_char=start,
                end_char=start + len(excerpt),
                excerpt=content[start : start + len(excerpt)],
                source_cluster_id=citation.source_cluster_id,
                pointer_scope="aggregate",
                repair_method="exact",
            ),
            None,
        )
    if occurrences > 1:
        return None, f"span_ambiguous:{node_id}"

    content_norm = _normalize_for_fuzzy_filter(content)

    def _exclude_whole_content(candidate: str) -> bool:
        # Mirrors kg-doc-parser page_index_find_best_fuzzy_span: a candidate
        # equal to the whole normalized content is a trivial match, never a
        # repair.
        return _normalize_for_fuzzy_filter(candidate) != content_norm

    hit = find_best_fuzzy_span(
        content=content,
        excerpt=excerpt,
        origin_start=max(0, origin_start),
        candidate_filter=_exclude_whole_content,
    )
    if hit is not None and content[hit.start : hit.end].strip():
        # The fuzzy scan window can be wider than the excerpt; trim the
        # rehydrated slice back to its non-whitespace extent so the canonical
        # excerpt is what the citation carries.
        window = content[hit.start : hit.end]
        stripped = window.strip()
        start = hit.start + (len(window) - len(window.lstrip()))
        end = start + len(stripped)
        return (
            ResolvedSpan(
                node_id=node_id,
                doc_id=doc_id,
                start_char=start,
                end_char=end,
                excerpt=stripped,
                source_cluster_id=citation.source_cluster_id,
                pointer_scope="aggregate",
                repair_method="fuzzy",
            ),
            None,
        )

    if offsets_out_of_bounds:
        return None, f"span_offsets_out_of_bounds:{node_id}"
    return None, f"span_not_resolvable:{node_id}"


def _count_exact_occurrences(content: str, excerpt: str) -> int:
    count = 0
    start = content.find(excerpt)
    while start != -1:
        count += 1
        start = content.find(excerpt, start + 1)
    return count


def _document_group_id(
    workspace_id: str,
    source_cluster_id: str | None,
    document_id: str | None,
    page_node_ids: tuple[str, ...],
) -> str:
    if source_cluster_id is not None:
        key = stable_id("document_group", workspace_id, source_cluster_id)
    else:
        key = stable_id(
            "document_group",
            workspace_id,
            document_id or "",
            *page_node_ids,
        )
    return f"ws:{workspace_id}:node:document_group:{UUID(str(key))}"


def _document_group_edge_id(
    workspace_id: str,
    group_id: str,
    page_node_id: str,
) -> str:
    key = stable_id("document_group_member", workspace_id, group_id, page_node_id)
    return f"ws:{workspace_id}:edge:member_of_document:{UUID(str(key))}"


def _next_page_edge_id(workspace_id: str, source_node_id: str, target_node_id: str) -> str:
    key = stable_id("next_page_edge", workspace_id, source_node_id, target_node_id)
    return f"ws:{workspace_id}:edge:next_page:{UUID(str(key))}"


def _compacted_into_edge_id(
    workspace_id: str,
    source_node_id: str,
    target_node_id: str,
) -> str:
    """Return the frozen redirect-lineage edge id shared with Rust parity."""
    key = stable_id(
        "compaction_lineage",
        workspace_id,
        source_node_id,
        target_node_id,
    )
    return f"ws:{workspace_id}:edge:compacted_into:{UUID(str(key))}"


def _document_group_mutations(
    *,
    workspace_id: str,
    document_id: str,
    page_node_ids: tuple[str, ...],
    source_cluster_id: str | None,
) -> list[dict[str, Any]]:
    group_id = _document_group_id(
        workspace_id,
        source_cluster_id,
        document_id,
        page_node_ids,
    )
    mutations: list[dict[str, Any]] = [
        {
            "operation": "add_node",
            "node_class": "document_group",
            "node": {
                "node_id": group_id,
                "document_id": document_id,
                "source_cluster_id": source_cluster_id,
                "page_count": len(page_node_ids),
                "workspace_id": workspace_id,
            },
        }
    ]
    for page_node_id in page_node_ids:
        mutations.append(
            {
                "operation": "add_edge",
                "relation": "member_of_document",
                "source_id": page_node_id,
                "target_id": group_id,
                "source_role": "src",
                "target_role": "tgt",
                "edge_id": _document_group_edge_id(
                    workspace_id,
                    group_id,
                    page_node_id,
                ),
            }
        )
    mutations.append(
        {
            "operation": "document_group",
            "document_id": document_id,
            "group_id": group_id,
            "page_node_ids": page_node_ids,
            "source_cluster_id": source_cluster_id,
        }
    )
    return mutations


def _document_group_hyperedge_mutations(
    *,
    workspace_id: str,
    document_id: str,
    page_node_ids: tuple[str, ...],
    source_cluster_id: str | None,
    page_number_map: Mapping[str, int] | None = None,
) -> list[dict[str, Any]]:
    """Emit the append-only grouping mutations with one N-ary membership edge.

    The single ``member_of_document`` edge carries every page in
    ``source_ids`` (one target: the ``document_group`` node). A true
    multi-endpoint edge satisfies ``LensEdge.is_hyperedge`` on read
    (``workbench/semantic_lens.py``), so ``hypergraph_search`` surfaces the
    grouping as a hyperedge without any read-path rewrite.
    """
    group_id = _document_group_id(
        workspace_id,
        source_cluster_id,
        document_id,
        page_node_ids,
    )
    mutations: list[dict[str, Any]] = [
        {
            "operation": "add_node",
            "node_class": "document_group",
            "node": {
                "node_id": group_id,
                "document_id": document_id,
                "source_cluster_id": source_cluster_id,
                "page_count": len(page_node_ids),
                "workspace_id": workspace_id,
            },
        }
    ]
    mutations.append(
        {
            "operation": "add_edge",
            "relation": "member_of_document",
            "source_ids": list(page_node_ids),
            "target_id": group_id,
            "source_role": "src",
            "target_role": "tgt",
            "hyperedge": True,
        }
    )
    page_number_map = page_number_map or {}
    if page_number_map:
        ordered = sorted(page_node_ids, key=lambda n: page_number_map.get(n, 0))
        for idx in range(len(ordered) - 1):
            src = ordered[idx]
            tgt = ordered[idx + 1]
            mutations.append(
                {
                    "operation": "add_edge",
                    "relation": "next_page",
                    "source_id": src,
                    "target_id": tgt,
                    "source_role": "src",
                    "target_role": "tgt",
                    "edge_id": _next_page_edge_id(workspace_id, src, tgt),
                }
            )
    mutations.append(
        {
            "operation": "document_group",
            "document_id": document_id,
            "group_id": group_id,
            "page_node_ids": page_node_ids,
            "source_cluster_id": source_cluster_id,
        }
    )
    return mutations


class OntologyResolver:
    """Resolves and validates workspace ontology for document edits."""

    def __init__(self, package: OntologyPackage | None = None) -> None:
        self._package = package

    @property
    def package(self) -> OntologyPackage | None:
        """Return the loaded ontology package."""
        return self._package

    @classmethod
    def load_from_file(cls, path: Path | str | None = None) -> OntologyResolver:
        """Load the page-document-assembler ontology from its JSON file."""
        ontology_path = Path(path) if path is not None else _ONTOLOGY_PATH
        raw = json.loads(ontology_path.read_text(encoding="utf-8"))
        package = _parse_ontology_package(raw)
        if not package.verify_digest():
            raise ValueError("ontology package digest mismatch")
        return cls(package=package)

    def validate_edit(
        self,
        workspace_id: str,
        operation: str,
        document_id: str | None = None,
        page_node_ids: tuple[str, ...] = (),
        source_cluster_id: str | None = None,
        page_number_map: Mapping[str, int] | None = None,
        cited_spans: Mapping[str, CitedSpan] | None = None,
        source_texts: Mapping[str, str] | None = None,
        origin_starts: Mapping[str, int] | None = None,
        topic_node_id: str | None = None,
        topic: str | None = None,
        claim_node_id: str | None = None,
        claim_type: str | None = None,
        description: str | None = None,
        confidence: float | None = None,
        evidence_node_ids: tuple[str, ...] = (),
        target_node_id: str | None = None,
        replacement_node_id: str | None = None,
        reason: str | None = None,
    ) -> EditValidationResult:
        """Validate a document_edit proposal against the ontology.

        Returns an EditValidationResult. When valid, proposed_mutations
        contains graph mutations ready for ``propose``/``confirm``.

        Topology operations (``assert_topic_link``, ``assert_contradiction``,
        ``assert_supports``) additionally require ``topic_node_id`` or
        ``claim_node_id``, ``cited_spans`` citations, and ``source_texts``
        (node_id -> authoritative source text) for span resolution.
        """
        if self._package is None:
            return EditValidationResult(
                valid=False,
                errors=("no_workspace_ontology",),
            )

        errors: list[str] = []
        mutations: list[dict[str, Any]] = []

        topology_operations = {
            "assert_topic_link",
            "assert_contradiction",
            "assert_supports",
        }
        if operation not in {
            "mark_same_document",
            "link_next_page",
            "group_pages",
            "split_document",
            "recluster",
            "redirect_node",
            "tombstone_node",
            *topology_operations,
        }:
            errors.append(f"unknown_operation:{operation}")
            return EditValidationResult(valid=False, errors=tuple(errors))

        lifecycle_operations = {"redirect_node", "tombstone_node"}
        if operation not in topology_operations and operation not in lifecycle_operations and not page_node_ids:
            errors.append("empty_page_node_ids")
            return EditValidationResult(valid=False, errors=tuple(errors))

        # Validate each node against the source_document class shape
        source_doc_class = next(
            (c for c in self._package.classes if c.name == "source_document"),
            None,
        )
        if source_doc_class is not None:
            for node_id in page_node_ids:
                # In a real implementation, this would fetch the node from
                # the graph and validate its shape. Here we record the
                # intent so the caller can apply it through propose/confirm.
                pass

        if operation == "mark_same_document":
            if source_cluster_id is None:
                errors.append("source_cluster_id_required_for_same_document")
            elif document_id is None:
                errors.append("document_id_required_for_same_document")
            else:
                mutations.extend(
                    _document_group_mutations(
                        workspace_id=workspace_id,
                        document_id=document_id,
                        page_node_ids=page_node_ids,
                        source_cluster_id=source_cluster_id,
                    )
                )

        elif operation == "group_pages":
            if document_id is None:
                errors.append("document_id_required_for_group_pages")
            else:
                cardinality_error = self._edge_cardinality_error(
                    "member_of_document", len(page_node_ids), 1
                )
                if cardinality_error is not None:
                    errors.append(cardinality_error)
                else:
                    mutations.extend(
                        _document_group_hyperedge_mutations(
                            workspace_id=workspace_id,
                            document_id=document_id,
                            page_node_ids=page_node_ids,
                            source_cluster_id=source_cluster_id or document_id,
                            page_number_map=page_number_map,
                        )
                    )

        elif operation == "link_next_page":
            if len(page_node_ids) < 2:
                errors.append("next_page_requires_at_least_two_nodes")
            else:
                # page_number_map gives page_number per node_id; validate ordering
                page_number_map = page_number_map or {}
                ordered = sorted(page_node_ids, key=lambda n: page_number_map.get(n, 0))
                for idx in range(len(ordered) - 1):
                    src = ordered[idx]
                    tgt = ordered[idx + 1]
                    mutations.append(
                        {
                            "operation": "add_edge",
                            "relation": "next_page",
                            "source_id": src,
                            "target_id": tgt,
                            "source_role": "src",
                            "target_role": "tgt",
                            "edge_id": _next_page_edge_id(workspace_id, src, tgt),
                        }
                    )

        elif operation == "split_document":
            if not document_id:
                errors.append("document_id_required_for_split")
            else:
                mutations.extend(
                    _document_group_mutations(
                        workspace_id=workspace_id,
                        document_id=document_id,
                        page_node_ids=page_node_ids,
                        source_cluster_id=source_cluster_id,
                    )
                )

        elif operation == "recluster":
            if source_cluster_id is None:
                errors.append("source_cluster_id_required_for_recluster")
            elif document_id is None:
                errors.append("document_id_required_for_recluster")
            else:
                mutations.extend(
                    _document_group_mutations(
                        workspace_id=workspace_id,
                        document_id=document_id,
                        page_node_ids=page_node_ids,
                        source_cluster_id=source_cluster_id,
                    )
                )

        elif operation in topology_operations:
            errors, mutations = self._validate_topology_edit(
                workspace_id=workspace_id,
                operation=operation,
                document_id=document_id,
                source_cluster_id=source_cluster_id,
                cited_spans=cited_spans or {},
                source_texts=source_texts or {},
                origin_starts=origin_starts or {},
                topic_node_id=topic_node_id,
                topic=topic,
                claim_node_id=claim_node_id,
                claim_type=claim_type,
                description=description,
                confidence=confidence,
                evidence_node_ids=evidence_node_ids,
            )

        elif operation == "redirect_node":
            if not target_node_id:
                errors.append("target_node_id_required_for_redirect")
            if not replacement_node_id:
                errors.append("replacement_node_id_required_for_redirect")
            if target_node_id == replacement_node_id and target_node_id is not None:
                errors.append("replacement_node_id_must_differ")
            if not errors:
                mutations.append(
                    {
                        "operation": "add_edge",
                        "relation": "compacted_into",
                        "source_id": target_node_id,
                        "target_id": replacement_node_id,
                        "source_role": "src",
                        "target_role": "tgt",
                        "edge_id": _compacted_into_edge_id(
                            workspace_id,
                            target_node_id,
                            replacement_node_id,
                        ),
                    }
                )
                mutations.append(
                    {
                        "operation": "redirect_node",
                        "target_node_id": target_node_id,
                        "replacement_node_id": replacement_node_id,
                        "reason": reason,
                    }
                )

        elif operation == "tombstone_node":
            if not target_node_id:
                errors.append("target_node_id_required_for_tombstone")
            else:
                mutations.append(
                    {
                        "operation": "tombstone_node",
                        "target_node_id": target_node_id,
                        "reason": reason,
                    }
                )

        if errors:
            return EditValidationResult(valid=False, errors=tuple(errors))

        return EditValidationResult(
            valid=True,
            proposed_mutations=tuple(mutations),
            source_cluster_id=source_cluster_id,
        )

    def _validate_topology_edit(
        self,
        *,
        workspace_id: str,
        operation: str,
        document_id: str | None,
        source_cluster_id: str | None,
        cited_spans: Mapping[str, CitedSpan],
        source_texts: Mapping[str, str],
        origin_starts: Mapping[str, int],
        topic_node_id: str | None,
        topic: str | None,
        claim_node_id: str | None,
        claim_type: str | None,
        description: str | None,
        confidence: float | None,
        evidence_node_ids: tuple[str, ...],
    ) -> tuple[list[str], list[dict[str, Any]]]:
        """Validate a curated topology edit and emit span-grounded mutations.

        Mirrors the Python contract frozen by
        ``tests/unit/test_document_edit.py::TestTopologyOntologySpanResolution``.
        """
        errors: list[str] = []
        mutations: list[dict[str, Any]] = []

        if not cited_spans:
            errors.append("cited_spans_required")

        relation = {
            "assert_topic_link": "cites_span",
            "assert_contradiction": "contradicts",
            "assert_supports": "supports",
        }[operation]
        is_topic = operation == "assert_topic_link"

        if is_topic:
            if not topic_node_id:
                errors.append("topic_node_id_required_for_topic_link")
            if not topic:
                errors.append("topic_required_for_topic_link")
            if source_cluster_id is None:
                errors.append("source_cluster_id_required_for_topic_link")
        else:
            if not claim_node_id:
                errors.append(f"claim_node_id_required_for_{operation}")
            if source_cluster_id is None:
                errors.append("source_cluster_id_required_for_claim")
            if operation == "assert_contradiction" and len(cited_spans) < 2:
                errors.append("contradiction_requires_at_least_two_targets")
            if operation == "assert_supports" and len(cited_spans) < 1:
                errors.append("supports_requires_at_least_one_target")

        if errors:
            return errors, mutations

        # Validate the curated node against its ontology class shape.
        if is_topic:
            class_name = "topic_node"
            source_role = "topic_node"
            node: dict[str, Any] = {
                "node_id": topic_node_id,
                "topic": topic,
                "source_cluster_id": source_cluster_id,
                "workspace_id": workspace_id,
            }
            if description:
                node["description"] = description
        else:
            class_name = "analytic_claim"
            source_role = "analytic_claim"
            node = {
                "node_id": claim_node_id,
                "claim_type": claim_type
                or ("contradiction" if operation == "assert_contradiction" else "support"),
                "source_cluster_id": source_cluster_id,
                "workspace_id": workspace_id,
            }
            if description:
                node["description"] = description
            if confidence is not None:
                node["confidence"] = confidence
            if evidence_node_ids:
                node["evidence_node_ids"] = list(evidence_node_ids)

        class_descriptor = next(
            (c for c in self._package.classes if c.name == class_name), None
        )
        if class_descriptor is not None:
            for class_error in class_descriptor.validate_node(node):
                errors.append(f"{class_name} {class_error}")
        if errors:
            return errors, mutations

        node_mutation: dict[str, Any] = {
            "operation": "add_node",
            "node_class": class_name,
            "node": node,
        }
        mutations.append(node_mutation)

        for node_id, citation in cited_spans.items():
            content = source_texts.get(node_id)
            if content is None:
                errors.append(f"span_source_text_missing:{node_id}")
                continue
            resolved, span_error = _resolve_cited_span(
                node_id=node_id,
                citation=citation,
                content=content,
                document_id=document_id,
                origin_start=origin_starts.get(node_id, 0),
            )
            if resolved is None:
                assert span_error is not None
                errors.append(span_error)
                continue
            node_mutation.setdefault("spans", []).append(resolved.to_payload())
            shape_error = self._check_edge_shape(
                relation=relation, source_role=source_role, target_role="src"
            )
            if shape_error is not None:
                errors.append(shape_error)
                continue
            mutations.append(
                {
                    "operation": "add_edge",
                    "relation": relation,
                    "source_id": node["node_id"],
                    "target_id": node_id,
                    "source_role": source_role,
                    "target_role": "src",
                    "span": resolved.to_payload(),
                }
            )
        return errors, mutations

    def _check_edge_shape(
        self, *, relation: str, source_role: str, target_role: str
    ) -> str | None:
        """Return a deterministic error code when roles violate the edge shape."""
        shape = next(
            (e for e in self._package.edge_shapes if e.relation == relation), None
        )
        if shape is None:
            return f"edge_shape_missing:{relation}"
        if source_role not in shape.allowed_source_roles:
            return f"edge_shape_violation:{relation}:source_role"
        if target_role not in shape.allowed_target_roles:
            return f"edge_shape_violation:{relation}:target_role"
        return None


    def _edge_cardinality_error(
        self, relation: str, source_count: int, target_count: int
    ) -> str | None:
        """Return a deterministic error code when endpoint counts exceed bounds.

        Bounds come from the ontology package JSON
        (``max_source_endpoints`` / ``max_target_endpoints``); ``1`` is the
        binary-only default, ``0`` means unbounded. The error code is frozen
        cross-language with the Rust port (ADR
        ``doc/adr_cross_namespace_document_edit.md`` D5).
        """
        shape = next(
            (e for e in self._package.edge_shapes if e.relation == relation), None
        )
        if shape is None:
            return None
        for count, bound, side in (
            (source_count, shape.max_source_endpoints, "source"),
            (target_count, shape.max_target_endpoints, "target"),
        ):
            if bound > 0 and count > bound:
                return f"edge_cardinality_violation:{relation}:{side}"
        return None


def _parse_ontology_package(raw: Mapping[str, Any]) -> OntologyPackage:
    endpoint_raw = raw.get("endpoint_resolution")
    endpoint_resolution: OntologyEndpointResolution | None = None
    if isinstance(endpoint_raw, Mapping):
        endpoint_resolution = OntologyEndpointResolution(
            namespaces=tuple(
                str(name)
                for name in endpoint_raw.get(
                    "namespaces", ("source", "base_kg", "curated_kg")
                )
            ),
            write_namespace=str(endpoint_raw.get("write_namespace") or "curated_kg"),
        )
    classes = tuple(
        OntologyClassDescriptor(
            name=c["name"],
            description=c.get("description", ""),
            required_fields=tuple(c.get("required_fields", [])),
            optional_fields=tuple(c.get("optional_fields", [])),
        )
        for c in raw.get("classes", [])
    )
    relations = tuple(
        OntologyRelationDescriptor(
            name=r["name"],
            description=r.get("description", ""),
            source_role=r["source_role"],
            target_role=r["target_role"],
        )
        for r in raw.get("relations", [])
    )
    edge_shapes = tuple(
        OntologyEdgeShapeDescriptor(
            relation=e["relation"],
            allowed_source_roles=tuple(e.get("allowed_source_roles", [])),
            allowed_target_roles=tuple(e.get("allowed_target_roles", [])),
            max_source_endpoints=int(e.get("max_source_endpoints", 1)),
            max_target_endpoints=int(e.get("max_target_endpoints", 1)),
        )
        for e in raw.get("edge_shapes", [])
    )
    return OntologyPackage(
        version=int(raw.get("version", 1)),
        name=raw.get("name", ""),
        description=raw.get("description", ""),
        classes=classes,
        relations=relations,
        edge_shapes=edge_shapes,
        content_digest=str(raw.get("content_digest", "")),
        endpoint_resolution=endpoint_resolution,
    )
