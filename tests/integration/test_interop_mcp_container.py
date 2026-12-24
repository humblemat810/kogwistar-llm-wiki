from __future__ import annotations

import subprocess
from typing import Any

import pytest

from tests._helpers.mcp_http import McpHttpClient

COMPOSE_FILE = "compose.interop.yml"
PYTHON_PORT = 18765
RUST_PORT = 18780


def _compose(*args: str, check: bool = True) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["docker", "compose", "-f", COMPOSE_FILE, *args],
        check=check,
        capture_output=True,
        text=True,
    )


@pytest.fixture(scope="class")
def interop_containers():
    _compose("down", "-v", "--remove-orphans", check=False)
    try:
        _compose("up", "-d", "--build")
        python_url = f"http://127.0.0.1:{PYTHON_PORT}/mcp"
        rust_url = f"http://127.0.0.1:{RUST_PORT}/mcp"
        McpHttpClient(python_url).wait_until_ready(timeout=90)
        McpHttpClient(rust_url).wait_until_ready(timeout=60)
        yield {
            "python": python_url,
            "rust": rust_url,
        }
    finally:
        logs = _compose("logs", "--no-color", check=False)
        if logs.stdout.strip():
            print(logs.stdout)
        _compose("down", "-v", "--remove-orphans", check=False)


def _structured(response: dict[str, Any]) -> dict[str, Any]:
    result = response["payload"]["result"]
    structured = result["structuredContent"]
    assert isinstance(structured, dict)
    return structured


@pytest.mark.integration
@pytest.mark.docker
class TestInteropMcpContainer:
    def test_compose_declares_only_python_and_rust_runtimes(self, interop_containers):
        services = _compose("config", "--services").stdout.split()
        assert sorted(services) == ["python-mcp", "rust-mcp"]
        python_env = _compose(
            "exec",
            "-T",
            "python-mcp",
            "sh",
            "-c",
            'printf %s "$KOGWISTAR_LLM_WIKI_RUST"',
        ).stdout.strip()
        rust_env = _compose(
            "exec",
            "-T",
            "rust-mcp",
            "sh",
            "-c",
            'printf %s "$KOGWISTAR_LLM_WIKI_RUST"',
        ).stdout.strip()
        assert python_env == "python"
        assert rust_env == "rust"

    def test_both_runtimes_negotiate_legacy_and_current_protocols(
        self, interop_containers
    ):
        for url in (interop_containers["python"], interop_containers["rust"]):
            for protocol_version in ("2024-11-05", "2025-11-25"):
                client = McpHttpClient(url)
                response = client.initialize(protocol_version)
                assert response["payload"]["result"]["protocolVersion"] == protocol_version
                assert response["headers"].get("mcp-session-id")

    def test_rust_tool_surface_is_a_python_subset_except_curation_guideline(
        self, interop_containers
    ):
        tool_names: dict[str, list[str]] = {}
        for label in ("python", "rust"):
            client = McpHttpClient(interop_containers[label])
            client.initialize("2025-11-25")
            response = client.list_tools()
            tools = response["payload"]["result"]["tools"]
            tool_names[label] = sorted(tool["name"] for tool in tools)
        # The curation-guideline write path is Python-only until the Rust
        # live prompt seam lands; the Rust surface stays a strict subset.
        assert len(tool_names["rust"]) == 18
        assert len(tool_names["python"]) == 19
        assert set(tool_names["python"]) - set(tool_names["rust"]) == {
            "curation_guideline"
        }
        assert set(tool_names["rust"]) <= set(tool_names["python"])

    def test_seam_payload_and_trace_contract_match(self, interop_containers):
        payloads: dict[str, dict[str, Any]] = {}
        boundary_crossings = 0
        for label in ("python", "rust"):
            client = McpHttpClient(interop_containers[label])
            client.initialize("2025-11-25")
            response = client.call_tool(
                "status",
                {"workspace_id": "rmp-interop"},
                call_id=41,
                extra_headers={"X-Trace-Id": "rmp-interop-trace"},
            )
            boundary_crossings += 1
            payload = _structured(response)
            payloads[label] = payload
            assert payload["runtime"] == label
            assert payload["command"] == "status"
            assert payload["workspace_id"] == "rmp-interop"
            assert payload["request_id"] == 41
            assert payload["trace_id"] == "rmp-interop-trace"
            assert payload["persistence_outcome"] == "not_applicable"
        trace_keys = {
            "runtime",
            "command",
            "workspace_id",
            "request_id",
            "trace_id",
            "run_id",
            "persistence_outcome",
        }
        assert trace_keys <= set(payloads["python"])
        assert trace_keys <= set(payloads["rust"])
        assert boundary_crossings == 2

    def test_each_container_contains_only_its_selected_runtime(self, interop_containers):
        python_processes = _compose(
            "exec",
            "-T",
            "python-mcp",
            "sh",
            "-c",
            'ls /proc/*/cmdline 2>/dev/null | while read f; do cat "$f" 2>/dev/null; done',
        ).stdout.lower()
        rust_processes = _compose(
            "exec",
            "-T",
            "rust-mcp",
            "sh",
            "-c",
            'ls /proc/*/cmdline 2>/dev/null | while read f; do cat "$f" 2>/dev/null; done',
        ).stdout.lower()
        assert "python" in python_processes
        assert "mcp-server" in rust_processes
        assert "python" not in rust_processes
