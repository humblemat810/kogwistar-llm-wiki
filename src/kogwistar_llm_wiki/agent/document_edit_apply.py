"""Apply validated document_edit mutations through Kogwistar maintenance.

Endpoint resolution spans the graph spaces declared by the active ontology
package (``endpoint_resolution.namespaces``); writes stay in the curated
namespace per the append-only grouping design. See
``doc/adr_cross_namespace_document_edit.md`` (D1/D3). The Rust port mirrors
the resolution helper in
``rust/crates/kogwistar-llm-wiki-port/src/document_edit.rs``.
"""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass, field
from typing import TYPE_CHECKING, Any, Mapping
from uuid import UUID

from kogwistar.id_provider import stable_id
from kogwistar.json_types import JsonObject

from ..configuration.workspace import WorkspaceNamespaces
from ..maintenance.maintenance_patch_apply import (
    _read_active_ids,
    apply_maintenance_patch_for_scope,
)
from ..maintenance.maintenance_patches import (
    MaintenanceIntent,
    MaintenanceOperationKind,
    MaintenancePatch,
    MaintenancePatchOperation,
    MaintenanceProvenance,
)
from ..models import NamespaceEngines
from ..utils import _temporary_namespace

if TYPE_CHECKING:
    from .document_edit_tools import DocumentEditProposal


# Default resolution spaces mirroring the ontology package JSON default
# (ADR D5). Unknown space names are skipped deterministically.
DEFAULT_ENDPOINT_NAMESPACES: tuple[str, ...] = ("source", "base_kg", "curated_kg")

# The write space for document_edit grouping mutations. Mirrors the
# ontology package ``endpoint_resolution.write_namespace`` default and the
# curated-space write of ``apply_maintenance_patch_for_scope``. Nodes and
# edges created through this path stamp it as ``graph_space`` metadata so
# space-scoped readers (semantic lens, hypergraph_search, workbench
# queries) surface them like promotion-path artifacts.
DOCUMENT_EDIT_WRITE_NAMESPACE: str = "curated_kg"


@dataclass(frozen=True, slots=True)
class DocumentEditEndpointResolution:
    """Outcome of cross-namespace endpoint resolution (ADR D1).

    ``active_node_ids`` is the read-only union of active node ids across the
    resolved namespaces; ``owner_namespaces`` maps each id to the first
    namespace (in declaration order) that contains it; ``missing_node_ids``
    lists requested ids that resolved nowhere.
    ``resolved_namespaces`` lists the engine namespace strings actually
    searched (after RBAC filtering), so the patch applier can prove ACL
    visibility in exactly those spaces without re-deriving the mapping.
    """

    active_node_ids: set[str] = field(default_factory=set)
    owner_namespaces: dict[str, str] = field(default_factory=dict)
    missing_node_ids: tuple[str, ...] = ()
    resolved_namespaces: tuple[str, ...] = ()


def resolve_document_edit_endpoints(
    engines: NamespaceEngines,
    workspace_id: str,
    node_ids: Sequence[str],
    *,
    namespaces: Sequence[str] = DEFAULT_ENDPOINT_NAMESPACES,
    authorized_namespaces: Sequence[str] | None = None,
) -> DocumentEditEndpointResolution:
    """Resolve endpoint ids across the ontology-declared graph spaces.

    Mirrored by the Rust port ``resolve_endpoints``. Read-only: opens each
    namespace on ``engines.kg`` and collects active node ids. When
    ``authorized_namespaces`` is given (RBAC filter from the 0.7.16 identity
    layer), only the intersection is resolved; resolution never widens write
    scope.
    """
    namespaces_tuple = tuple(namespaces)
    allowed = (
        set(namespaces_tuple)
        if authorized_namespaces is None
        else set(namespaces_tuple) & {str(name) for name in authorized_namespaces}
    )
    ns = WorkspaceNamespaces(workspace_id)
    space_by_name: dict[str, str] = {
        "source": ns.source_space,
        "base_kg": ns.base_kg_space,
        "curated_kg": ns.curated_kg_space,
    }
    union: set[str] = set()
    owners: dict[str, str] = {}
    searched_spaces: list[str] = []
    for name in namespaces_tuple:
        if name not in allowed:
            continue
        space = space_by_name.get(name)
        if space is None:
            continue
        if space not in searched_spaces:
            searched_spaces.append(space)
        with _temporary_namespace(engines.kg, space):
            active = _read_active_ids(engines.kg, "node")
        for node_id in active:
            if node_id not in union:
                owners[node_id] = name
            union.add(node_id)
        unresolved = tuple(node_id for node_id in node_ids if node_id not in union)
        if unresolved:
            with _temporary_namespace(engines.kg, space):
                direct = _read_active_ids(engines.kg, "node", ids=unresolved)
            for node_id in direct:
                if node_id not in union:
                    owners[node_id] = name
                    union.add(node_id)
    missing = tuple(node_id for node_id in node_ids if node_id not in union)
    return DocumentEditEndpointResolution(
        active_node_ids=union,
        owner_namespaces=owners,
        missing_node_ids=missing,
        resolved_namespaces=tuple(searched_spaces),
    )


