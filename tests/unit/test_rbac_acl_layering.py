from __future__ import annotations

import json
from typing import cast

import pytest
from jose import jwt

from kogwistar_llm_wiki.agent.gateway import AgentGateway
from kogwistar_llm_wiki.agent.mcp_server import build_agent_mcp
from kogwistar_llm_wiki.agent.tool_policy import (
    END_USER_ALLOWED_TOOLS,
    authorize_tool,
)
from kogwistar_llm_wiki.configuration.identity import (
    IdentityError,
    authenticate_bearer,
    authorize,
)
from kogwistar_llm_wiki.configuration.workspace import (
    GraphSpace,
    WorkspaceNamespaces,
)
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


def test_end_user_tool_policy_allows_curated_reads_only() -> None:
    assert END_USER_ALLOWED_TOOLS == frozenset({"query", "search", "hypergraph_search"})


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
