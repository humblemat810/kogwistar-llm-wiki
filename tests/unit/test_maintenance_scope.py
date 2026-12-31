from __future__ import annotations

from kogwistar.engine_core.models import Grounding, Node, Span

from kogwistar_llm_wiki.configuration.workspace import WorkspaceNamespaces
from kogwistar_llm_wiki.maintenance.maintenance_patch_apply import (
    apply_maintenance_patch_for_scope,
)
from kogwistar_llm_wiki.maintenance.maintenance_patches import (
    MaintenanceIntent,
    MaintenanceOperationKind,
    MaintenancePatch,
    MaintenancePatchOperation,
    MaintenanceProvenance,
    MaintenanceScope,
)
from kogwistar_llm_wiki.utils import _temporary_namespace


def _provenance(doc_id: str = "conversation:demo:message:1") -> MaintenanceProvenance:
    return MaintenanceProvenance(
        source_document_id=doc_id,
        source_pointers=[{"doc_id": doc_id, "start_char": 0, "end_char": 8}],
        maintenance_run_id="run-scope",
        confidence=0.88,
    )


def test_workspace_patch_cannot_reach_raw_source_namespace(pipeline) -> None:
    workspace_id = "scope-raw-source"
    ns = WorkspaceNamespaces(workspace_id)
    raw_node = Node(
        id="source-revision:immutable",
        label="Source snapshot",
        type="entity",
        summary="Exact source content",
        doc_id="source-doc",
        mentions=[Grounding(spans=[Span.from_dummy_for_conversation("source-revision:immutable")])],
        metadata={
            "workspace_id": workspace_id,
            "graph_space": "source",
            "artifact_kind": "source_revision",
            "source_raw_text": "Do not rewrite this snapshot.",
        },
    )
    with _temporary_namespace(pipeline.engines.kg, ns.source_space):
        pipeline.engines.kg.write.add_node(raw_node)

    patch = MaintenancePatch(
        patch_id="patch-cross-space-raw-source",
        intent=MaintenanceIntent.CORRECT_FACT,
        scope=MaintenanceScope(workspace_id=workspace_id),
        operations=[
            MaintenancePatchOperation(
                operation_id="op-tombstone-source",
                kind=MaintenanceOperationKind.TOMBSTONE_NODE,
                target_id=raw_node.id,
                reason="incorrectly guessed source typo",
                provenance=_provenance("source-doc"),
            )
        ],
    )

    result = apply_maintenance_patch_for_scope(pipeline.engines, patch)

    assert result.status == "rejected"
    assert any(issue.code == "raw_fact_mutation_forbidden" for issue in result.validation.issues)
    with _temporary_namespace(pipeline.engines.kg, ns.source_space):
        persisted = pipeline.engines.kg.read.get_nodes(ids=[raw_node.id], resolve_mode="include_tombstones")
    assert len(persisted) == 1
    assert persisted[0].metadata.get("lifecycle_status") == "active"


def test_conversation_scoped_patch_does_not_leak_to_workspace_kg(pipeline) -> None:
    workspace_id = "scope-isolation"
    conversation_id = "conversation:scope-isolation:lane-1"
    ns = WorkspaceNamespaces(workspace_id)
    patch = MaintenancePatch(
        patch_id="patch-conversation-temp",
        intent=MaintenanceIntent.DERIVE_ENTITY,
        scope=MaintenanceScope(
            workspace_id=workspace_id,
            scope_kind="conversation",
            conversation_id=conversation_id,
        ),
        operations=[
            MaintenancePatchOperation(
                operation_id="op-temp-fact",
                kind=MaintenanceOperationKind.ADD_NODE,
                node_id="ws:scope-isolation:conversation:node:temp-fact",
                label="Temporary fact",
                properties={"review_status": "candidate"},
                provenance=_provenance(),
            )
        ],
    )

    result = apply_maintenance_patch_for_scope(
        pipeline.engines,
        patch,
        namespace_prefix="ws:scope-isolation:",
    )

    assert result.status == "applied"
    with _temporary_namespace(pipeline.engines.conversation, ns.conv_bg):
        conversation_nodes = pipeline.engines.conversation.read.get_nodes(
            ids=["ws:scope-isolation:conversation:node:temp-fact"],
        )
    with _temporary_namespace(pipeline.engines.kg, ns.curated_kg_space):
        workspace_nodes = pipeline.engines.kg.read.get_nodes(
            ids=["ws:scope-isolation:conversation:node:temp-fact"],
        )

    assert len(conversation_nodes) == 1
    assert conversation_nodes[0].metadata.get("scope_kind") == "conversation"
    assert conversation_nodes[0].metadata.get("conversation_id") == conversation_id
    assert workspace_nodes == []


