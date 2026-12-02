from __future__ import annotations

import anyio
import httpx
import pytest
from mcp import ClientSession
from mcp.client.streamable_http import streamable_http_client
from mcp.shared.memory import create_client_server_memory_streams

from kogwistar_llm_wiki.agent.mcp_server import AgentMcpServer

pytestmark = pytest.mark.ci


class _Gateway:
    def __init__(self) -> None:
        self.calls: list[tuple[str, dict[str, object]]] = []

    def call_mcp_tool(self, name: str, arguments: dict[str, object]) -> dict[str, object]:
        self.calls.append((name, arguments))
        return {
            "tool": name,
            "workspace_id": arguments.get("workspace_id"),
            "ok": True,
        }


def _assert_trace_payload(
    payload: dict[str, object],
    *,
    command: str,
    workspace_id: str,
    persistence_outcome: str,
) -> None:
    assert payload["tool"] == command
    assert payload["workspace_id"] == workspace_id
    assert payload["runtime"] == "python"
    assert payload["command"] == command
    assert payload["request_id"] is not None
    assert isinstance(payload["trace_id"], str) and payload["trace_id"]
    assert isinstance(payload["run_id"], str) and payload["run_id"]
    assert payload["persistence_outcome"] == persistence_outcome


def test_official_mcp_server_completes_real_session_lifecycle() -> None:
    gateway = _Gateway()
    server = AgentMcpServer(gateway)

    async def exercise() -> None:
        async with (
            create_client_server_memory_streams() as (client_streams, server_streams),
            anyio.create_task_group() as task_group,
        ):
            task_group.start_soon(
                server.server.run,
                server_streams[0],
                server_streams[1],
                server.server.create_initialization_options(),
            )
            async with ClientSession(*client_streams) as client:
                init = await client.initialize()
                server_info = getattr(init, "serverInfo", None) or getattr(
                    init, "server_info", None
                )
                assert server_info is not None
                assert server_info.name == "llm-wiki"
                tools = await client.list_tools()
                names = {tool.name for tool in tools.tools}
                assert {"status", "maintain", "memory_recall"}.issubset(names)

                result = await client.call_tool("status", {"workspace_id": "demo"})
                assert getattr(result, "isError", getattr(result, "is_error", False)) is False
                payload = (
                    getattr(result, "structuredContent", None)
                    or getattr(result, "structured_content", None)
                )
                assert isinstance(payload, dict)
                _assert_trace_payload(
                    payload,
                    command="status",
                    workspace_id="demo",
                    persistence_outcome="not_applicable",
                )
                assert payload["ok"] is True
            task_group.cancel_scope.cancel()

    anyio.run(exercise)
    assert gateway.calls == [("status", {"workspace_id": "demo"})]


def test_official_mcp_streamable_http_round_trip(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("LLM_WIKI_AUTH_MODE", "static_token")
    monkeypatch.setenv("LLM_WIKI_MCP_AUTH_REQUIRED", "true")
    monkeypatch.setenv("LLM_WIKI_MCP_TOKEN", "test-token")
    gateway = _Gateway()
    server = AgentMcpServer(gateway)
    app = server._streamable_http_app("/mcp")

    async def exercise() -> None:
        async with app.router.lifespan_context(app), httpx.AsyncClient(
            headers={
                "Authorization": "Bearer test-token",
                "X-Trace-Id": "python-trace-test",
            },
            follow_redirects=True,
            transport=httpx.ASGITransport(app=app),
        ) as http_client, streamable_http_client(
            "http://testserver/mcp",
            http_client=http_client,
        ) as streams:
            read_stream, write_stream = streams[:2]
            async with ClientSession(read_stream, write_stream) as client:
                await client.initialize()
                result = await client.call_tool("status", {"workspace_id": "http-demo"})
                assert getattr(result, "isError", getattr(result, "is_error", False)) is False
                payload = (
                    getattr(result, "structuredContent", None)
                    or getattr(result, "structured_content", None)
                )
                assert isinstance(payload, dict)
                _assert_trace_payload(
                    payload,
                    command="status",
                    workspace_id="http-demo",
                    persistence_outcome="not_applicable",
                )
                assert payload["ok"] is True
                assert payload["trace_id"] == "python-trace-test"
                write_result = await client.call_tool(
                    "maintain", {"workspace_id": "http-demo", "topic": "mcp"}
                )
                assert getattr(
                    write_result, "isError", getattr(write_result, "is_error", False)
                ) is False
                write_payload = (
                    getattr(write_result, "structuredContent", None)
                    or getattr(write_result, "structured_content", None)
                )
                assert isinstance(write_payload, dict)
                _assert_trace_payload(
                    write_payload,
                    command="maintain",
                    workspace_id="http-demo",
                    persistence_outcome="not_persisted",
                )
                assert write_payload["ok"] is True
                assert write_payload["trace_id"] == "python-trace-test"

    anyio.run(exercise)
    assert gateway.calls == [
        ("status", {"workspace_id": "http-demo"}),
        ("maintain", {"workspace_id": "http-demo", "topic": "mcp"}),
    ]
