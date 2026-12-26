"""Apply validated document_edit mutations through Kogwistar maintenance."""

from __future__ import annotations

from typing import TYPE_CHECKING, Any, Mapping
from uuid import UUID

from kogwistar.id_provider import stable_id
from kogwistar.json_types import JsonObject

from ..maintenance.maintenance_patch_apply import apply_maintenance_patch_for_scope
from ..maintenance.maintenance_patches import (
    MaintenanceIntent,
    MaintenanceOperationKind,
    MaintenancePatch,
    MaintenancePatchOperation,
    MaintenanceProvenance,
)
from ..models import NamespaceEngines

if TYPE_CHECKING:
    from .document_edit_tools import DocumentEditProposal


def apply_document_edit(
    engines: NamespaceEngines,
    proposal: "DocumentEditProposal",
) -> JsonObject:
    """Apply one validated proposal through the canonical write subsystem.

    The ontology resolver is the validation boundary; this function is the
    application boundary.  It never mutates raw page nodes and instead models
    document grouping as an append-only ``document_group`` node plus
    ``member_of_document`` edges.
    """
    if not proposal.validation.valid:
        return {
            "applied": False,
            "apply_errors": list(proposal.validation.errors),
        }
    if proposal.document_id is None:
        return {
            "applied": False,
            "apply_errors": ["document_id_required_for_apply"],
        }

    operations: list[MaintenancePatchOperation] = []
    for index, mutation in enumerate(proposal.validation.proposed_mutations):
        operation = mutation.get("operation")
        if operation == "add_node":
            operations.append(_node_operation(proposal, mutation))
        elif operation == "add_edge":
            operations.append(_edge_operation(proposal, index, mutation))

    if not operations:
        return {
            "applied": False,
            "apply_errors": ["no_applicable_mutations"],
        }

    patch = MaintenancePatch(
        patch_id=_patch_id(proposal),
        intent=MaintenanceIntent.DERIVE_ENTITY,
        scope={"workspace_id": proposal.workspace_id},
        rationale=proposal.operation,
        operations=operations,
    )
    result = apply_maintenance_patch_for_scope(
        engines,
        patch,
        namespace_prefix=f"ws:{proposal.workspace_id}:",
    )
    return {
        "applied": result.status.value == "applied",
        "patch_id": patch.patch_id,
        "status": result.status.value,
        "applied_count": result.applied_count,
        "skipped_count": result.skipped_count,
        "failed_count": result.failed_count,
        "validation": result.validation.model_dump(mode="json"),
        "operation_results": [
            item.model_dump(mode="json") for item in result.operation_results
        ],
        "artifact_id": result.artifact_id,
    }


def _patch_id(proposal: "DocumentEditProposal") -> str:
    key = stable_id(
        "document_edit_patch",
        proposal.workspace_id,
        proposal.digest,
    )
    return f"ws:{proposal.workspace_id}:node:maintenance_patch:{UUID(str(key))}"


def _edge_id(proposal: "DocumentEditProposal", index: int, mutation: Mapping[str, Any]) -> str:
    supplied = mutation.get("edge_id")
    if supplied:
        return str(supplied)
    key = stable_id(
        "document_edit_edge",
        proposal.workspace_id,
        proposal.digest,
        str(index),
        str(mutation.get("relation") or ""),
        str(mutation.get("source_id") or ""),
        str(mutation.get("target_id") or ""),
    )
    return f"ws:{proposal.workspace_id}:edge:{mutation.get('relation') or 'related'}:{UUID(str(key))}"


def _provenance(proposal: "DocumentEditProposal", mutation: Mapping[str, Any]) -> MaintenanceProvenance:
    span = mutation.get("span")
    pointers: list[dict[str, str | int | float | bool | None]] = []
    if isinstance(span, Mapping):
        pointers.append(
            {
                "doc_id": span.get("doc_id"),
                "start_char": span.get("start_char"),
                "end_char": span.get("end_char"),
                "excerpt": span.get("excerpt"),
                "source_cluster_id": span.get("source_cluster_id"),
            }
        )
    return MaintenanceProvenance(
        source_document_id=proposal.document_id,
        source_pointers=pointers,
        maintenance_run_id=f"document_edit:{proposal.digest}",
        confidence=1.0,
    )


def _node_operation(
    proposal: "DocumentEditProposal",
    mutation: Mapping[str, Any],
) -> MaintenancePatchOperation:
    node = mutation.get("node")
    if not isinstance(node, Mapping):
        raise ValueError("add_node mutation requires a node mapping")
    node_class = str(mutation.get("node_class") or "entity")
    node_id = str(node.get("node_id") or "")
    label = str(
        node.get("topic")
        or node.get("claim_type")
        or node.get("source_cluster_id")
        or node_id
    )
    properties: dict[str, str | int | float | bool | None] = {}
    for key, value in node.items():
        if key == "node_id" or isinstance(value, str | int | float | bool | None):
            properties[key] = value
        elif isinstance(value, list):
            properties[key] = ",".join(str(item) for item in value)
    description = node.get("description")
    return MaintenancePatchOperation(
        operation_id=f"add_node:{node_id}",
        kind=MaintenanceOperationKind.ADD_NODE,
        node_id=node_id,
        label=label,
        node_type=node_class,
        properties=properties,
        provenance=_provenance(proposal, mutation),
        reason=str(description) if description is not None else None,
    )


def _edge_operation(
    proposal: "DocumentEditProposal",
    index: int,
    mutation: Mapping[str, Any],
) -> MaintenancePatchOperation:
    return MaintenancePatchOperation(
        operation_id=f"add_edge:{index}:{mutation.get('relation')}:{mutation.get('source_id')}:{mutation.get('target_id')}",
        kind=MaintenanceOperationKind.ADD_EDGE,
        edge_id=_edge_id(proposal, index, mutation),
        from_node_id=str(mutation.get("source_id") or ""),
        to_node_id=str(mutation.get("target_id") or ""),
        relation=str(mutation.get("relation") or ""),
        provenance=_provenance(proposal, mutation),
    )
