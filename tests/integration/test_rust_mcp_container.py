from __future__ import annotations

import subprocess
import time
import anyio
import pytest
from mcp import ClientSession
from mcp.client.streamable_http import streamable_http_client

from tests._helpers.mcp_http import McpHttpClient

IMAGE_NAME = "kogwistar-llm-wiki-rust-rmp-test"
MCP_PORT = 18781


@pytest.fixture(scope="class")
def rust_container():
    subprocess.run(
        ["docker", "build", "-f", "Dockerfile.rust", "-t", IMAGE_NAME, "."],
        check=True,
        capture_output=True,
        text=True,
    )
    result = subprocess.run(
        ["docker", "run", "-d", "--rm", "-p", f"{MCP_PORT}:8780", IMAGE_NAME],
        check=True,
        capture_output=True,
        text=True,
    )
    container_id = result.stdout.strip()
    url = f"http://127.0.0.1:{MCP_PORT}/mcp"
    try:
        McpHttpClient(url).wait_until_ready(timeout=60)
        _wait_until_healthy(container_id)
        yield container_id, url
    finally:
        logs = subprocess.run(
            ["docker", "logs", container_id],
            check=False,
            capture_output=True,
            text=True,
        )
        if logs.stdout.strip():
            print(logs.stdout)
        subprocess.run(
            ["docker", "stop", "-t", "10", container_id],
            check=False,
            capture_output=True,
            text=True,
        )


def _wait_until_healthy(container_id: str, *, timeout: float = 30.0) -> None:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = subprocess.run(
            ["docker", "inspect", "--format", "{{.State.Health.Status}}", container_id],
            check=False,
            capture_output=True,
            text=True,
        )
        if result.stdout.strip() == "healthy":
            return
        time.sleep(1)
    raise RuntimeError(f"Container {container_id} did not become healthy")


@pytest.mark.integration
@pytest.mark.docker
class TestRustMcpContainer:
    def test_official_mcp_2_client_completes_lifecycle(self, rust_container):
        _, url = rust_container

        async def exercise() -> None:
            async with streamable_http_client(url) as streams:
                read_stream, write_stream = streams[:2]
                async with ClientSession(read_stream, write_stream) as client:
                    initialization = await client.initialize()
                    server_info = getattr(initialization, "serverInfo", None) or getattr(
                        initialization, "server_info", None
                    )
                    assert server_info is not None
                    assert server_info.name == "llm-wiki"
                    tools = await client.list_tools()
                    assert len(tools.tools) == 18
                    result = await client.call_tool(
                        "ingest",
                        {
                            "workspace_id": "rmp-rust",
                            "source_uri": "file:///rmp-rust.md",
                            "title": "RMP Rust",
                            "raw_text": "rust container evidence",
                        },
                    )
                    assert getattr(result, "isError", getattr(result, "is_error", False)) is False
                    payload = (
                        getattr(result, "structuredContent", None)
                        or getattr(result, "structured_content", None)
                    )
                    assert isinstance(payload, dict)
                    assert payload["runtime"] == "rust"
                    assert payload["command"] == "ingest"
                    assert payload["workspace_id"] == "rmp-rust"

        anyio.run(exercise)

    @pytest.mark.parametrize("protocol_version", ["2024-11-05", "2025-11-25"])
    def test_legacy_and_current_handshake_versions_are_supported(
        self, rust_container, protocol_version
    ):
        _, url = rust_container
        client = McpHttpClient(url)
        response = client.initialize(protocol_version)
        assert response["payload"]["result"]["protocolVersion"] == protocol_version
        assert response["headers"].get("mcp-session-id")

    def test_trace_fields_survive_container_transport(self, rust_container):
        _, url = rust_container
        client = McpHttpClient(url)
        client.initialize("2025-11-25")
        response = client.call_tool(
            "search",
            {"workspace_id": "rmp-rust", "query_text": "rust container evidence"},
        )
        result = response["payload"]["result"]
        structured = result["structuredContent"]
        assert structured["runtime"] == "rust"
        assert structured["command"] == "search"
        assert structured["workspace_id"] == "rmp-rust"
        assert structured["persistence_outcome"] == "not_applicable"

    def test_no_python_process_in_container(self, rust_container):
        container_id, _ = rust_container
        result = subprocess.run(
            [
                "docker",
                "exec",
                container_id,
                "sh",
                "-c",
                'ls /proc/*/cmdline 2>/dev/null | while read f; do cat "$f" 2>/dev/null; done',
            ],
            capture_output=True,
            text=True,
        )
        assert "python" not in result.stdout.lower()
