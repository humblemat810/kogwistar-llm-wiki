from __future__ import annotations

import json
from types import SimpleNamespace
from typing import cast

import pytest
from jose import jwt
from kogwistar.acl.graph import ACLDecision
from kogwistar.engine_core.models import (
    Edge,
    GraphExtractionWithIDs,
    Grounding,
    Node,
    Span,
)

from kogwistar_llm_wiki.agent.gateway import AgentGateway
from kogwistar_llm_wiki.agent.mcp_server import build_agent_mcp
from kogwistar_llm_wiki.agent.personal_write import authorize_personal_write_target
from kogwistar_llm_wiki.agent.tool_policy import (
    END_USER_ALLOWED_TOOLS,
    authorize_tool,
)
from kogwistar_llm_wiki.configuration.identity import (
    IdentityError,
    authenticate_bearer,
    authorize,
    identity_from_durable_claims,
)
from kogwistar_llm_wiki.configuration.workspace import (
    GraphSpace,
    WorkspaceNamespaces,
)
from kogwistar_llm_wiki.ingest.base_kg_projection import BaseKgProjectionMixin
from kogwistar_llm_wiki.ingest.graph_persistence import GraphPersistenceMixin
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
from kogwistar_llm_wiki.models import IngestPipelineRequest
from kogwistar_llm_wiki.security.namespace_acl import workspace_acl_metadata
from kogwistar_llm_wiki.security.write_admission import ensure_acl_write_allowed
from kogwistar_llm_wiki.utils import _temporary_namespace
from kogwistar_llm_wiki.workbench.workbench_api import WorkbenchApi


def _token(**claims: object) -> str:
    payload = {"sub": "alice", "scope": "read", "workspaces": ["team-a"], **claims}
    return jwt.encode(payload, "test-secret", algorithm="HS256")


def _identity(**claims: object):
    return authenticate_bearer("Bearer " + _token(**claims))