def test_conversation_promotion_patch_adds_separate_workspace_fact_with_provenance(pipeline) -> None:
    workspace_id = "scope-promotion"
    conversation_id = "conversation:scope-promotion:lane-1"
    ns = WorkspaceNamespaces(workspace_id)
    promote = MaintenancePatch(
        patch_id="patch-promote-conversation-fact",
        intent=MaintenanceIntent.PROMOTE_CANDIDATE,
        scope=MaintenanceScope(workspace_id=workspace_id),
        operations=[
            MaintenancePatchOperation(
                operation_id="op-promoted-fact",
                kind=MaintenanceOperationKind.ADD_NODE,
                node_id="ws:scope-promotion:kg:node:promoted-fact",
                label="Promoted fact",
                properties={
                    "promotion_target_scope": "workspace",
                    "promoted_from_scope": "conversation",
                    "source_conversation_id": conversation_id,
                },
                provenance=_provenance("conversation:scope-promotion:message:1"),
            )
        ],
    )

    result = apply_maintenance_patch_for_scope(
        pipeline.engines,
        promote,
        namespace_prefix="ws:scope-promotion:",
    )

    assert result.status == "applied"
    with _temporary_namespace(pipeline.engines.kg, ns.curated_kg_space):
        promoted_nodes = pipeline.engines.kg.read.get_nodes(
            ids=["ws:scope-promotion:kg:node:promoted-fact"],
        )
    with _temporary_namespace(pipeline.engines.conversation, ns.conv_bg):
        conversation_nodes = pipeline.engines.conversation.read.get_nodes(
            ids=["ws:scope-promotion:kg:node:promoted-fact"],
        )

    assert len(promoted_nodes) == 1
    promoted_metadata = promoted_nodes[0].metadata
    assert promoted_metadata.get("scope_kind") == "workspace"
    assert promoted_metadata.get("promoted_from_scope") == "conversation"
    assert promoted_metadata.get("source_conversation_id") == conversation_id
    assert conversation_nodes == []


def test_thread_scoped_patch_rejects_a_node_from_another_conversation(pipeline) -> None:
    workspace_id = "scope-thread-guard"
    conversation_id = "conversation:scope-thread-guard:one"
    source_patch = MaintenancePatch(
        patch_id="patch-conversation-source",
        intent=MaintenanceIntent.DERIVE_ENTITY,
        scope=MaintenanceScope(
            workspace_id=workspace_id,
            scope_kind="conversation",
            conversation_id=conversation_id,
        ),
        operations=[MaintenancePatchOperation(
            operation_id="op-add",
            kind=MaintenanceOperationKind.ADD_NODE,
            node_id="conversation:node:one",
            label="Conversation one node",
            provenance=_provenance(),
        )],
    )
    assert apply_maintenance_patch_for_scope(pipeline.engines, source_patch).status == "applied"
    thread_patch = MaintenancePatch(
        patch_id="patch-thread-cross-scope",
        intent=MaintenanceIntent.CORRECT_FACT,
        scope=MaintenanceScope(
            workspace_id=workspace_id,
            scope_kind="thread",
            thread_id="thread:scope-thread-guard:one",
        ),
        operations=[MaintenancePatchOperation(
            operation_id="op-tombstone",
            kind=MaintenanceOperationKind.TOMBSTONE_NODE,
            target_id="conversation:node:one",
            reason="must not cross logical scope",
            provenance=_provenance(),
        )],
    )
    result = apply_maintenance_patch_for_scope(pipeline.engines, thread_patch)
    assert result.status == "rejected"
    assert any(issue.code == "scope_entity_mismatch" for issue in result.validation.issues)


def test_thread_scoped_patch_can_mutate_its_own_thread_entity(pipeline) -> None:
    workspace_id = "scope-thread-own"
    thread_id = "thread:scope-thread-own:one"
    create = MaintenancePatch(
        patch_id="patch-thread-own-create",
        intent=MaintenanceIntent.DERIVE_ENTITY,
        scope=MaintenanceScope(workspace_id=workspace_id, scope_kind="thread", thread_id=thread_id),
        operations=[MaintenancePatchOperation(
            operation_id="op-add-thread-node",
            kind=MaintenanceOperationKind.ADD_NODE,
            node_id="thread:node:own",
            label="Thread-owned node",
            provenance=_provenance(),
        )],
    )
    assert apply_maintenance_patch_for_scope(pipeline.engines, create).status == "applied"
    tombstone = MaintenancePatch(
        patch_id="patch-thread-own-tombstone",
        intent=MaintenanceIntent.CORRECT_FACT,
        scope=MaintenanceScope(workspace_id=workspace_id, scope_kind="thread", thread_id=thread_id),
        operations=[MaintenancePatchOperation(
            operation_id="op-tombstone-thread-node",
            kind=MaintenanceOperationKind.TOMBSTONE_NODE,
            target_id="thread:node:own",
            reason="thread-local correction",
            provenance=_provenance(),
        )],
    )
    assert apply_maintenance_patch_for_scope(pipeline.engines, tombstone).status == "applied"


