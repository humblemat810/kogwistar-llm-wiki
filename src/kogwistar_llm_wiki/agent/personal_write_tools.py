"""End-user personal knowledge writes into the personal graph namespace."""

from __future__ import annotations

from typing import TYPE_CHECKING

from kogwistar.engine_core.models import Document, Grounding, Node, Span
from kogwistar.id_provider import stable_id

from ..configuration.identity import (
    IdentityError,
    durable_claims_snapshot,
    identity_from_durable_claims,
)
from ..configuration.workspace import GraphSpace
from ..diagnostics.debug_helpers import now_ms
from ..security.namespace_acl import workspace_acl_metadata
from ..security.write_admission import ensure_acl_write_allowed
from ..utils import _temporary_namespace
from .host import AgentGatewayHost, JsonObject, ToolArguments
from .personal_write import authorize_personal_write_target

if TYPE_CHECKING:
    from ..configuration.identity import LlmWikiIdentity

    PersonalWriteHost = AgentGatewayHost


class AgentPersonalWriteToolsMixin(AgentGatewayHost):
    """MCP tool surface for writing personal knowledge nodes."""

    def personal_write(
        self: PersonalWriteHost,
        arguments: ToolArguments,
        *,
        identity: LlmWikiIdentity | None = None,
    ) -> JsonObject:
        workspace_id = str(arguments.get("workspace_id") or "").strip()
        content = str(arguments.get("content") or "").strip()
        if not workspace_id:
            raise IdentityError("personal_write requires workspace_id", status=400)
        if not content:
            raise IdentityError("personal_write requires non-empty content", status=400)
        resolved = identity
        if resolved is None:
            snapshot = durable_claims_snapshot()
            if not snapshot:
                raise IdentityError(
                    "personal_write requires an authenticated identity",
                    status=401,
                )
            resolved = identity_from_durable_claims(snapshot)
        namespace = authorize_personal_write_target(resolved, workspace_id)
        principal = resolved.principal_id
        personal_acl = workspace_acl_metadata(
            workspace_id, GraphSpace.PERSONAL, principal_id=principal
        )
        title = str(arguments.get("title") or "").strip() or "Personal Knowledge"
        note_document_id = str(
            stable_id("kogwistar_llm_wiki.personal_note", workspace_id, principal, content)
        )
        node_id = str(
            stable_id("kogwistar_llm_wiki.personal_knowledge", workspace_id, principal, content)
        )
        engine = self.api.pipeline.engines.kg
        with _temporary_namespace(engine, namespace):
            if not self._personal_document_exists(engine, note_document_id):
                engine.write.add_document(
                    Document(
                        id=note_document_id,
                        content=content,
                        type="text",
                        metadata={
                            "workspace_id": workspace_id,
                            "artifact_kind": "personal_note",
                            **personal_acl,
                            "title": title,
                            "created_at_ms": now_ms(),
                        },
                        domain_id=workspace_id,
                        processed=False,
                        embeddings=None,
                        source_map=None,
                    )
                )
            already_present = bool(engine.read.node_exists(ids=[node_id]))
            if not already_present:
                node = Node(
                    id=node_id,
                    label=title,
                    type="entity",
                    summary=content,
                    doc_id=note_document_id,
                    mentions=[Grounding(spans=[self._personal_span(note_document_id, content)])],
                    metadata={
                        "workspace_id": workspace_id,
                        "artifact_kind": "personal_knowledge",
                        **personal_acl,
                        "title": title,
                        "personal_note_document_id": note_document_id,
                        "created_at_ms": now_ms(),
                    },
                    domain_id=workspace_id,
                    canonical_entity_id=node_id,
                    properties={},
                    embedding=None,
                    level_from_root=0,
                )
                ensure_acl_write_allowed(engine, node, principal_id=principal)
                engine.write.add_node(node)
        return {
            "written": True,
            "node_id": node_id,
            "note_document_id": note_document_id,
            "namespace": namespace,
            "workspace_id": workspace_id,
            "already_present": already_present,
        }

    @staticmethod
    def _personal_span(note_document_id: str, content: str) -> Span:
        excerpt = (content or " ")[:1]
        return Span.model_validate(
            {
                "collection_page_url": f"document_collection/{note_document_id}",
                "document_page_url": f"document/{note_document_id}",
                "doc_id": note_document_id,
                "insertion_method": "personal_write",
                "page_number": 1,
                "start_char": 0,
                "end_char": 1,
                "excerpt": excerpt,
                "context_before": "",
                "context_after": content[1:81] if len(content) > 1 else "",
                "chunk_id": None,
                "source_cluster_id": None,
            }
        )

    @staticmethod
    def _personal_document_exists(engine, document_id: str) -> bool:
        getter = getattr(getattr(engine, "read", None), "get_document", None)
        if not callable(getter):
            return False
        try:
            return getter(document_id) is not None
        except (KeyError, LookupError, ValueError):
            return False