def test_end_user_role_is_distinct_and_read_only(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("LLM_WIKI_AUTH_MODE", "kogwistar_jwt")
    monkeypatch.setenv("JWT_SECRET", "test-secret")
    identity = _identity(role="end_user")
    assert identity is not None
    assert identity.role == "end_user"
    assert identity.can("read") is True
    assert identity.can("write") is False
    authorize(identity, workspace_id="team-a", scope="read")
    with pytest.raises(IdentityError):
        authorize(identity, workspace_id="team-a", scope="write")


def test_admin_role_maps_to_write_access(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("LLM_WIKI_AUTH_MODE", "kogwistar_jwt")
    monkeypatch.setenv("JWT_SECRET", "test-secret")
    monkeypatch.setenv(
        "LLM_WIKI_WORKSPACE_ACL_JSON",
        json.dumps({"*": {"team-a": ["admin"]}}),
    )
    identity = _identity(role="admin", scope="read")
    assert identity is not None
    assert identity.can("write") is True
    authorize(identity, workspace_id="team-a", scope="write")


def test_identity_parses_groups_and_storage_ns(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("LLM_WIKI_AUTH_MODE", "kogwistar_jwt")
    monkeypatch.setenv("JWT_SECRET", "test-secret")
    identity = _identity(
        groups=["personal:alice"],
        storage_ns="ws:team-a:personal:alice",
    )
    assert identity is not None
    assert identity.groups == frozenset({"personal:alice"})
    assert identity.storage_ns == "ws:team-a:personal:alice"


def test_end_user_tool_policy_allows_curated_reads_and_personal_write() -> None:
    assert END_USER_ALLOWED_TOOLS == frozenset(
        {"query", "search", "hypergraph_search", "personal_write"}
    )


def test_end_user_tool_policy_denies_editor_tools(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("LLM_WIKI_AUTH_MODE", "kogwistar_jwt")
    monkeypatch.setenv("JWT_SECRET", "test-secret")
    identity = _identity(role="end_user")
    for tool in (
        "source",
        "reingest",
        "maintain",
        "status",
        "history",
        "propose",
        "confirm",
        "curation_guideline",
        "document_edit",
    ):
        with pytest.raises(IdentityError, match="end_user"):
            authorize_tool(identity, tool)


def test_read_write_roles_pass_tool_policy(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("LLM_WIKI_AUTH_MODE", "kogwistar_jwt")
    monkeypatch.setenv("JWT_SECRET", "test-secret")
    editor = _identity(role="rw", scope="read write")
    authorize_tool(editor, "maintain")
    authorize_tool(editor, "document_edit")


def test_personal_graph_space_resolves_per_principal() -> None:
    assert GraphSpace.PERSONAL.value == "personal"
    namespaces = WorkspaceNamespaces(workspace_id="team-a")
    assert namespaces.personal_space("alice") == "ws:team-a:personal:alice"
    descriptor = namespaces.space_descriptor(GraphSpace.PERSONAL, lane="alice")
    assert descriptor.as_string() == "ws:team-a:g:personal:lane:alice"


def test_mcp_dispatch_enforces_end_user_tool_policy(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    class _StubApi:
        def __init__(self) -> None:
            self.lens_calls = 0

        def get_lens(self, payload: object) -> dict[str, object]:
            self.lens_calls += 1
            return {"hits": []}

    monkeypatch.setenv("LLM_WIKI_AUTH_MODE", "kogwistar_jwt")
    monkeypatch.setenv("JWT_SECRET", "test-secret")
    api = _StubApi()
    mcp = build_agent_mcp(AgentGateway(cast("WorkbenchApi", api)))
    identity = _identity(role="end_user")
    with pytest.raises(IdentityError, match="end_user"):
        mcp._dispatch("source", {"workspace_id": "team-a"}, identity=identity)
    assert api.lens_calls == 0
    mcp._dispatch("search", {"workspace_id": "team-a"}, identity=identity)
    assert api.lens_calls == 1


def test_mcp_dispatch_pins_end_user_search_to_curated_graph(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    class _StubApi:
        def __init__(self) -> None:
            self.lens_payload: object = None

        def get_lens(self, payload: object) -> dict[str, object]:
            self.lens_payload = payload
            return {"hits": []}

    monkeypatch.setenv("LLM_WIKI_AUTH_MODE", "kogwistar_jwt")
    monkeypatch.setenv("JWT_SECRET", "test-secret")
    api = _StubApi()
    mcp = build_agent_mcp(AgentGateway(cast("WorkbenchApi", api)))
    identity = _identity(role="end_user")
    assert identity is not None
    mcp._dispatch(
        "search",
        {"workspace_id": "team-a", "graph_spaces": ["source", "base_kg"]},
        identity=identity,
    )
    assert api.lens_payload["graph_spaces"] == ["curated_kg"]


def test_mcp_dispatch_pins_end_user_hypergraph_search_to_curated_graph(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    class _StubApi:
        def __init__(self) -> None:
            self.lens_payload: object = None

        def get_lens(self, payload: object) -> dict[str, object]:
            self.lens_payload = payload
            return {"nodes": [], "edges": [], "hyperedges": []}

    monkeypatch.setenv("LLM_WIKI_AUTH_MODE", "kogwistar_jwt")
    monkeypatch.setenv("JWT_SECRET", "test-secret")
    api = _StubApi()
    mcp = build_agent_mcp(AgentGateway(cast("WorkbenchApi", api)))
    identity = _identity(role="end_user")
    assert identity is not None
    mcp._dispatch(
        "hypergraph_search",
        {"workspace_id": "team-a", "graph_spaces": ["source", "wisdom"]},
        identity=identity,
    )
    assert api.lens_payload["graph_spaces"] == ["curated_kg"]


def test_mcp_dispatch_pins_end_user_query_to_curated_graph(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    class _StubApi:
        def __init__(self) -> None:
            self.query_payload: object = None

        def ask(self, payload: object) -> dict[str, object]:
            self.query_payload = payload
            return {"status": "completed", "response": "ok"}

    monkeypatch.setenv("LLM_WIKI_AUTH_MODE", "kogwistar_jwt")
    monkeypatch.setenv("JWT_SECRET", "test-secret")
    api = _StubApi()
    mcp = build_agent_mcp(AgentGateway(cast("WorkbenchApi", api)))
    identity = _identity(role="end_user")
    assert identity is not None
    mcp._dispatch(
        "query",
        {"workspace_id": "team-a", "graph_spaces": ["source", "base_kg"]},
        identity=identity,
    )
    assert api.query_payload["graph_spaces"] == ["curated_kg"]


def test_personal_write_requires_storage_ns_claim(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("LLM_WIKI_AUTH_MODE", "kogwistar_jwt")
    monkeypatch.setenv("JWT_SECRET", "test-secret")
    identity = _identity(role="end_user")
    assert identity is not None
    with pytest.raises(IdentityError, match="storage_ns"):
        authorize_personal_write_target(identity, "team-a")


def test_personal_write_rejects_workspace_mismatch(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("LLM_WIKI_AUTH_MODE", "kogwistar_jwt")
    monkeypatch.setenv("JWT_SECRET", "test-secret")
    identity = _identity(role="end_user", storage_ns="ws:team-a:personal:alice")
    assert identity is not None
    with pytest.raises(IdentityError, match="namespace mismatch"):
        authorize_personal_write_target(identity, "team-b")


def test_personal_write_resolves_target_namespace(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("LLM_WIKI_AUTH_MODE", "kogwistar_jwt")
    monkeypatch.setenv("JWT_SECRET", "test-secret")
    identity = _identity(
        role="end_user",
        storage_ns="ws:team-a:personal:alice",
    )
    assert identity is not None
    namespace = authorize_personal_write_target(identity, "team-a")
    assert namespace == "ws:team-a:personal:alice"


def test_personal_write_creates_private_owned_node(
    monkeypatch: pytest.MonkeyPatch,
    namespace_engines,
) -> None:
    from types import SimpleNamespace

    monkeypatch.setenv("LLM_WIKI_AUTH_MODE", "kogwistar_jwt")
    monkeypatch.setenv("JWT_SECRET", "test-secret")
    identity = _identity(
        role="end_user",
        storage_ns="ws:team-a:personal:alice",
    )
    assert identity is not None
    api = SimpleNamespace(pipeline=SimpleNamespace(engines=namespace_engines))
    gateway = AgentGateway(cast("WorkbenchApi", api))
    result = gateway.personal_write({
        "workspace_id": "team-a",
        "content": "Remember my preferred deployment is Fly.io",
        "title": "Deployment preference",
    }, identity=identity)
    assert result["written"] is True
    node_id = str(result["node_id"])
    engine = namespace_engines.kg
    with _temporary_namespace(engine, "ws:team-a:personal:alice"):
        nodes = engine.read.get_nodes(ids=[node_id])
    assert len(nodes) == 1
    metadata = nodes[0].metadata
    assert metadata["visibility"] == "private"
    assert metadata["owner_id"] == "alice"
    assert nodes[0].summary == "Remember my preferred deployment is Fly.io"


def test_personal_write_is_idempotent_for_same_content(
    monkeypatch: pytest.MonkeyPatch,
    namespace_engines,
) -> None:
    from types import SimpleNamespace

    monkeypatch.setenv("LLM_WIKI_AUTH_MODE", "kogwistar_jwt")
    monkeypatch.setenv("JWT_SECRET", "test-secret")
    identity = _identity(
        role="end_user",
        storage_ns="ws:team-a:personal:alice",
    )
    assert identity is not None
    api = SimpleNamespace(pipeline=SimpleNamespace(engines=namespace_engines))
    gateway = AgentGateway(cast("WorkbenchApi", api))
    arguments = {
        "workspace_id": "team-a",
        "content": "Remember my preferred deployment is Fly.io",
    }
    first = gateway.personal_write(dict(arguments), identity=identity)
    second = gateway.personal_write(dict(arguments), identity=identity)
    assert first["node_id"] == second["node_id"]
    assert second["already_present"] is True


def test_curator_role_is_recognized_and_can_write(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("LLM_WIKI_AUTH_MODE", "kogwistar_jwt")
    monkeypatch.setenv("JWT_SECRET", "test-secret")
    monkeypatch.setenv(
        "LLM_WIKI_WORKSPACE_ACL_JSON",
        json.dumps({"*": {"team-a": ["admin"]}}),
    )
    identity = _identity(role="curator", scope="read")
    assert identity is not None
    assert identity.role == "curator"
    assert identity.can("read") is True
    assert identity.can("write") is True
    authorize(identity, workspace_id="team-a", scope="write")


def test_curator_tool_policy_allows_editor_tools(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("LLM_WIKI_AUTH_MODE", "kogwistar_jwt")
    monkeypatch.setenv("JWT_SECRET", "test-secret")
    identity = _identity(role="curator")
    for tool in (
        "source",
        "reingest",
        "maintain",
        "ingest",
        "document_edit",
        "curation_guideline",
        "propose",
        "confirm",
    ):
        authorize_tool(identity, tool)


def test_workspace_acl_metadata_curated_space_shares_with_readers_and_editors() -> None:
    metadata = workspace_acl_metadata("team-a", GraphSpace.CURATED_KG)
    assert metadata == {
        "visibility": "group",
        "shared_with_groups": [
            "workspace:team-a:readers",
            "workspace:team-a:editors",
        ],
    }


def test_workspace_acl_metadata_source_space_is_editors_only() -> None:
    for space in (
        GraphSpace.SOURCE,
        GraphSpace.BASE_KG,
        GraphSpace.REVIEW,
        GraphSpace.POLICY,
    ):
        metadata = workspace_acl_metadata("team-a", space)
        assert metadata["visibility"] == "group"
        assert metadata["shared_with_groups"] == ["workspace:team-a:editors"]


def test_workspace_acl_metadata_personal_space_is_private_and_never_group_shared() -> None:
    metadata = workspace_acl_metadata("team-a", GraphSpace.PERSONAL, principal_id="alice")
    assert metadata == {"visibility": "private", "owner_id": "alice"}
    assert "shared_with_groups" not in metadata


def test_workspace_acl_metadata_wisdom_requires_approval_for_reader_access() -> None:
    unapproved = workspace_acl_metadata("team-a", GraphSpace.WISDOM)
    assert unapproved["shared_with_groups"] == ["workspace:team-a:editors"]
    approved = workspace_acl_metadata("team-a", GraphSpace.WISDOM, approved=True)
    assert approved["shared_with_groups"] == [
        "workspace:team-a:readers",
        "workspace:team-a:editors",
    ]


def test_durable_claims_preserve_end_user_role_groups_and_storage_ns() -> None:
    identity = identity_from_durable_claims(
        {
            "sub": "alice",
            "role": "end_user",
            "scope": "read",
            "groups": ["personal:alice"],
            "principal_groups": ["personal:alice"],
            "storage_ns": "ws:team-a:personal:alice",
            "workspaces": ["team-a"],
        }
    )
    assert identity.role == "end_user"
    assert identity.groups == frozenset({"personal:alice"})
    assert identity.storage_ns == "ws:team-a:personal:alice"
    assert identity.can("write") is False


def test_durable_claims_preserve_admin_and_curator_roles() -> None:
    for role in ("admin", "curator"):
        identity = identity_from_durable_claims(
            {"sub": "bob", "role": role, "scope": "read write"}
        )
        assert identity.role == role
        assert identity.can("write") is True


def _acl_provenance() -> MaintenanceProvenance:
    return MaintenanceProvenance(
        source_document_id="doc-1",
        source_pointers=[{"doc_id": "doc-1", "start_char": 0, "end_char": 8}],
        maintenance_run_id="run-acl-1",
        confidence=0.9,
    )


def test_maintenance_patch_apply_stamps_curated_acl_on_nodes_and_edges(
    namespace_engines,
) -> None:
    patch = MaintenancePatch(
        patch_id="patch-acl-curated",
        intent=MaintenanceIntent.DERIVE_ENTITY,
        scope=MaintenanceScope(workspace_id="team-a"),
        operations=[
            MaintenancePatchOperation(
                operation_id="op-acl-node-1",
                kind=MaintenanceOperationKind.ADD_NODE,
                node_id="ws:team-a:node:topic:page-one",
                label="Page one topic",
                node_type="entity",
                properties={"topic": "acl"},
                provenance=_acl_provenance(),
            ),
            MaintenancePatchOperation(
                operation_id="op-acl-node-2",
                kind=MaintenanceOperationKind.ADD_NODE,
                node_id="ws:team-a:node:topic:page-two",
                label="Page two topic",
                node_type="entity",
                properties={"topic": "acl"},
                provenance=_acl_provenance(),
            ),
            MaintenancePatchOperation(
                operation_id="op-acl-edge",
                kind=MaintenanceOperationKind.ADD_EDGE,
                edge_id="ws:team-a:edge:next_page:page-one",
                from_node_id="ws:team-a:node:topic:page-one",
                to_node_id="ws:team-a:node:topic:page-two",
                relation="next_page",
                provenance=_acl_provenance(),
            ),
        ],
    )
    result = apply_maintenance_patch_for_scope(namespace_engines, patch)
    assert result.status.value == "applied"
    namespaces = WorkspaceNamespaces(workspace_id="team-a")
    engine = namespace_engines.kg
    with _temporary_namespace(engine, namespaces.curated_kg_space):
        nodes = engine.read.get_nodes(
            ids=["ws:team-a:node:topic:page-one", "ws:team-a:node:topic:page-two"]
        )
        edges = engine.read.get_edges(ids=["ws:team-a:edge:next_page:page-one"])
    expected_groups = ["workspace:team-a:readers", "workspace:team-a:editors"]
    assert len(nodes) == 2
    for node in nodes:
        assert node.metadata["visibility"] == "group"
        assert list(node.metadata["shared_with_groups"]) == expected_groups
    assert len(edges) == 1
    assert edges[0].metadata["visibility"] == "group"
    assert list(edges[0].metadata["shared_with_groups"]) == expected_groups


def test_source_graph_extraction_stamps_editors_only_acl() -> None:
    class _Host:
        def _source_document_id(self, request: IngestPipelineRequest) -> str:
            return "ws:team-a:source:doc-1"

    request = IngestPipelineRequest(
        workspace_id="team-a",
        source_uri="https://example.test/doc.md",
        title="Doc",
        raw_text="hello",
    )
    span = Span.from_dummy_for_conversation("ws:team-a:source:node:1")
    node = Node(
        id="ws:team-a:source:node:1",
        label="One",
        type="entity",
        summary="first",
        domain_id=None,
        canonical_entity_id=None,
        doc_id="ws:team-a:source:doc-1",
        embedding=None,
        level_from_root=None,
        properties={},
        mentions=[Grounding(spans=[span])],
        metadata={},
    )
    second_span = Span.from_dummy_for_conversation("ws:team-a:source:node:2")
    second_node = Node(
        id="ws:team-a:source:node:2",
        label="Two",
        type="entity",
        summary="second",
        domain_id=None,
        canonical_entity_id=None,
        doc_id="ws:team-a:source:doc-1",
        embedding=None,
        level_from_root=None,
        properties={},
        mentions=[Grounding(spans=[second_span])],
        metadata={},
    )
    edge = Edge(
        id="ws:team-a:edge:related:1-2",
        label="related",
        type="relationship",
        summary="related",
        domain_id=None,
        canonical_entity_id=None,
        doc_id="ws:team-a:source:doc-1",
        embedding=None,
        source_ids=["ws:team-a:source:node:1"],
        target_ids=["ws:team-a:source:node:2"],
        relation="related",
        source_edge_ids=[],
        target_edge_ids=[],
        properties={},
        mentions=[Grounding(spans=[span])],
        metadata={},
    )
    extraction = GraphExtractionWithIDs(nodes=[node, second_node], edges=[edge])
    result = cast(
        GraphExtractionWithIDs,
        GraphPersistenceMixin._source_graph_extraction(  # type: ignore[arg-type]
            _Host(),
            request=request,
            source_document_id="ws:team-a:source:doc-1",
            graph_extraction=extraction,
        ),
    )
    expected = ["workspace:team-a:editors"]
    for stamped in (*result.nodes, *result.edges):
        assert stamped.metadata["visibility"] == "group"
        assert list(stamped.metadata["shared_with_groups"]) == expected


def _acl_test_node(node_id: str = "node-1") -> Node:
    span = Span.from_dummy_for_conversation(node_id)
    return Node(
        id=node_id,
        label="Test",
        type="entity",
        summary="test",
        domain_id=None,
        canonical_entity_id=None,
        doc_id=None,
        embedding=None,
        level_from_root=None,
        properties={},
        mentions=[Grounding(spans=[span])],
        metadata={},
    )


def test_acl_write_admission_uses_core_decision() -> None:
    node = _acl_test_node()
    decisions: list[ACLDecision] = []

    def _decide(item: Node, **kwargs: object) -> ACLDecision:
        assert item.id == "node-1"
        assert kwargs == {
            "principal_id": "alice",
            "principal_write_groups": ["workspace:team-a:editors"],
            "grain": "node",
        }
        decision = ACLDecision(visible=True, reason="public")
        decisions.append(decision)
        return decision

    engine = cast(object, SimpleNamespace(decide_acl_write=_decide))
    ensure_acl_write_allowed(
        cast(object, engine),
        node,
        principal_id="alice",
        principal_write_groups=["workspace:team-a:editors"],
    )
    assert decisions == [ACLDecision(visible=True, reason="public")]


def test_acl_write_admission_fails_closed_on_deny() -> None:
    node = _acl_test_node()
    engine = cast(
        object,
        SimpleNamespace(
            decide_acl_write=lambda *args, **kwargs: ACLDecision(
                visible=False, reason="private"
            )
        ),
    )
    with pytest.raises(PermissionError, match="acl_write_denied:private"):
        ensure_acl_write_allowed(
            cast(object, engine),
            node,
            principal_id="bob",
        )


def test_personal_write_enforces_core_acl_admission(
    monkeypatch: pytest.MonkeyPatch,
    namespace_engines,
) -> None:
    monkeypatch.setenv("LLM_WIKI_AUTH_MODE", "kogwistar_jwt")
    monkeypatch.setenv("JWT_SECRET", "test-secret")
    identity = _identity(
        role="end_user",
        storage_ns="ws:team-a:personal:alice",
    )
    assert identity is not None
    engine = namespace_engines.kg

    def _deny(item: Node, **kwargs: object) -> ACLDecision:
        return ACLDecision(visible=False, reason="private")

    monkeypatch.setattr(engine, "decide_acl_write", _deny, raising=False)
    api = SimpleNamespace(pipeline=SimpleNamespace(engines=namespace_engines))
    gateway = AgentGateway(cast("WorkbenchApi", api))
    with pytest.raises(PermissionError, match="acl_write_denied"):
        gateway.personal_write(
            {"workspace_id": "team-a", "content": "private"},
            identity=identity,
        )


def test_base_kg_projection_stamps_editors_only_acl(
    namespace_engines,
) -> None:
    request = IngestPipelineRequest(
        workspace_id="team-a",
        source_uri="https://example.test/doc.md",
        title="Doc",
        raw_text="hello",
    )
    span = Span.from_dummy_for_conversation("ws:team-a:source:node:1")
    node = Node(
        id="ws:team-a:source:node:1",
        label="One",
        type="entity",
        summary="first",
        domain_id=None,
        canonical_entity_id=None,
        doc_id="ws:team-a:source:doc-1",
        embedding=None,
        level_from_root=None,
        properties={},
        mentions=[Grounding(spans=[span])],
        metadata={},
    )
    edge = Edge(
        id="ws:team-a:edge:related:1-1",
        label="related",
        type="relationship",
        summary="related",
        domain_id=None,
        canonical_entity_id=None,
        doc_id="ws:team-a:source:doc-1",
        embedding=None,
        source_ids=["ws:team-a:source:node:1"],
        target_ids=["ws:team-a:source:node:1"],
        relation="related",
        source_edge_ids=[],
        target_edge_ids=[],
        properties={},
        mentions=[Grounding(spans=[span])],
        metadata={},
    )
    host = SimpleNamespace(
        namespaces_for=lambda workspace_id: WorkspaceNamespaces(workspace_id),
        engines=namespace_engines,
        _trace_step=lambda *args, **kwargs: None,
        _base_kg_reference_span=lambda *args, **kwargs: span,
    )
    BaseKgProjectionMixin._project_base_kg_references(  # type: ignore[arg-type]
        host,
        request=request,
        source_document_id="ws:team-a:source:doc-1",
        source_namespace="ws:team-a:source",
        graph_extraction=GraphExtractionWithIDs(nodes=[node], edges=[edge]),
    )
    namespaces = WorkspaceNamespaces(workspace_id="team-a")
    engine = namespace_engines.kg
    with _temporary_namespace(engine, namespaces.base_kg_space):
        nodes = engine.read.get_nodes(limit=10)
        edges = engine.read.get_edges(limit=10)
    expected = ["workspace:team-a:editors"]
    assert len(nodes) == 1
    assert nodes[0].metadata["visibility"] == "group"
    assert list(nodes[0].metadata["shared_with_groups"]) == expected
    assert len(edges) == 1
    assert edges[0].metadata["visibility"] == "group"
    assert list(edges[0].metadata["shared_with_groups"]) == expected


def test_promotion_stamps_curated_acl(pipeline, ingest_request) -> None:
    request = ingest_request
    namespaces = WorkspaceNamespaces(workspace_id=request.workspace_id)
    source_document_id = pipeline._source_document_id(request)
    promoted_id = pipeline.promote_to_knowledge(
        request=request,
        source_document_id=source_document_id,
        promotion_candidate_id="candidate-1",
        promotion_evidence_pack_id="pack-1",
        namespace=namespaces.curated_kg_space,
    )
    engine = pipeline.engines.kg
    with _temporary_namespace(engine, namespaces.curated_kg_space):
        nodes = engine.read.get_nodes(ids=[promoted_id])
    assert len(nodes) == 1
    assert nodes[0].metadata["visibility"] == "group"
    assert list(nodes[0].metadata["shared_with_groups"]) == [
        "workspace:demo:readers",
        "workspace:demo:editors",
    ]
