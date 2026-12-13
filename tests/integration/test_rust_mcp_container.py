from __future__ import annotations

import json
import subprocess
import time
import urllib.request
import uuid

import anyio
import pytest
from mcp import ClientSession
from mcp.client.sse import sse_client
from mcp.client.streamable_http import streamable_http_client

from tests._helpers.mcp_http import McpHttpClient

IMAGE_NAME = "kogwistar-llm-wiki-rust-rmp-test"
MCP_PORT = 18781
WORKBENCH_PORT = 18784


@pytest.fixture(scope="class")
def rust_container():
    subprocess.run(
        ["docker", "build", "-f", "Dockerfile.rust", "-t", IMAGE_NAME, "."],
        check=True,
        capture_output=True,
        text=True,
    )
    result = subprocess.run(
        [
            "docker",
            "run",
            "-d",
            "--rm",
            "-p",
            f"{MCP_PORT}:8780",
            "-p",
            f"{WORKBENCH_PORT}:8765",
            IMAGE_NAME,
        ],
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


def _workbench_request(
    method: str, path: str, payload: dict | None = None
) -> tuple[int, dict]:
    body = json.dumps(payload).encode() if payload is not None else None
    request = urllib.request.Request(
        f"http://127.0.0.1:{WORKBENCH_PORT}{path}",
        data=body,
        method=method,
        headers={"Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(request, timeout=5) as response:
            return response.status, json.load(response)
    except urllib.error.HTTPError as response:
        return response.code, json.load(response)


@pytest.mark.integration
@pytest.mark.docker
class TestRustMcpContainer:
    def test_management_routes_are_live(self, rust_container):
        status, snapshot = _workbench_request("GET", "/api/settings?workspace_id=ws")
        assert status == 200
        assert snapshot["effective"]["workspace_id"] == "ws"
        status, updated = _workbench_request(
            "POST", "/api/settings/desired", {"workspace_id": "ws", "settings": {"parser_model": "gpt-5-mini"}}
        )
        assert status == 200
        assert updated["restart_required"] is True
        status, models = _workbench_request("GET", "/api/models?role=parser")
        assert status == 200
        assert models["role"] == "parser"
        status, preview = _workbench_request("GET", "/api/compose/preview?workspace_id=ws&mode=text-only")
        assert status == 200
        assert preview["valid"] is True
        status, checked = _workbench_request("POST", "/api/compose/check", {"yaml": preview["yaml"]})
        assert status == 200
        assert checked["valid"] is True
        status, address = _workbench_request("GET", "/api/address-book?workspace_id=ws")
        assert status == 200
        assert address["results"] == []
        status, pending = _workbench_request("GET", "/api/crosslink-groups/pending?workspace_id=ws")
        assert status == 200
        assert pending["groups"] == []
        status, _ = _workbench_request(
            "POST", "/api/multimodal/capture", {"workspace_id": "ws", "units": [{"view_id": "view-1", "modality": "text"}]}
        )
        assert status == 400
        status, _ = _workbench_request("GET", "/api/multimodal/status?workspace_id=ws")
        assert status == 400

    def test_workbench_write_path_routes_are_live(self, rust_container):
        status, capabilities = _workbench_request("GET", "/api/capabilities")
        assert status == 200
        assert capabilities["write_path"]["available"] is True
        assert capabilities["write_path"]["edge_grounding"] is True

        status, interaction = _workbench_request(
            "POST", "/api/interactions", {"workspace_id": "ws", "query_text": "hello"}
        )
        assert status == 202
        interaction_id = interaction["interaction_id"]
        status, stored = _workbench_request(
            "GET", f"/api/interactions?workspace_id=ws&interaction_id={interaction_id}"
        )
        assert status == 200
        assert stored["status"] == "pending"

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
                            "source_uri": "https://example.com/rmp-rust.md",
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


    def test_legacy_sse_client_completes_lifecycle(self, rust_container):
        _, url = rust_container
        sse_url = url.replace("/mcp", "/sse")

        async def exercise() -> None:
            async with sse_client(sse_url) as streams:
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
                        "status",
                        {"workspace_id": "rmp-rust"},
                    )
                    assert getattr(result, "isError", getattr(result, "is_error", False)) is False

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
        container_id, url = rust_container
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
        logs = subprocess.run(
            ["docker", "logs", container_id],
            check=False,
            capture_output=True,
            text=True,
        )
        log_output = logs.stdout + logs.stderr
        assert "mcp_trace runtime=rust" in log_output
        assert "request_id=3" in log_output
        assert structured["trace_id"] in log_output
        assert structured["run_id"] in log_output


    def test_auth_required_rejects_missing_and_wrong_bearer(self, rust_container):
        _, _ = rust_container
        name = f"rmp-rust-auth-{uuid.uuid4().hex}"
        port = 18782
        container_id = subprocess.run(
            [
                "docker",
                "run",
                "-d",
                "--name",
                name,
                "-p",
                f"{port}:8780",
                "-e",
                "LLM_WIKI_AUTH_MODE=static_token",
                "-e",
                "LLM_WIKI_MCP_AUTH_REQUIRED=true",
                "-e",
                "LLM_WIKI_MCP_TOKEN=expected-token",
                IMAGE_NAME,
            ],
            check=True,
            capture_output=True,
            text=True,
        ).stdout.strip()
        url = f"http://127.0.0.1:{port}/mcp"
        try:
            client = McpHttpClient(url)
            client.wait_until_ready(timeout=60)
            client.initialize("2025-11-25")
            with pytest.raises(RuntimeError, match="401"):
                client.call_tool("status", {"workspace_id": "auth-ws"})
            with pytest.raises(RuntimeError, match="401"):
                client.call_tool(
                    "status",
                    {"workspace_id": "auth-ws"},
                    authorization="Bearer wrong-token",
                )
            response = client.call_tool(
                "status",
                {"workspace_id": "auth-ws"},
                authorization="Bearer expected-token",
            )
            assert response["payload"]["result"]["isError"] is False
        finally:
            subprocess.run(
                ["docker", "rm", "-f", container_id],
                check=False,
                capture_output=True,
                text=True,
            )

    def test_ingest_survives_container_restart(self, rust_container):
        _, _ = rust_container
        name = f"rmp-rust-persistence-{uuid.uuid4().hex}"
        port = 18783
        container_id = subprocess.run(
            [
                "docker",
                "run",
                "-d",
                "--name",
                name,
                "-p",
                f"{port}:8780",
                "-e",
                "KOGWISTAR_DATA_DIR=/var/lib/llm-wiki",
                IMAGE_NAME,
            ],
            check=True,
            capture_output=True,
            text=True,
        ).stdout.strip()
        url = f"http://127.0.0.1:{port}/mcp"
        try:
            client = McpHttpClient(url)
            client.wait_until_ready(timeout=60)
            client.initialize("2025-11-25")
            ingest = client.call_tool(
                "ingest",
                {
                    "workspace_id": "persistent-ws",
                    "source_uri": "https://example.com/persistent.md",
                    "title": "Persistent source",
                    "raw_text": "persistent Rust container evidence",
                },
            )
            assert ingest["payload"]["result"]["isError"] is False
            source_document_id = ingest["payload"]["result"]["structuredContent"][
                "source_document_id"
            ]

            subprocess.run(
                ["docker", "stop", "-t", "10", container_id],
                check=True,
                capture_output=True,
                text=True,
            )
            subprocess.run(
                ["docker", "start", container_id],
                check=True,
                capture_output=True,
                text=True,
            )
            restarted = McpHttpClient(url)
            restarted.wait_until_ready(timeout=60)
            restarted.initialize("2025-11-25")
            source = restarted.call_tool(
                "source",
                {
                    "workspace_id": "persistent-ws",
                    "source_document_id": source_document_id,
                },
            )
            assert source["payload"]["result"]["structuredContent"]["found"] is True
        finally:
            subprocess.run(
                ["docker", "rm", "-f", container_id],
                check=False,
                capture_output=True,
                text=True,
            )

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
