from __future__ import annotations

import json
import subprocess
import time
import uuid
from dataclasses import dataclass
from typing import Any

import anyio
import pytest
from mcp import ClientSession
from mcp.client.streamable_http import streamable_http_client

from tests._helpers.mcp_http import McpHttpClient

IMAGE_NAME = "kogwistar-llm-wiki-python-rmp-test"
MCP_PORT = 18764


@dataclass
class PythonContainer:
    container_id: str
    volume_name: str

    @property
    def url(self) -> str:
        return f"http://127.0.0.1:{MCP_PORT}/mcp"

    def stop(self) -> None:
        logs = subprocess.run(
            ["docker", "logs", self.container_id],
            check=False,
            capture_output=True,
            text=True,
        )
        if logs.stdout.strip():
            print(logs.stdout)
        subprocess.run(
            ["docker", "stop", "-t", "10", self.container_id],
            check=False,
            capture_output=True,
            text=True,
        )
        subprocess.run(
            ["docker", "rm", "-f", self.container_id],
            check=False,
            capture_output=True,
            text=True,
        )

    def start(self) -> None:
        result = subprocess.run(
            [
                "docker",
                "run",
                "-d",
                "-p",
                f"{MCP_PORT}:8780",
                "--mount",
                f"source={self.volume_name},target=/var/lib/llm-wiki",
                "-e",
                "KOGWISTAR_LLM_WIKI_RUST=python",
                "-e",
                "LLM_WIKI_AUTH_MODE=disabled",
                IMAGE_NAME,
                "llm-wiki",
                "mcp",
                "--transport",
                "streamable-http",
                "--port",
                "8780",
                "--host",
                "0.0.0.0",
                "--workspace",
                "rmp-python",
            ],
            check=True,
            capture_output=True,
            text=True,
        )
        self.container_id = result.stdout.strip()
        try:
            McpHttpClient(self.url).wait_until_ready(timeout=90)
            _wait_until_healthy(self.container_id)
        except Exception as error:
            state = subprocess.run(
                [
                    "docker",
                    "inspect",
                    "--format",
                    "{{.State.Status}} {{.State.ExitCode}} {{.State.Error}}",
                    self.container_id,
                ],
                check=False,
                capture_output=True,
                text=True,
            )
            logs = subprocess.run(
                ["docker", "logs", self.container_id],
                check=False,
                capture_output=True,
                text=True,
            )
            raise RuntimeError(
                f"Python MCP container failed to start: {state.stdout.strip()}\n"
                f"{logs.stdout}{logs.stderr}"
            ) from error


@pytest.fixture(scope="class")
def python_container():
    subprocess.run(
        ["docker", "build", "-f", "Dockerfile", "-t", IMAGE_NAME, "."],
        check=True,
        capture_output=True,
        text=True,
    )
    volume_name = f"kogwistar-llm-wiki-python-rmp-{uuid.uuid4().hex}"
    subprocess.run(
        ["docker", "volume", "create", volume_name],
        check=True,
        capture_output=True,
        text=True,
    )
    subprocess.run(
        [
            "docker",
            "run",
            "--rm",
            "--user",
            "0",
            "--entrypoint",
            "chown",
            "--volume",
            f"{volume_name}:/var/lib/llm-wiki",
            IMAGE_NAME,
            "-R",
            "10001:10001",
            "/var/lib/llm-wiki",
        ],
        check=True,
        capture_output=True,
        text=True,
    )
    container = PythonContainer(container_id="", volume_name=volume_name)
    try:
        container.start()
        yield container
    finally:
        container.stop()
        subprocess.run(
            ["docker", "volume", "rm", "-f", volume_name],
            check=False,
            capture_output=True,
            text=True,
        )


def _wait_until_healthy(container_id: str, *, timeout: float = 45.0) -> None:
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


def _structured(response: dict[str, Any]) -> dict[str, Any]:
    payload = response["payload"]
    result = payload.get("result", payload)
    structured = result.get("structuredContent", result)
    assert isinstance(structured, dict)
    return structured


@pytest.mark.integration
@pytest.mark.docker
class TestPythonMcpContainer:
    def test_official_mcp_2_client_completes_lifecycle(self, python_container):
        async def exercise() -> None:
            async with streamable_http_client(python_container.url) as streams:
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
                    result = await client.call_tool("status", {"workspace_id": "rmp-python"})
                    assert getattr(result, "isError", getattr(result, "is_error", False)) is False
                    payload = (
                        getattr(result, "structuredContent", None)
                        or getattr(result, "structured_content", None)
                    )
                    assert isinstance(payload, dict)
                    assert payload["runtime"] == "python"
                    assert payload["command"] == "status"
                    assert payload["workspace_id"] == "rmp-python"

        anyio.run(exercise)

    @pytest.mark.parametrize("protocol_version", ["2024-11-05", "2025-11-25"])
    def test_legacy_and_current_handshake_versions_are_supported(
        self, python_container, protocol_version
    ):
        client = McpHttpClient(python_container.url)
        response = client.initialize(protocol_version)
        result = response["payload"]["result"]
        assert result["protocolVersion"] == protocol_version
        assert response["headers"].get("mcp-session-id")

    def test_ingest_survives_container_restart_on_persistent_volume(
        self, python_container
    ):
        client = McpHttpClient(python_container.url)
        client.initialize("2025-11-25")
        ingest = client.call_tool(
            "ingest",
            {
                "workspace_id": "rmp-python",
                "source_uri": "https://example.com/rmp-persistence.md",
                "title": "RMP persistence",
                "raw_text": "persistent MCP container evidence",
            },
        )
        assert ingest["payload"]["result"]["isError"] is False
        source_document_id = _structured(ingest)["artifacts"]["source_document_id"]
        python_container.stop()
        python_container.start()
        restarted = McpHttpClient(python_container.url)
        restarted.initialize("2025-11-25")
        source = restarted.call_tool(
            "source",
            {
                "workspace_id": "rmp-python",
                "source_document_id": source_document_id,
            },
        )
        payload = _structured(source)
        assert payload["exists"] is True, json.dumps(source, indent=2)
