"""Request-scoped maintenance candidate selection and audit persistence."""

from __future__ import annotations

import json
from collections.abc import Mapping
from typing import cast

from kogwistar.engine_core.models import Node
from kogwistar.id_provider import stable_id
from kogwistar.server.auth_middleware import can_access_security_scope

from ..configuration.workspace import WorkspaceNamespaces
from ..parsing.parse_views import ParseViewResolver
from ..utils import _background_namespace, _temporary_namespace
from .maintenance_selection import select_request_candidates
from .maintenance_strategies import (
    MaintenanceJobExecutionContext,
    MaintenanceWorkerLike,
)
from .state import belongs_to_workspace as _belongs_to_workspace
from .state import edge_ids as _edge_ids
from .state import metadata_mapping


def _selection_entity_is_accessible(entity: object, workspace_id: str) -> bool:
    """Require explicit workspace ownership and an accessible entity scope."""

    metadata = metadata_mapping(entity)
    if not metadata:
        return False
    if str(metadata.get("workspace_id") or "").strip() != str(workspace_id):
        return False
    scope = str(metadata.get("acl_scope") or metadata.get("security_scope") or "").strip()
    return not scope or can_access_security_scope(scope)


class MaintenanceSelectionWorkerMixin(MaintenanceWorkerLike):
    """Select bounded request candidates without changing execution budgets."""

    def _attach_request_selection(self, ctx: MaintenanceJobExecutionContext) -> None:
        """Enrich the in-flight payload without changing budgets or history."""
        kg = getattr(self.engines, "kg", None)
        if kg is None or not callable(getattr(getattr(kg, "read", None), "get_nodes", None)):
            return
        workspace_where = {"workspace_id": ctx.workspace_id}
        raw_seed_ids = ctx.payload.get("seed_node_ids")
        seed_ids = {
            str(item)
            for item in (cast(list[object], raw_seed_ids) if isinstance(raw_seed_ids, list) else [])
            if item
        }
        continuation = ctx.payload.get("maintenance_context")
        if isinstance(continuation, Mapping):
            turns = continuation.get("turns")
            if isinstance(turns, list) and turns:
                last_turn = turns[-1]
                if isinstance(last_turn, Mapping):
                    seed_ids.update(
                        str(item)
                        for item in (last_turn.get("next_seed_node_ids") or [])
                        if str(item).strip()
                    )
            seed_ids.update(
                str(item)
                for item in (continuation.get("compressed_node_ids") or [])
                if str(item).strip()
            )
        if ctx.request_node_id:
            seed_ids.add(ctx.request_node_id)
        ns = WorkspaceNamespaces(ctx.workspace_id)
        try:
            nodes: list[Node] = []
            edges: list[object] = []
            for namespace in (ns.curated_kg_space, ns.source_space):
                with _temporary_namespace(self.engines.kg, namespace):
                    nodes.extend(
                        self.engines.kg.read.get_nodes(
                            where=workspace_where,
                            limit=250,
                        )
                    )
                    edges.extend(
                        self.engines.kg.read.get_edges(
                            where=workspace_where,
                            limit=500,
                        )
                    )
            nodes = [node for node in nodes if _belongs_to_workspace(node, ctx.workspace_id)]
            nodes = [
                node for node in nodes
                if _selection_entity_is_accessible(node, ctx.workspace_id)
            ]
            nodes = [node for node in nodes if self._is_active_source_derivation(node, ctx.workspace_id)]
            node_ids = {
                str(getattr(node, "safe_get_id", lambda node=node: getattr(node, "id", ""))() or "")
                for node in nodes
            }
            edges = [
                edge for edge in edges
                if _selection_entity_is_accessible(edge, ctx.workspace_id)
                and _edge_ids(edge) <= node_ids
            ]
        except Exception as exc:
            self._emit_trace(
                "maintenance_selection_degraded",
                workspace_id=ctx.workspace_id,
                job_id=ctx.job_id,
                error_type=type(exc).__name__,
            )
            return
        seeds = [node for node in nodes if str(getattr(node, "safe_get_id", lambda: "")()) in seed_ids]
        topic = str(ctx.payload.get("topic") or "").strip().lower()
        if topic:
            terms = {term for term in topic.split() if len(term) > 2}
            for node in nodes:
                node_id = str(getattr(node, "safe_get_id", lambda: "")())
                metadata_value = getattr(node, "metadata", {})
                searchable = " ".join(
                    [
                        str(getattr(node, "label", "") or ""),
                        str(getattr(node, "summary", "") or ""),
                        str(metadata_value if isinstance(metadata_value, Mapping) else ""),
                    ]
                ).lower()
                if node_id and terms and any(term in searchable for term in terms) and node not in seeds:
                    seeds.append(node)
        if not seeds and ctx.request_node is not None:
            seeds = [ctx.request_node]
        selected = select_request_candidates(seeds, nodes, edges, max_candidates=24)
        ctx.payload["maintenance_candidates"] = [item.as_dict() for item in selected]
        ctx.payload["selection_strategy"] = "connected_semantic_evidence_history"
        self._persist_selection_audit(ctx)
        selected_dicts = ctx.payload["maintenance_candidates"]
        self._emit_selection_trace(
            ctx,
            seed_node_ids=[
                str(getattr(node, "safe_get_id", lambda node=node: getattr(node, "id", ""))() or "")
                for node in seeds
            ],
            selected=selected_dicts,
            namespaces_scanned=["curated_kg", "source"],
        )

    def _emit_selection_trace(
        self,
        ctx: MaintenanceJobExecutionContext,
        *,
        seed_node_ids: list[str],
        selected: list[dict[str, object]],
        namespaces_scanned: list[str],
    ) -> None:
        """Emit candidate selection without pretending numeric scores exist."""

        self._emit_trace(
            "maintenance_candidates_selected",
            workspace_id=ctx.workspace_id,
            job_id=ctx.job_id,
            selection_strategy=ctx.payload["selection_strategy"],
            candidate_count=len(selected),
            candidate_ids=[
                str(item.get("candidate_id") or "")
                for item in selected
                if isinstance(item, Mapping)
            ],
            candidate_score_by_id={
                str(item.get("candidate_id") or ""): item.get("score")
                for item in selected
                if isinstance(item, Mapping) and item.get("score") is not None
            },
            candidates=selected,
            seed_node_ids=seed_node_ids[:24],
            namespaces_scanned=namespaces_scanned,
            near_miss_reason=None if selected else (
                "no_seeds" if not seed_node_ids else "no_connected_candidates"
            ),
        )

    def _is_active_source_derivation(self, node: object, workspace_id: str) -> bool:
        """Exclude inactive parse generations before candidate ranking."""

        metadata = metadata_mapping(node)
        if not metadata:
            return True
        member_id = str(
            metadata.get("parse_generation_member_id")
            or metadata.get("generation_member_id")
            or ""
        ).strip()
        generation_id = str(metadata.get("parse_generation_id") or metadata.get("generation_id") or "").strip()
        source_document_id = str(metadata.get("source_document_id") or "").strip()
        if not member_id and not generation_id:
            return True
        if not source_document_id:
            return False
        metadata_store = getattr(getattr(self.engines, "conversation", None), "meta_sqlite", None)
        if metadata_store is None:
            return False
        try:
            resolver = ParseViewResolver(metadata_store, workspace_id=workspace_id)
            return resolver.is_active_metadata(
                source_document_id,
                metadata,
                fallback_revision_document_id=str(metadata.get("revision_document_id") or "") or None,
            )
        except Exception as exc:
            self._emit_trace(
                "maintenance_selection_active_view_check_failed",
                workspace_id=workspace_id,
                node_id=str(getattr(node, "id", "")),
                error_type=type(exc).__name__,
            )
            return False

    def _persist_selection_audit(self, ctx: MaintenanceJobExecutionContext) -> None:
        """Persist selection metadata in the workspace maintenance lane."""
        raw_candidates = ctx.payload.get("maintenance_candidates")
        candidates = cast(list[object], raw_candidates) if isinstance(raw_candidates, list) else []
        if not candidates:
            return
        ns = WorkspaceNamespaces(ctx.workspace_id)
        audit_key = str(
            stable_id(
                "kogwistar_llm_wiki.maintenance.maintenance_selection",
                ctx.workspace_id,
                ctx.job_id,
                str(ctx.payload.get("selection_strategy") or ""),
                json.dumps(candidates, sort_keys=True, separators=(",", ":")),
            )
        )
        try:
            with _background_namespace(self.engines.conversation, ns.conv_bg):
                self.engines.conversation.send_lane_message(
                    conversation_id=f"maintenance:{ctx.request_node_id}",
                    inbox_id="inbox:worker:maintenance:audit",
                    sender_id="lane:worker:maintenance",
                    recipient_id="lane:worker:maintenance-audit",
                    msg_type="maintenance.selection",
                    purpose="internal",
                    payload={
                        "workspace_id": ctx.workspace_id,
                        "job_id": ctx.job_id,
                        "mode": str(ctx.payload.get("mode") or "request"),
                        "topic": str(ctx.payload.get("topic") or ""),
                        "selection_strategy": ctx.payload.get("selection_strategy"),
                        "candidates": candidates,
                    },
                    idempotency_key=audit_key,
                )
        except Exception as exc:
            self._emit_trace(
                "maintenance_selection_audit_failed",
                workspace_id=ctx.workspace_id,
                job_id=ctx.job_id,
                error_type=type(exc).__name__,
            )
