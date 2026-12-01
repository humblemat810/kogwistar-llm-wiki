from __future__ import annotations

import json
import time
import urllib.error
import urllib.request
from typing import Any


class McpHttpClient:
    def __init__(self, url: str, *, timeout: float = 15.0) -> None:
        self.url = url
        self.timeout = timeout
        self.session_id: str | None = None

    def request(
        self,
        method: str,
        params: dict[str, Any],
        *,
        call_id: int | str = 1,
        session_id: str | None | object = ...,
        protocol_version: str | None = None,
        authorization: str | None = None,
        extra_headers: dict[str, str] | None = None,
        accept: str | None = "application/json, text/event-stream",
        content_type: str | None = "application/json",
    ) -> dict[str, Any]:
        body = json.dumps(
            {"jsonrpc": "2.0", "id": call_id, "method": method, "params": params}
        ).encode()
        headers: dict[str, str] = {}
        if accept is not None:
            headers["Accept"] = accept
        if content_type is not None:
            headers["Content-Type"] = content_type
        effective_session_id = self.session_id if session_id is ... else session_id
        if effective_session_id:
            headers["Mcp-Session-Id"] = str(effective_session_id)
        if protocol_version:
            headers["MCP-Protocol-Version"] = protocol_version
        if authorization:
            headers["Authorization"] = authorization
        if extra_headers:
            headers.update(extra_headers)
        request = urllib.request.Request(self.url, data=body, headers=headers)
        try:
            response = urllib.request.urlopen(request, timeout=self.timeout)
        except urllib.error.HTTPError as error:
            raw = error.read().decode(errors="replace")
            raise RuntimeError(f"MCP HTTP {error.code} for {method}: {raw}") from error
        raw = response.read().decode()
        response_headers = {key.lower(): value for key, value in response.headers.items()}
        session_id = response_headers.get("mcp-session-id")
        if session_id:
            self.session_id = session_id
        return {
            "status": response.status,
            "headers": response_headers,
            "payload": _decode_payload(raw, response_headers.get("content-type", "")),
        }

    def initialize(self, protocol_version: str = "2024-11-05") -> dict[str, Any]:
        response = self.request(
            "initialize",
            {
                "protocolVersion": protocol_version,
                "capabilities": {},
                "clientInfo": {"name": "llm-wiki-rmp-test", "version": "1.0.0"},
            },
            session_id=None,
        )
        self.notification("notifications/initialized")
        return response

    def notification(
        self, method: str, params: dict[str, Any] | None = None
    ) -> dict[str, Any]:
        body = json.dumps(
            {"jsonrpc": "2.0", "method": method, "params": params or {}}
        ).encode()
        headers = {
            "Accept": "application/json, text/event-stream",
            "Content-Type": "application/json",
        }
        if self.session_id:
            headers["Mcp-Session-Id"] = self.session_id
        request = urllib.request.Request(self.url, data=body, headers=headers)
        response = urllib.request.urlopen(request, timeout=self.timeout)
        raw = response.read().decode()
        response_headers = {key.lower(): value for key, value in response.headers.items()}
        return {
            "status": response.status,
            "headers": response_headers,
            "payload": _decode_payload(raw, response_headers.get("content-type", "")),
        }

    def list_tools(self, *, call_id: int | str = 2) -> dict[str, Any]:
        return self.request("tools/list", {}, call_id=call_id)

    def call_tool(
        self,
        name: str,
        arguments: dict[str, Any],
        *,
        call_id: int | str = 3,
        authorization: str | None = None,
        extra_headers: dict[str, str] | None = None,
    ) -> dict[str, Any]:
        return self.request(
            "tools/call",
            {"name": name, "arguments": arguments},
            call_id=call_id,
            authorization=authorization,
            extra_headers=extra_headers,
        )

    def wait_until_ready(self, *, timeout: float = 60.0) -> None:
        deadline = time.monotonic() + timeout
        last_error: Exception | None = None
        while time.monotonic() < deadline:
            probe = McpHttpClient(self.url, timeout=self.timeout)
            try:
                probe.initialize("2025-11-25")
                return
            except Exception as error:
                last_error = error
                time.sleep(0.5)
        raise RuntimeError(f"MCP server did not become ready at {self.url}") from last_error


def _decode_payload(raw: str, content_type: str) -> dict[str, Any]:
    if not raw:
        return {}
    if "text/event-stream" in content_type or raw.startswith("data:"):
        for line in raw.splitlines():
            if line.startswith("data: "):
                decoded = json.loads(line[6:])
                return decoded if isinstance(decoded, dict) else {"value": decoded}
        raise ValueError(f"No data event in SSE response: {raw!r}")
    decoded = json.loads(raw)
    return decoded if isinstance(decoded, dict) else {"value": decoded}
