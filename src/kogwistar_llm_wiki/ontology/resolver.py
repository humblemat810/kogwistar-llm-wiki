"""Workspace-scoped ontology resolution and document edit validation.

This module resolves the page-document-assembler ontology for a workspace
and validates ``document_edit`` proposals before they reach the mutation path.

It mirrors the kogwistar core ontology contract
(:mod:`kogwistar.ogwistar.ontology.models`) without modifying core: all
ontology definitions live here in the llm-wiki app layer so the package can
be vendored into a separate repo later with no API breakage.
"""

from __future__ import annotations

import hashlib
import json
import logging
from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path
from typing import Any

logger = logging.getLogger(__name__)

_ONTOLOGY_PATH = Path(__file__).with_name("page_document_assembler.json")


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

    def verify_digest(self) -> bool:
        payload = {
            "version": self.version,
            "name": self.name,
            "classes": [
                {"name": c.name, "required_fields": c.required_fields}
                for c in self.classes
            ],
            "relations": [
                {
                    "name": r.name,
                    "source_role": r.source_role,
                    "target_role": r.target_role,
                }
                for r in self.relations
            ],
            "edge_shapes": [
                {
                    "relation": e.relation,
                    "allowed_source_roles": e.allowed_source_roles,
                    "allowed_target_roles": e.allowed_target_roles,
                }
                for e in self.edge_shapes
            ],
        }
        expected = hashlib.sha256(
            json.dumps(payload, sort_keys=True).encode("utf-8")
        ).hexdigest()
        return expected == self.content_digest


@dataclass(frozen=True, slots=True)
class EditValidationResult:
    """Outcome of validating a document_edit proposal."""

    valid: bool
    errors: tuple[str, ...] = ()
    proposed_mutations: tuple[dict[str, Any], ...] = ()
    source_cluster_id: str | None = None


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
        target_spans: Mapping[str, tuple[int, int]] | None = None,
    ) -> EditValidationResult:
        """Validate a document_edit proposal against the ontology.

        Returns an EditValidationResult. When valid, proposed_mutations
        contains graph mutations ready for ``propose``/``confirm``.
        """
        if self._package is None:
            return EditValidationResult(
                valid=False,
                errors=("no_workspace_ontology",),
            )

        errors: list[str] = []
        mutations: list[dict[str, Any]] = []

        if operation not in {
            "mark_same_document",
            "link_next_page",
            "split_document",
            "recluster",
        }:
            errors.append(f"unknown_operation:{operation}")
            return EditValidationResult(valid=False, errors=tuple(errors))

        if not page_node_ids:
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
            else:
                mutations.append(
                    {
                        "operation": "set_source_cluster_id",
                        "document_id": document_id,
                        "page_node_ids": page_node_ids,
                        "source_cluster_id": source_cluster_id,
                    }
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
                        }
                    )

        elif operation == "split_document":
            if not document_id:
                errors.append("document_id_required_for_split")
            else:
                mutations.append(
                    {
                        "operation": "clear_source_cluster_id",
                        "document_id": document_id,
                        "page_node_ids": page_node_ids,
                    }
                )

        elif operation == "recluster":
            if source_cluster_id is None:
                errors.append("source_cluster_id_required_for_recluster")
            else:
                mutations.append(
                    {
                        "operation": "set_source_cluster_id",
                        "document_id": document_id,
                        "page_node_ids": page_node_ids,
                        "source_cluster_id": source_cluster_id,
                    }
                )

        if errors:
            return EditValidationResult(valid=False, errors=tuple(errors))

        return EditValidationResult(
            valid=True,
            proposed_mutations=tuple(mutations),
            source_cluster_id=source_cluster_id,
        )


def _parse_ontology_package(raw: Mapping[str, Any]) -> OntologyPackage:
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
    )
