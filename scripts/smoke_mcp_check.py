from __future__ import annotations

import json
import sys
import urllib.error
import urllib.request
from typing import Any


def mcp_call(
    url: str,
    method: str,
    params: dict[str, Any],
    call_id: int,
    session_id: str | None = None,
) -> tuple[dict[str, Any], str | None]:
    body = json.dumps(
        {"jsonrpc": "2.0", "id": call_id, "method": method, "params": params}
    ).encode()
    headers = {
        "Content-Type": "application/json",
        "Accept": "application/json, text/event-stream",
    }
    if session_id:
        headers["Mcp-Session-Id"] = session_id
    request = urllib.request.Request(url, data=body, headers=headers)
    response = urllib.request.urlopen(request, timeout=15)
    raw = response.read().decode()
    content_type = response.headers.get("Content-Type", "")
    if "text/event-stream" in content_type or raw.startswith("data:"):
        for line in raw.splitlines():
            if line.startswith("data: "):
                decoded = json.loads(line[6:])
                return decoded, response.headers.get("Mcp-Session-Id")
        raise ValueError(f"No data line in SSE response: {raw!r}")
    decoded = json.loads(raw)
    return decoded, response.headers.get("Mcp-Session-Id")


def mcp_notify(url: str, method: str, session_id: str | None = None) -> None:
    body = json.dumps({"jsonrpc": "2.0", "method": method, "params": {}}).encode()
    headers = {
        "Content-Type": "application/json",
        "Accept": "application/json, text/event-stream",
    }
    if session_id:
        headers["Mcp-Session-Id"] = session_id
    request = urllib.request.Request(url, data=body, headers=headers)
    urllib.request.urlopen(request, timeout=15).read()


def main() -> None:
    url = sys.argv[1]
    expected_tools = int(sys.argv[2]) if len(sys.argv) > 2 else 18
    expected_runtime = sys.argv[3] if len(sys.argv) > 3 else None
    protocol_version = sys.argv[4] if len(sys.argv) > 4 else "2024-11-05"
    init_params = {
        "protocolVersion": protocol_version,
        "capabilities": {},
        "clientInfo": {"name": "smoke-check", "version": "1.0.0"},
    }
    init, session_id = mcp_call(url, "initialize", init_params, 1)
    server_info = init.get("result", {}).get("serverInfo", {})
    if server_info.get("name") != "llm-wiki":
        print("FAIL: serverInfo.name =", server_info.get("name"))
        raise SystemExit(1)
    if not session_id:
        print("FAIL: initialize did not return Mcp-Session-Id")
        raise SystemExit(1)
    mcp_notify(url, "notifications/initialized", session_id)
    print(f"MCP initialize OK: protocol={protocol_version} session={session_id}")
    tools, _ = mcp_call(url, "tools/list", {}, 2, session_id)
    count = len(tools.get("result", {}).get("tools", []))
    if count != expected_tools:
        print("FAIL: tools/list count =", count)
        raise SystemExit(1)
    print("tools/list OK:", count, "tools")
    called, _ = mcp_call(
        url,
        "tools/call",
        {"name": "status", "arguments": {"workspace_id": "smoke-workspace"}},
        3,
        session_id,
    )
    result = called.get("result", {})
    if result.get("isError") is True:
        print("FAIL: tools/call status error =", result)
        raise SystemExit(1)
    structured = result.get("structuredContent", result)
    if expected_runtime and structured.get("runtime") != expected_runtime:
        print("FAIL: runtime =", structured.get("runtime"))
        raise SystemExit(1)
    print("tools/call OK: runtime=", structured.get("runtime"))
    print("PASS")


if __name__ == "__main__":
    try:
        main()
    except urllib.error.HTTPError as error:
        print(f"FAIL: MCP HTTP {error.code}: {error.read().decode(errors='replace')}")
        raise SystemExit(1) from error
