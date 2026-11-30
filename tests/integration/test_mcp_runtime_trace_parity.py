from __future__ import annotations

import subprocess
from typing import Any

import pytest

from tests._helpers.mcp_http import McpHttpClient

COMPOSE_FILE = "compose.interop.yml"
PORTS = {"python": 18765, "rust": 18780}


def _compose(*args: str, check: bool = True) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["docker", "compose", "-f", COMPOSE_FILE, *args],
        check=check,
        capture_output=True,
        text=True,
    )


@pytest.fixture(scope="class")
def trace_containers():
    _compose("down", "-v", "--remove-orphans", check=False)
    try:
        _compose("up", "-d", "--build")
        urls = {
            label: f"http://127.0.0.1:{port}/mcp"
            for label, port in PORTS.items()
        }
        for url in urls.values():
            McpHttpClient(url).wait_until_ready(timeout=90)
        yield urls
    finally:
        logs = _compose("logs", "--no-color", check=False)
        if logs.stdout.strip():
            print(logs.stdout)
        _compose("down", "-v", "--remove-orphans", check=False)


def _result(response: dict[str, Any]) -> dict[str, Any]:
    payload = response["payload"]
    return payload.get("result", payload)


def _structured(response: dict[str, Any]) -> dict[str, Any]:
    result = _result(response)
    structured = result.get("structuredContent", result)
    assert isinstance(structured, dict)
    return structured


@pytest.mark.integration
@pytest.mark.docker
class TestMcpRuntimeTraceParity:
    def test_success_trace_has_runtime_request_run_and_tool(self, trace_containers):
        for label, url in trace_containers.items():
            client = McpHttpClient(url)
            client.initialize("2025-11-25")
            response = client.call_tool(
                "ingest",
                {
                    "workspace_id": "trace-ws",
                    "source_uri": f"https://example.com/{label}-trace.md",
                    "title": "Trace parity source",
                    "raw_text": "trace parity evidence",
                },
                call_id=101,
            )
            result = _result(response)
            assert result["isError"] is False
            structured = _structured(response)
            assert structured["runtime"] == label
            assert structured["command"] == "ingest"
            assert structured["workspace_id"] == "trace-ws"
            assert structured["request_id"] == 101
            assert structured["trace_id"]
            assert structured["run_id"]
            assert structured["persistence_outcome"] == "committed"

    def test_denial_trace_does_not_hide_failure(self, trace_containers):
        for label, url in trace_containers.items():
            client = McpHttpClient(url)
            client.initialize("2025-11-25")
            response = client.call_tool(
                "nonexistent_tool_xyz",
                {},
                call_id=102,
            )
            result = _result(response)
            assert result.get("error") is not None or result.get("isError") is True
            structured = result.get("structuredContent")
            if isinstance(structured, dict):
                assert structured["runtime"] == label
                assert structured["request_id"] == 102
                assert structured["persistence_outcome"] == "failed"

    def test_persistence_failure_does_not_hide_failure(self, trace_containers):
        for label, url in trace_containers.items():
            client = McpHttpClient(url)
            client.initialize("2025-11-25")
            response = client.call_tool(
                "ingest",
                {"workspace_id": "trace-ws"},
                call_id=103,
            )
            result = _result(response)
            assert result.get("error") is not None or result.get("isError") is True
            structured = result.get("structuredContent")
            if isinstance(structured, dict):
                assert structured["runtime"] == label
                assert structured["request_id"] == 103
                assert structured["persistence_outcome"] == "failed"

    def test_cross_workspace_trace_isolation(self, trace_containers):
        client = McpHttpClient(trace_containers["rust"])
        client.initialize("2025-11-25")
        response = client.call_tool(
            "search",
            {"workspace_id": "other-ws", "query_text": "trace parity evidence"},
            call_id=104,
        )
        structured = _structured(response)
        assert structured["count"] == 0
        assert structured["workspace_id"] == "other-ws"
        assert structured["runtime"] == "rust"

    def test_trace_runtime_label_matches_selection(self, trace_containers):
        for label, url in trace_containers.items():
            client = McpHttpClient(url)
            client.initialize("2025-11-25")
            response = client.call_tool(
                "status",
                {"workspace_id": "trace-ws"},
                call_id=105,
            )
            structured = _structured(response)
            assert structured["runtime"] == label
            assert structured["command"] == "status"