def _write_source_page(engine, namespace: WorkspaceNamespaces, node_id: str) -> None:
    node = Node(
        id=node_id,
        label="Raw page",
        type="entity",
        summary="A raw ingested page awaiting curation",
        doc_id=f"doc::{node_id}",
        mentions=[Grounding(spans=[Span.from_dummy_for_conversation(node_id)])],
        metadata={
            "workspace_id": namespace.workspace_id,
            "graph_space": "source",
        },
    )
    with _temporary_namespace(engine, namespace.source_space):
        engine.write.add_node(node)


def test_workspace_patch_resolves_source_space_endpoints_by_default(pipeline) -> None:
    """Regression: workspace patches may reference source-space page endpoints.

    Namespace-scoped reads isolate graph spaces strictly, so a workspace-scoped
    patch whose ADD_EDGE endpoints live in ``source`` must still resolve them
    through the declared endpoint spaces (proof-only widening); the edge is
    written into ``curated_kg`` like any workspace patch.
    """
    workspace_id = "scope-endpoint-widening"
    ns = WorkspaceNamespaces(workspace_id)
    _write_source_page(pipeline.engines.kg, ns, "source-page-one")
    _write_source_page(pipeline.engines.kg, ns, "source-page-two")

    patch = MaintenancePatch(
        patch_id="patch-cross-space-grouping",
        intent=MaintenanceIntent.DERIVE_ENTITY,
        scope=MaintenanceScope(workspace_id=workspace_id),
        operations=[MaintenancePatchOperation(
            operation_id="op-group-pages",
            kind=MaintenanceOperationKind.ADD_EDGE,
            edge_id="edge::group::one",
            relation="member_of_document",
            label="page belongs to document",
            from_node_id="source-page-one",
            to_node_id="source-page-two",
            provenance=_provenance("doc::group"),
        )],
    )

    result = apply_maintenance_patch_for_scope(pipeline.engines, patch)

    assert result.status == "applied"
    with _temporary_namespace(pipeline.engines.kg, ns.curated_kg_space):
        persisted_edges = pipeline.engines.kg.read.get_edges(ids=["edge::group::one"])
    assert len(persisted_edges) == 1
    assert sorted(persisted_edges[0].source_ids) == ["source-page-one"]
    assert sorted(persisted_edges[0].target_ids) == ["source-page-two"]


def test_conversation_scoped_patch_does_not_widen_endpoint_visibility(pipeline) -> None:
    """Conversation scopes stay ambient-only: no source-space endpoint widening."""
    workspace_id = "scope-endpoint-conversation"
    ns = WorkspaceNamespaces(workspace_id)
    _write_source_page(pipeline.engines.kg, ns, "source-page-conv")

    patch = MaintenancePatch(
        patch_id="patch-conversation-cross-space",
        intent=MaintenanceIntent.DERIVE_ENTITY,
        scope=MaintenanceScope(
            workspace_id=workspace_id,
            scope_kind="conversation",
            conversation_id="conversation:scope-endpoint-conversation:lane-1",
        ),
        operations=[MaintenancePatchOperation(
            operation_id="op-group-conv",
            kind=MaintenanceOperationKind.ADD_EDGE,
            edge_id="edge::group::conv",
            relation="member_of_document",
            label="page belongs to document",
            from_node_id="source-page-conv",
            to_node_id="source-page-conv",
            provenance=_provenance(),
        )],
    )

    result = apply_maintenance_patch_for_scope(
        pipeline.engines,
        patch,
        namespace_prefix=f"ws:{workspace_id}:",
    )

    assert result.status == "rejected"
    assert any(issue.code == "missing_edge_endpoint" for issue in result.validation.issues)


def test_workspace_patch_unresolvable_endpoint_fails_closed(pipeline) -> None:
    """Ids that resolve in no declared namespace stay invisible and fail closed."""
    workspace_id = "scope-endpoint-fail-closed"

    patch = MaintenancePatch(
        patch_id="patch-endpoint-nowhere",
        intent=MaintenanceIntent.DERIVE_ENTITY,
        scope=MaintenanceScope(workspace_id=workspace_id),
        operations=[MaintenancePatchOperation(
            operation_id="op-group-nowhere",
            kind=MaintenanceOperationKind.ADD_EDGE,
            edge_id="edge::group::nowhere",
            relation="member_of_document",
            label="page belongs to document",
            from_node_id="nowhere::page",
            to_node_id="nowhere::page",
            provenance=_provenance(),
        )],
    )

    result = apply_maintenance_patch_for_scope(pipeline.engines, patch)

    assert result.status == "rejected"
    assert any(issue.code == "missing_edge_endpoint" for issue in result.validation.issues)
