"""RMP-09: Rust MCP container integration test.

Requires Docker. Builds the Rust image, starts it, verifies MCP session,
and confirms no Python process is running (pure Rust mode).
"""

import json
import subprocess
import time
import urllib.request

import pytest

IMAGE_NAME = "kogwistar-llm-wiki-rust-test"
MCP_PORT = 18781


@pytest.mark.integration
@pytest.mark.docker
class TestRustMcpContainer:
    """RMP-09: Rust container serves MCP without Python fallback."""

    @pytest.fixture(scope="class")
    def container(self, request):
        """Build and start the Rust container, tear down after tests."""
        subprocess.run(
            ["docker", "build", "-f", "Dockerfile.rust", "-t", IMAGE_NAME, "."],
            check=True,
            capture_output=True,
        )
        container_id = subprocess.run(
            ["docker", "run", "-d", "--rm", "-p", f"{MCP_PORT}:8780", IMAGE_NAME],
            check=True,
            capture_output=True,
            text=True,
        ).stdout.strip()
        time.sleep(2)
        yield container_id
        subprocess.run(["docker", "stop", container_id], capture_output=True)

    def test_mcp_initialize_round_trip(self, container):
        """Rust container responds to MCP initialize over HTTP."""
        body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})
        req = urllib.request.Request(
            f"http://127.0.0.1:{MCP_PORT}/mcp",
            data=body.encode(),
            headers={"Content-Type": "application/json"},
        )
        response = json.loads(urllib.request.urlopen(req, timeout=10).read())
        assert response["result"]["serverInfo"]["name"] == "llm-wiki"

    def test_mcp_tools_list_returns_18_tools(self, container):
        """Rust container exposes the same 18-tool surface as Python."""
        body = json.dumps({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
        req = urllib.request.Request(
            f"http://127.0.0.1:{MCP_PORT}/mcp",
            data=body.encode(),
            headers={"Content-Type": "application/json"},
        )
        response = json.loads(urllib.request.urlopen(req, timeout=10).read())
        tools = response["result"]["tools"]
        assert len(tools) == 18

    def test_no_python_process_in_container(self, container):
        """Pure Rust container must not have Python running."""
        result = subprocess.run(
            ["docker", "exec", container, "sh", "-c",
             "ls /proc/*/cmdline 2>/dev/null | while read f; do cat \"$f\" 2>/dev/null; done"],
            capture_output=True,
            text=True,
        )
        assert "python" not in result.stdout.lower(), \
            "Rust container must not run Python"