"""Frozen batch for the MCP ``curation_guideline`` tool write path.

Freezes the published tool contract (schema, write scope, catalog registration)
and the gateway behaviour for get/set/clear against a real
``CurationGuidelineStore``. Rust live injection stays deferred; this batch only
covers the Python gateway/MCP surface.
"""

from __future__ import annotations

import asyncio

import pytest

from kogwistar_llm_wiki.agent.gateway import AgentGateway
from kogwistar_llm_wiki.agent.mcp_server import (
    READ_TOOL_NAMES,
    _tool_specs,
    build_agent_mcp,
)
from kogwistar_llm_wiki.curation_guideline import (
    CurationGuidelineStore,
    compute_guideline_digest,
)


class _FakeApi:
    """Minimal host object; the curation handler never touches the API."""


def _gateway(tmp_path) -> AgentGateway:
    return AgentGateway(
        _FakeApi(),  # type: ignore[arg-type]
        curation_guideline_store=CurationGuidelineStore(tmp_path),
    )


# --- published contract --------------------------------------------------


def test_curation_guideline_tool_spec_is_published_with_frozen_schema() -> None:
    specs = {name: (description, schema) for name, description, schema in _tool_specs()}
    assert "curation_guideline" in specs
    description, schema = specs["curation_guideline"]
    assert description
    assert schema["additionalProperties"] is False
    properties = schema["properties"]
    assert properties["workspace_id"]["type"] == "string"
    assert properties["operation"]["enum"] == ["get", "set", "clear"]
    assert properties["operation"]["default"] == "get"
    assert properties["guideline"]["anyOf"] == [
        {"type": "string"},
        {"type": "null"},
    ]
    assert "extraction_guideline" in properties
    assert "curation_guideline" in properties
    assert "salience" in properties
    assert "demote" in properties
    assert properties["version"]["anyOf"] == [
        {"type": "integer"},
        {"type": "null"},
    ]
    assert schema["required"] == ["workspace_id"]
    # The tool mutates workspace state, so it stays out of the read scope.
    assert "curation_guideline" not in READ_TOOL_NAMES


def test_gateway_catalog_includes_curation_guideline_tool() -> None:
    gateway = AgentGateway(_FakeApi())  # type: ignore[arg-type]
    names = gateway.mcp_tool_names()
    assert "curation_guideline" in names
    assert set(names) == set(gateway.mcp_tool_descriptions())


# --- gateway behaviour ----------------------------------------------------


def test_mcp_set_returns_digest_and_store_reads_it_back(tmp_path) -> None:
    gateway = _gateway(tmp_path)
    result = gateway.call_mcp_tool(
        "curation_guideline",
        {
            "workspace_id": "ws-a",
            "operation": "set",
            "guideline": "Prefer process concepts.",
        },
    )
    assert result["operation"] == "set"
    assert result["present_before"] is False
    payload = result["guideline"]
    assert payload is not None
    assert payload["guideline_digest"] == compute_guideline_digest(
        guideline="Prefer process concepts.", orientation_hints=None, version=1
    )
    stored = CurationGuidelineStore(tmp_path).read("ws-a")
    assert stored is not None
    assert stored.guideline == "Prefer process concepts."


def test_mcp_get_reports_absent_then_stored_guideline(tmp_path) -> None:
    gateway = _gateway(tmp_path)
    absent = gateway.call_mcp_tool("curation_guideline", {"workspace_id": "ws-a"})
    assert absent["operation"] == "get"
    assert absent["present"] is False
    assert absent["guideline"] is None
    gateway.call_mcp_tool(
        "curation_guideline",
        {
            "workspace_id": "ws-a",
            "operation": "set",
            "guideline": "Shared text.",
            "salience": ["process"],
        },
    )
    present = gateway.call_mcp_tool(
        "curation_guideline", {"workspace_id": "ws-a", "operation": "get"}
    )
    assert present["present"] is True
    payload = present["guideline"]
    assert payload is not None
    assert payload["guideline"] == "Shared text."
    assert payload["orientation_hints"]["salience"] == ["process"]


def test_mcp_clear_removes_guideline(tmp_path) -> None:
    gateway = _gateway(tmp_path)
    gateway.call_mcp_tool(
        "curation_guideline",
        {"workspace_id": "ws-a", "operation": "set", "guideline": "Text."},
    )
    result = gateway.call_mcp_tool(
        "curation_guideline", {"workspace_id": "ws-a", "operation": "clear"}
    )
    assert result["operation"] == "clear"
    assert result["present_before"] is True
    assert result["guideline"] is None
    assert CurationGuidelineStore(tmp_path).read("ws-a") is None


def test_mcp_set_requires_store_and_workspace_id(tmp_path) -> None:
    without_store = AgentGateway(_FakeApi())  # type: ignore[arg-type]
    with pytest.raises(ValueError, match="store"):
        without_store.call_mcp_tool(
            "curation_guideline",
            {"workspace_id": "ws-a", "operation": "set", "guideline": "Text."},
        )
    gateway = _gateway(tmp_path)
    with pytest.raises(ValueError, match="workspace_id"):
        gateway.call_mcp_tool(
            "curation_guideline", {"operation": "set", "guideline": "Text."}
        )
    with pytest.raises(ValueError, match="operation"):
        gateway.call_mcp_tool(
            "curation_guideline",
            {"workspace_id": "ws-a", "operation": "delete", "guideline": "Text."},
        )


def test_mcp_set_is_scoped_to_write_and_enforces_workspace_isolation(
    tmp_path,
) -> None:
    gateway = _gateway(tmp_path)
    gateway.call_mcp_tool(
        "curation_guideline",
        {"workspace_id": "ws-a", "operation": "set", "guideline": "Text for A."},
    )
    store = CurationGuidelineStore(tmp_path)
    assert store.read("ws-b") is None
    other = gateway.call_mcp_tool(
        "curation_guideline", {"workspace_id": "ws-b", "operation": "get"}
    )
    assert other["present"] is False


def test_mcp_set_rejects_blank_guideline(tmp_path) -> None:
    gateway = _gateway(tmp_path)
    with pytest.raises(ValueError, match="blank"):
        gateway.call_mcp_tool(
            "curation_guideline",
            {"workspace_id": "ws-a", "operation": "set", "guideline": "   "},
        )
    assert CurationGuidelineStore(tmp_path).read("ws-a") is None


def test_mcp_server_dispatch_returns_tool_result(tmp_path) -> None:
    mcp = build_agent_mcp(_gateway(tmp_path))
    tools = asyncio.run(mcp.list_tools())
    assert {tool.name for tool in tools} >= {"curation_guideline"}
    result = asyncio.run(
        mcp.call_tool(
            "curation_guideline",
            {
                "workspace_id": "ws-a",
                "operation": "set",
                "guideline": "Dispatched guideline.",
            },
        )
    )
    assert result.is_error is not True
    assert CurationGuidelineStore(tmp_path).read("ws-a") is not None