def apply_document_edit(
    engines: NamespaceEngines,
    proposal: "DocumentEditProposal",
    *,
    endpoint_namespaces: Sequence[str] | None = None,
) -> JsonObject:
    """Apply one validated proposal through the canonical write subsystem.

    The ontology resolver is the validation boundary; this function is the
    application boundary.  It never mutates raw page nodes and instead models
    document grouping as an append-only ``document_group`` node plus
    ``member_of_document`` edges. Endpoints resolve across the ontology's
    ``endpoint_resolution.namespaces`` (default source/base_kg/curated) so
    pending ``maintenance_first`` pages are valid endpoints (ADR D1); the
    write itself stays in ``curated_kg``.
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
        elif operation == "redirect_node":
            operations.append(_redirect_operation(proposal, mutation))
        elif operation == "tombstone_node":
            operations.append(_tombstone_operation(proposal, mutation))

    if not operations:
        return {
            "applied": False,
            "apply_errors": ["no_applicable_mutations"],
        }

    # Endpoint diagnostics exclude nodes the same patch creates (the
    # document_group node) and deduplicate ids in first-reference order.
    created_node_ids = {
        operation.node_id
        for operation in operations
        if operation.kind == MaintenanceOperationKind.ADD_NODE and operation.node_id
    }
    referenced_ids: list[str] = []
    seen_referenced: set[str] = set()
    for operation in operations:
        for endpoint_id in (*operation.edge_source_ids, *operation.edge_target_ids):
            if endpoint_id in created_node_ids or endpoint_id in seen_referenced:
                continue
            seen_referenced.add(endpoint_id)
            referenced_ids.append(endpoint_id)
    endpoint_resolution = resolve_document_edit_endpoints(
        engines,
        proposal.workspace_id,
        referenced_ids,
        namespaces=endpoint_namespaces or DEFAULT_ENDPOINT_NAMESPACES,
    )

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
        active_node_ids=endpoint_resolution.active_node_ids,
        endpoint_namespaces=endpoint_resolution.resolved_namespaces,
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
        "endpoint_resolution": {
            "missing_node_ids": list(endpoint_resolution.missing_node_ids),
        },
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
    source_part = mutation.get("source_id")
    if not source_part:
        raw_sources = mutation.get("source_ids")
        if isinstance(raw_sources, list | tuple) and raw_sources:
            source_part = "+".join(sorted(str(value) for value in raw_sources))
    key = stable_id(
        "document_edit_edge",
        proposal.workspace_id,
        proposal.digest,
        str(index),
        str(mutation.get("relation") or ""),
        str(source_part or ""),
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
    raw_spans = mutation.get("spans")
    if isinstance(raw_spans, list | tuple):
        for item in raw_spans:
            if not isinstance(item, Mapping):
                continue
            pointers.append(
                {
                    "doc_id": item.get("doc_id"),
                    "start_char": item.get("start_char"),
                    "end_char": item.get("end_char"),
                    "excerpt": item.get("excerpt"),
                    "source_cluster_id": item.get("source_cluster_id"),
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
    properties.setdefault("graph_space", DOCUMENT_EDIT_WRITE_NAMESPACE)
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
    raw_sources = mutation.get("source_ids")
    from_ids: list[str] = []
    if isinstance(raw_sources, list | tuple) and raw_sources:
        from_ids = [str(value) for value in raw_sources]
    return MaintenancePatchOperation(
        operation_id=(
            f"add_edge:{index}:{mutation.get('relation')}:"
            f"{'+'.join(from_ids) if from_ids else mutation.get('source_id')}:"
            f"{mutation.get('target_id')}"
        ),
        kind=MaintenanceOperationKind.ADD_EDGE,
        edge_id=_edge_id(proposal, index, mutation),
        from_node_id=None if from_ids else str(mutation.get("source_id") or ""),
        from_node_ids=from_ids,
        to_node_id=str(mutation.get("target_id") or ""),
        relation=str(mutation.get("relation") or ""),
        properties={"graph_space": DOCUMENT_EDIT_WRITE_NAMESPACE},
        provenance=_provenance(proposal, mutation),
    )


def _redirect_operation(
    proposal: "DocumentEditProposal",
    mutation: Mapping[str, Any],
) -> MaintenancePatchOperation:
    target_id = str(mutation.get("target_node_id") or "")
    replacement_id = str(mutation.get("replacement_node_id") or "")
    if not target_id or not replacement_id:
        raise ValueError("redirect_node mutation requires target and replacement node ids")
    return MaintenancePatchOperation(
        operation_id=f"redirect_node:{target_id}:{replacement_id}",
        kind=MaintenanceOperationKind.REDIRECT_NODE,
        target_id=target_id,
        node_id=replacement_id,
        reason=str(mutation.get("reason") or proposal.reason or proposal.operation),
        provenance=_provenance(proposal, mutation),
    )


def _tombstone_operation(
    proposal: "DocumentEditProposal",
    mutation: Mapping[str, Any],
) -> MaintenancePatchOperation:
    target_id = str(mutation.get("target_node_id") or "")
    if not target_id:
        raise ValueError("tombstone_node mutation requires target_node_id")
    return MaintenancePatchOperation(
        operation_id=f"tombstone_node:{target_id}",
        kind=MaintenanceOperationKind.TOMBSTONE_NODE,
        target_id=target_id,
        reason=str(mutation.get("reason") or proposal.reason or proposal.operation),
        provenance=_provenance(proposal, mutation),
    )
