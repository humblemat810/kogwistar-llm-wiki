"""Small optional HTTP transport for the app-owned workbench contract."""

from __future__ import annotations

import json
import os
import time
from collections.abc import Mapping, Sequence
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Literal, cast
from urllib.parse import parse_qs, urlparse

from kogwistar.json_types import JsonObject, JsonValue

from ..agent.gateway import AgentGateway, _jsonrpc_result
from ..app_contracts.workbench_extensions import (
    WorkbenchExtension,
    WorkbenchExtensionRequest,
    WorkbenchExtensionResponse,
    WorkbenchExtensionRoute,
    index_workbench_extensions,
)
from ..configuration.identity import (
    IdentityError,
    auth_mode,
    authenticate_bearer,
    authorize,
    claims_context,
    durable_claims_snapshot,
)
from .workbench_api import WorkbenchApi

API_VERSION = "v1"
CAPABILITIES_SCHEMA_VERSION = "1"
MCP_READ_TOOLS = frozenset({
    "query", "search", "source", "status", "hypergraph_search", "history",
    "multimodal_search", "multimodal_status",
})


def _jsonable(value: object) -> JsonValue:
    """Normalize handler results before crossing the JSON response boundary."""
    if isinstance(value, Mapping):
        return {str(key): _jsonable(item) for key, item in value.items()}
    if isinstance(value, (list, tuple, set)):
        return [_jsonable(item) for item in value]
    enum_value = getattr(value, "value", None)
    if enum_value is not None and not isinstance(value, (str, bytes)):
        return _jsonable(enum_value)
    if value is None or isinstance(value, (bool, int, float, str)):
        return value
    return str(value)


def _request_int(value: object, *, default: int = 0) -> int:
    if isinstance(value, bool):
        return default
    if isinstance(value, (int, float, str)):
        try:
            return int(value)
        except ValueError:
            return default
    return default


def build_workbench_handler(
    api: WorkbenchApi,
    gateway: AgentGateway | None = None,
    *,
    extensions: Sequence[WorkbenchExtension] = (),
) -> type[BaseHTTPRequestHandler]:
    gateway = gateway or AgentGateway(api)
    extension_routes = index_workbench_extensions(extensions)
    agent_api_enabled = os.getenv("LLM_WIKI_AGENT_API_ENABLED", "").lower() in {"1", "true", "yes", "on"}
    # Resolve once during server construction so invalid auth configuration
    # fails before the REST listener accepts requests.
    selected_auth_mode = auth_mode()
    class Handler(BaseHTTPRequestHandler):
        def handle_one_request(self) -> None:
            """Trace transport requests in addition to gateway operations."""
            path = getattr(self, "path", "").split("?", 1)[0]
            with gateway.telemetry.span(
                "llm_wiki.http_request",
                {
                    "http.method": getattr(self, "command", "") or "",
                    "http.target": path,
                },
            ):
                super().handle_one_request()

        def do_GET(self) -> None:
            parsed = urlparse(self.path)
            query = _query_mapping(parsed.query)
            try:
                route = extension_routes.get(("GET", parsed.path))
                if route is not None:
                    workspace_id = route.workspace_id(query, {})
                    self._require_scope(route.required_scope, workspace_id)
                    response = self._dispatch_extension(
                        route,
                        method="GET",
                        path=parsed.path,
                        query=query,
                        payload={},
                        workspace_id=workspace_id,
                    )
                    self._write_extension_response(response)
                    return
                if parsed.path in {"/.well-known/agent.json", "/.well-known/agent-card.json", "/a2a/.well-known/agent-card"}:
                    self._require_agent_api()
                    base_url = os.getenv("LLM_WIKI_PUBLIC_BASE_URL", "").rstrip("/") or f"http://{self.headers.get('host', '127.0.0.1')}"
                    body = _agent_card(gateway.mcp_tool_names(), base_url=base_url, requires_auth=selected_auth_mode != "disabled")
                elif parsed.path == "/healthz":
                    body = {"ok": True, "service": "kogwistar-llm-wiki", "workspace_id": _first(query, "workspace_id", "default")}
                elif parsed.path == "/readyz":
                    body = api.readiness()
                    if not body.get("ready"):
                        self._write_json(body, status=503)
                        return
                elif parsed.path in {"/api/capabilities", "/v1/models"}:
                    body = _capabilities(gateway.mcp_tool_names()) if parsed.path == "/api/capabilities" else _models()
                elif parsed.path == "/api/settings":
                    workspace_id = _first(query, "workspace_id", "default")
                    self._require_scope("read", workspace_id)
                    body = api.get_settings(workspace_id=workspace_id)
                elif parsed.path == "/api/settings/health":
                    workspace_id = _first(query, "workspace_id", "default")
                    self._require_scope("read", workspace_id)
                    body = api.settings_health(workspace_id=workspace_id)
                elif parsed.path == "/api/compose/preview":
                    workspace_id = _first(query, "workspace_id", "default")
                    self._require_scope("read", workspace_id)
                    body = api.compose_preview({
                        "workspace_id": workspace_id,
                        "backend": _first(query, "backend", "postgres"),
                        "project_name": _first(query, "project_name", "llm-wiki"),
                        "mode": _first(query, "mode", "gpu"),
                        "auth_mode": _first(query, "auth_mode", "disabled"),
                        "model_revision": _first(query, "model_revision", ""),
                        "embedding_dimension": int(_first(query, "embedding_dimension", "1024")),
                        "with_otel": _first(query, "with_otel", "false").lower() in {"1", "true", "yes"},
                        "with_oauth": _first(query, "with_oauth", "false").lower() in {"1", "true", "yes"},
                    })
                elif parsed.path == "/api/models":
                    workspace_id = _first(query, "workspace_id", "default")
                    self._require_scope("read", workspace_id)
                    body = api.available_models(
                        _first(query, "role", "parser"),
                        provider=_first(query, "provider", "") or None,
                        base_url=_first(query, "base_url", "") or None,
                    )
                elif parsed.path.startswith("/a2a/v1/tasks/"):
                    self._require_agent_api()
                    workspace_id = _first(query, "workspace_id", "default")
                    self._require_scope("read", workspace_id)
                    task_id = parsed.path.rsplit("/", 1)[-1]
                    body = gateway.a2a_task(workspace_id=workspace_id, task_id=task_id)
                    if body is None:
                        self._write_json({"error": "not_found"}, status=404)
                        return
                elif parsed.path == "/mcp/tools/list":
                    self._require_agent_api()
                    self._require_scope("read")
                    descriptions = gateway.mcp_tool_descriptions()
                    body = {"tools": [{"name": name, "description": descriptions[name]} for name in gateway.mcp_tool_names()]}
                elif parsed.path == "/api/lens":
                    payload = {
                        "workspace_id": _first(query, "workspace_id", "rl-fixture"),
                        "query_text": _first(query, "query", ""),
                        "graph_spaces": tuple(query.get("graph_space", ["curated_kg"])),
                        "explicit_anchor_ids": tuple(query.get("explicit_anchor_id", [])),
                        "pinned_node_ids": tuple(query.get("pinned_node_id", [])),
                        "hop_limit": int(_first(query, "hop_limit", "1")),
                        "max_nodes": int(_first(query, "max_nodes", "40")),
                        "max_edges": int(_first(query, "max_edges", "80")),
                        "retrieval_mode": _first(query, "retrieval_mode", "auto"),
                        "retrieval_required": _first(query, "retrieval_required", "false").lower() in {"1", "true", "yes"},
                        "similarity_threshold": (
                            float(_first(query, "similarity_threshold", "0"))
                            if "similarity_threshold" in query
                            else None
                        ),
                        "source_evidence_required": _first(query, "source_evidence_required", "false").lower() in {"1", "true", "yes"},
                        "include_multimodal": _first(query, "include_multimodal", "false").lower() in {"1", "true", "yes"},
                        "multimodal_limit": int(_first(query, "multimodal_limit", "10")),
                    }
                    self._require_scope("read", str(payload["workspace_id"]))
                    body = api.get_lens(payload)
                elif parsed.path == "/api/multimodal/status":
                    workspace_id = _first(query, "workspace_id", "default")
                    self._require_scope("read", workspace_id)
                    body = api.multimodal_status(workspace_id=workspace_id)
                elif parsed.path == "/api/history":
                    workspace_id = _first(query, "workspace_id", "rl-fixture")
                    self._require_scope("read", workspace_id)
                    body = api.get_history(
                        workspace_id=workspace_id,
                        session_id=_first(query, "session_id", "") or None,
                        limit=int(_first(query, "limit", "100")),
                    )
                elif parsed.path == "/api/interactions":
                    workspace_id = _first(query, "workspace_id", "")
                    interaction_id = _first(query, "interaction_id", "")
                    if not workspace_id or not interaction_id:
                        raise ValueError("workspace_id and interaction_id are required")
                    self._require_scope("read", workspace_id)
                    body = api.get_interaction(
                        workspace_id=workspace_id,
                        interaction_id=interaction_id,
                    )
                    if body is None:
                        self._write_json({"error": "not_found"}, status=404)
                        return
                elif parsed.path == "/api/contact-matches":
                    workspace_id = _first(query, "workspace_id", "")
                    if not workspace_id:
                        raise ValueError("workspace_id is required")
                    self._require_scope("read", workspace_id)
                    body = api.list_contact_matches(
                        workspace_id=workspace_id,
                        limit=int(_first(query, "limit", "100")),
                        cursor=_first(query, "cursor", "") or None,
                    )
                elif parsed.path == "/api/crosslink-groups/pending":
                    workspace_id = _first(query, "workspace_id", "")
                    if not workspace_id:
                        raise ValueError("workspace_id is required")
                    self._require_scope("read", workspace_id)
                    body = api.list_crosslink_group_reviews(
                        workspace_id=workspace_id,
                        limit=int(_first(query, "limit", "100")),
                    )
                elif parsed.path == "/api/address-book":
                    workspace_id = _first(query, "workspace_id", "")
                    if not workspace_id:
                        raise ValueError("workspace_id is required")
                    self._require_scope("read", workspace_id)
                    body = api.list_address_book(
                        workspace_id=workspace_id,
                        limit=int(_first(query, "limit", "500")),
                        cursor=_first(query, "cursor", "") or None,
                        query=_first(query, "query", ""),
                    )
                else:
                    self._write_json({"error": "not_found"}, status=404)
                    return
            except _RouteHandled:
                return
            except PermissionError as exc:
                self._write_json({"error": "forbidden", "detail": str(exc)}, status=403)
                return
            except (KeyError, TypeError, ValueError) as exc:
                self._write_json({"error": "invalid_request", "detail": str(exc)}, status=400)
                return
            self._write_json(_jsonable(body))

        def do_POST(self) -> None:
            parsed = urlparse(self.path)
            agent_paths = {"/a2a", "/v1/responses", "/v1/chat/completions", "/a2a/v1/message:send", "/a2a/v1/message:stream", "/mcp/tools/call"}
            extension_route = extension_routes.get(("POST", parsed.path))
            if extension_route is None and parsed.path not in {"/api/proposal/validate", "/api/proposal/confirm", "/api/ask", "/api/interactions", "/api/settings/desired", "/api/settings/apply", "/api/compose/preview", "/api/compose/check", "/api/contact-matches/decision", "/api/crosslink-groups/decision", "/api/multimodal/capture", "/api/multimodal/index", "/api/multimodal/search", *agent_paths}:
                self._write_json({"error": "not_found"}, status=404)
                return
            try:
                size = int(self.headers.get("content-length", "0"))
                payload = cast(JsonObject, json.loads(self.rfile.read(size)))
                if not isinstance(payload, dict):
                    raise ValueError("request body must be a JSON object")
                extension_query = _query_mapping(parsed.query)
                workspace_id = (
                    extension_route.workspace_id(extension_query, payload)
                    if extension_route is not None
                    else _payload_workspace(payload)
                )
                if selected_auth_mode == "kogwistar_jwt" and workspace_id is None:
                    raise IdentityError("workspace_id is required when JWT authorization is enabled", status=400)
                if extension_route is not None:
                    self._require_scope(extension_route.required_scope, workspace_id)
                    response = self._dispatch_extension(
                        extension_route,
                        method="POST",
                        path=parsed.path,
                        query=extension_query,
                        payload=payload,
                        workspace_id=workspace_id,
                    )
                    self._write_extension_response(response)
                    return
                if parsed.path in agent_paths:
                    self._require_agent_api()
                    if parsed.path == "/a2a":
                        method = payload.get("method") if isinstance(payload, dict) else None
                        self._require_scope("read" if method == "tasks/get" else "write", workspace_id)
                    elif parsed.path != "/mcp/tools/call":
                        self._require_scope("write" if parsed.path in {"/a2a/v1/message:send", "/a2a/v1/message:stream"} else "read", workspace_id)
                elif parsed.path in {"/api/ask", "/api/proposal/validate", "/api/multimodal/search"}:
                    self._require_scope("read", workspace_id)
                elif parsed.path == "/api/crosslink-groups/decision":
                    self._require_scope("write", workspace_id)
                else:
                    self._require_scope("write", workspace_id)
                if parsed.path == "/a2a":
                    rpc = gateway.a2a_jsonrpc(payload)
                    if payload.get("method") == "message/stream" and "result" in rpc:
                        self._write_a2a_stream(
                            cast(Mapping[str, object], rpc["result"]),
                            cast(
                                Mapping[str, object],
                                payload.get("params")
                                if isinstance(payload.get("params"), dict)
                                else {},
                            ),
                            gateway,
                            status=200,
                            jsonrpc_id=payload.get("id"),
                            standard=True,
                        )
                        return
                    body = rpc
                    status = 200 if "result" in rpc else 400
                elif parsed.path == "/v1/responses":
                    body = gateway.responses(payload)
                    status = 200
                elif parsed.path == "/v1/chat/completions":
                    body = gateway.chat_completions(payload)
                    status = 200
                elif parsed.path == "/a2a/v1/message:stream":
                    body = gateway.a2a_message(payload)
                    status = 202 if _status_state(body) == "working" else 200
                    self._write_a2a_stream(body, payload, gateway, status=status)
                    return
                elif parsed.path == "/a2a/v1/message:send":
                    body = gateway.a2a_message(payload)
                    status = 202 if _status_state(body) == "working" else 200
                elif parsed.path == "/mcp/tools/call":
                    name = payload.get("name")
                    arguments = payload.get("arguments") or {}
                    if not isinstance(name, str) or not isinstance(arguments, dict):
                        raise ValueError("MCP tool call requires string name and object arguments")
                    workspace_id = str(arguments.get("workspace_id") or "") or None
                    if name in {"propose"} and not workspace_id:
                        request = arguments.get("request")
                        workspace_id = str(request.get("workspace_id") or "") if isinstance(request, dict) else None
                    self._require_scope("read" if name in MCP_READ_TOOLS else "write", workspace_id)
                    structured = gateway.call_mcp_tool(name, arguments)
                    body = {"content": [{"type": "text", "text": json.dumps(structured, sort_keys=True, default=str)}], "structuredContent": structured}
                    status = 200
                elif parsed.path == "/api/ask":
                    body = api.ask(payload)
                    status = 200
                elif parsed.path == "/api/multimodal/capture":
                    body = api.multimodal_capture(payload)
                    status = 201
                elif parsed.path == "/api/multimodal/index":
                    body = api.multimodal_index(payload)
                    status = 200
                elif parsed.path == "/api/multimodal/search":
                    body = api.multimodal_search(payload)
                    status = 200
                elif parsed.path == "/api/interactions":
                    body = api.submit_interaction(payload)
                    status = 202
                elif parsed.path == "/api/proposal/confirm":
                    body = api.confirm_cockpit_proposal(payload)
                    status = 200
                elif parsed.path == "/api/settings/desired":
                    changes = payload.get("settings")
                    if not isinstance(changes, dict):
                        raise ValueError("settings must be an object")
                    body = api.update_desired_settings(
                        workspace_id=str(workspace_id or "default"), changes=changes
                    )
                    status = 200
                elif parsed.path == "/api/settings/apply":
                    body = api.apply_settings(
                        workspace_id=str(workspace_id or "default"),
                        confirmed=bool(payload.get("confirmed", False)),
                    )
                    status = 200
                elif parsed.path == "/api/compose/preview":
                    body = api.compose_preview(payload)
                    status = 200
                elif parsed.path == "/api/compose/check":
                    body = api.compose_check(payload)
                    status = 200
                elif parsed.path == "/api/contact-matches/decision":
                    identity = getattr(self, "_identity_context", None)
                    body = api.decide_contact_match(
                        workspace_id=str(workspace_id or ""),
                        candidate_key=str(payload.get("candidate_key") or ""),
                        evidence_snapshot_id=str(payload.get("evidence_snapshot_id") or ""),
                        expected_evidence_version=_request_int(
                            payload.get("expected_evidence_version")
                        ),
                        decision=str(payload.get("decision") or ""),
                        confirmed=bool(payload.get("confirmed", False)),
                        actor_id=getattr(identity, "principal_id", None),
                    )
                    status = 200
                elif parsed.path == "/api/crosslink-groups/decision":
                    identity = getattr(self, "_identity_context", None)
                    decisions = payload.get("decisions")
                    if not isinstance(decisions, list) or any(not isinstance(item, dict) for item in decisions):
                        raise ValueError("decisions must be a list of objects")
                    review_decisions = [
                        cast(Mapping[str, object], item)
                        for item in decisions
                        if isinstance(item, dict)
                    ]
                    body = api.decide_crosslink_group_reviews(
                        workspace_id=str(workspace_id or ""),
                        decisions=review_decisions,
                        actor_id=str(getattr(identity, "principal_id", None) or "local-operator"),
                        authority_claims=durable_claims_snapshot(),
                    )
                    status = 200
                else:
                    body = api.validate_proposal(payload)
                    status = 200
            except _RouteHandled:
                return
            except (KeyError, TypeError, ValueError, json.JSONDecodeError) as exc:
                self._write_json({"error": "invalid_request", "detail": str(exc)}, status=400)
                return
            except PermissionError as exc:
                self._write_json({"error": "forbidden", "detail": str(exc)}, status=403)
                return
            except RuntimeError as exc:
                self._write_json({"error": "service_unavailable", "detail": str(exc)}, status=503)
                return
            self._write_json(_jsonable(body), status=status)

        def _require_agent_api(self) -> None:
            if not agent_api_enabled:
                self._write_json({"error": "agent_api_disabled", "detail": "Set LLM_WIKI_AGENT_API_ENABLED=true to enable agent protocol routes"}, status=404)
                raise _RouteHandled

        def _require_scope(self, scope: str, workspace_id: str | None = None) -> None:
            try:
                identity = authenticate_bearer(self.headers.get("authorization"))
                authorize(identity, workspace_id=workspace_id, scope=scope)
                self._identity_context = identity
                self._identity_context_manager = claims_context(identity)
                self._identity_context_manager.__enter__()
            except IdentityError as exc:
                error = "unauthorized" if exc.status == 401 else "forbidden" if exc.status == 403 else "auth_configuration_error"
                self._write_json({"error": error, "detail": str(exc)}, status=exc.status)
                raise _RouteHandled

        def finish(self) -> None:
            context = getattr(self, "_identity_context_manager", None)
            if context is not None:
                context.__exit__(None, None, None)
                self._identity_context_manager = None
            super().finish()

        def _write_json(self, body: JsonValue, *, status: int = 200) -> None:
            encoded = json.dumps(body, sort_keys=True, default=str).encode("utf-8")
            self.send_response(status)
            self.send_header("content-type", "application/json; charset=utf-8")
            self.send_header("content-length", str(len(encoded)))
            self.end_headers()
            self.wfile.write(encoded)

        def _dispatch_extension(
            self,
            route: WorkbenchExtensionRoute,
            *,
            method: Literal["GET", "POST"],
            path: str,
            query: Mapping[str, tuple[str, ...]],
            payload: JsonObject,
            workspace_id: str | None,
        ) -> WorkbenchExtensionResponse:
            response = route.handler(
                WorkbenchExtensionRequest(
                    method=method,
                    path=path,
                    query={key: tuple(values) for key, values in query.items()},
                    payload=cast(JsonObject, payload),
                    workspace_id=workspace_id,
                    identity=getattr(self, "_identity_context", None),
                )
            )
            if not isinstance(response, WorkbenchExtensionResponse):
                raise TypeError("workbench extension handler must return WorkbenchExtensionResponse")
            return response

        def _write_extension_response(self, response: WorkbenchExtensionResponse) -> None:
            if response.content_type == "text/html":
                self._write_html(str(response.body), status=response.status)
            else:
                self._write_json(response.body, status=response.status)

        def _write_html(self, body: str, *, status: int = 200) -> None:
            encoded = body.encode("utf-8")
            self.send_response(status)
            self.send_header("content-type", "text/html; charset=utf-8")
            self.send_header("content-length", str(len(encoded)))
            self.send_header("content-security-policy", "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; base-uri 'none'; form-action 'self'")
            self.send_header("x-content-type-options", "nosniff")
            self.send_header("referrer-policy", "no-referrer")
            self.end_headers()
            self.wfile.write(encoded)

        def _write_sse(self, body: object, *, status: int = 200) -> None:
            encoded = _sse_bytes("task", body)
            self.send_response(status)
            self.send_header("content-type", "text/event-stream; charset=utf-8")
            self.send_header("cache-control", "no-cache")
            self.send_header("content-length", str(len(encoded)))
            self.end_headers()
            self.wfile.write(encoded)

        def _write_a2a_stream(
            self,
            initial: Mapping[str, object],
            payload: Mapping[str, object],
            gateway: AgentGateway,
            *,
            status: int,
            jsonrpc_id: object | None = None,
            standard: bool = False,
        ) -> None:
            """Stream durable task state until completion or bounded timeout."""
            self.send_response(status)
            self.send_header("content-type", "text/event-stream; charset=utf-8")
            self.send_header("cache-control", "no-cache")
            self.send_header("connection", "close")
            self.end_headers()

            def emit(body: object) -> None:
                value = (
                    _jsonrpc_result(
                        cast(JsonValue, jsonrpc_id),
                        cast(JsonValue, body),
                    )
                    if standard
                    else body
                )
                self.wfile.write(_sse_bytes("message" if standard else "task", value))
                self.wfile.flush()

            initial_map = dict(initial)
            emit(initial_map)
            if _status_state(initial_map) not in {"submitted", "working"}:
                return
            metadata = payload.get("metadata")
            metadata = metadata if isinstance(metadata, dict) else {}
            workspace_id = str(payload.get("workspace_id") or metadata.get("workspace_id") or "default")
            task_id = str(initial.get("id") or "")
            try:
                timeout = max(1.0, float(os.getenv("LLM_WIKI_A2A_STREAM_TIMEOUT_SECONDS", "300")))
                interval = max(0.1, float(os.getenv("LLM_WIKI_A2A_STREAM_POLL_SECONDS", "0.5")))
            except ValueError:
                timeout, interval = 300.0, 0.5
            deadline = time.monotonic() + timeout
            previous = json.dumps(initial, sort_keys=True, default=str)
            while time.monotonic() < deadline:
                time.sleep(interval)
                if standard:
                    response = gateway.a2a_jsonrpc(cast(Mapping[str, JsonValue], {
                        "jsonrpc": "2.0",
                        "id": jsonrpc_id,
                        "method": "tasks/get",
                        "params": {"id": task_id, "metadata": {"workspace_id": workspace_id}},
                    }))
                    current = response.get("result") if isinstance(response.get("result"), dict) else None
                else:
                    current = gateway.a2a_task(workspace_id=workspace_id, task_id=task_id)
                if current is None:
                    emit({"id": task_id, "status": {"state": "failed", "message": "task_not_found"}})
                    return
                encoded = json.dumps(current, sort_keys=True, default=str)
                if encoded != previous:
                    emit(current)
                    previous = encoded
                if _status_state(cast(Mapping[str, object], current)) not in {"submitted", "working"}:
                    return
            emit({
                "id": task_id,
                "contextId": workspace_id,
                "status": {"state": "working"},
                "metadata": {"workspace_id": workspace_id, "stream_timeout": True},
            })

        def log_message(self, format: str, *_args: object) -> None:
            return

    return Handler


def _query_mapping(query: str) -> dict[str, tuple[str, ...]]:
    return {key: tuple(values) for key, values in parse_qs(query).items()}


def _status_state(value: Mapping[str, object]) -> str:
    status = value.get("status")
    return str(status.get("state") or "") if isinstance(status, Mapping) else ""


class _RouteHandled(Exception):
    """Internal control flow after writing a guarded route response."""


def serve_workbench(api: WorkbenchApi, *, host: str = "127.0.0.1", port: int = 8765) -> None:
    """Serve lens/history reads until interrupted; mutations remain command-gated."""
    server = create_workbench_server(api, host=host, port=port)
    try:
        server.serve_forever()
    finally:
        server.server_close()
        api.close()


def create_workbench_server(
    api: WorkbenchApi,
    *,
    host: str = "127.0.0.1",
    port: int = 8765,
    extensions: Sequence[WorkbenchExtension] = (),
) -> ThreadingHTTPServer:
    """Create, but do not start, a workbench server for combined mode."""
    return ThreadingHTTPServer(
        (host, port), build_workbench_handler(api, extensions=extensions)
    )


def _first(values: Mapping[str, Sequence[str]], key: str, default: str) -> str:
    return str((values.get(key) or [default])[0])


def _payload_workspace(payload: JsonObject) -> str | None:
    """Resolve a protocol envelope's workspace without silently inventing one."""
    metadata = payload.get("metadata")
    metadata = metadata if isinstance(metadata, dict) else {}
    params = payload.get("params")
    params = params if isinstance(params, dict) else {}
    nested_metadata = params.get("metadata")
    nested_metadata = nested_metadata if isinstance(nested_metadata, dict) else {}
    arguments = payload.get("arguments")
    arguments = arguments if isinstance(arguments, dict) else {}
    request = arguments.get("request")
    request = request if isinstance(request, dict) else {}
    values = [
        value
        for value in (
            payload.get("workspace_id"),
            metadata.get("workspace_id"),
            params.get("workspace_id"),
            nested_metadata.get("workspace_id"),
            arguments.get("workspace_id"),
            request.get("workspace_id"),
        )
        if value is not None and str(value).strip()
    ]
    normalized = {str(value).strip() for value in values}
    if len(normalized) > 1:
        raise ValueError("conflicting workspace_id values in request envelope")
    return next(iter(normalized), None)


def _payload_string_sequence(
    payload: JsonObject,
    key: str,
) -> tuple[str, ...] | None:
    value = payload.get(key)
    if value is None:
        return None
    if not isinstance(value, list):
        raise TypeError(f"{key} must be an array")
    return tuple(str(item).strip() for item in value)


def _sse_bytes(event: str, body: object) -> bytes:
    return (
        f"event: {event}\ndata: {json.dumps(body, sort_keys=True, default=str)}\n\n"
    ).encode()


def _agent_card(
    mcp_tools: tuple[str, ...],
    *,
    base_url: str = "",
    requires_auth: bool = False,
) -> dict[str, object]:
    endpoint = f"{base_url}/a2a" if base_url else "/a2a"
    skills = [
        {
            "id": tool,
            "name": tool.replace("_", " ").title(),
            "description": f"LLM-Wiki {tool.replace('_', ' ')} capability.",
            "tags": ["knowledge-management", tool],
            "inputModes": ["text", "application/json"],
            "outputModes": ["text", "application/json"],
        }
        for tool in mcp_tools
    ]
    card: dict[str, object] = {
        "protocolVersion": "0.2.6",
        "name": "llm-wiki",
        "description": "Grounded knowledge management with explicit proposal workflow",
        "url": endpoint,
        "preferredTransport": "JSONRPC",
        "additionalInterfaces": [{"url": f"{base_url}/a2a/v1/message:send" if base_url else "/a2a/v1/message:send", "transport": "HTTP+JSON"}],
        "version": API_VERSION,
        "capabilities": {"streaming": True, "pushNotifications": False, "stateTransitionHistory": False},
        "defaultInputModes": ["text", "application/json"],
        "defaultOutputModes": ["text", "application/json"],
        "skills": skills,
    }
    if requires_auth:
        card["securitySchemes"] = {"bearerAuth": {"type": "http", "scheme": "bearer"}}
        card["security"] = [{"bearerAuth": []}]
    return {
        **card,
        "llm_wiki": {"mcp_tools": list(mcp_tools)},
    }


def _capabilities(mcp_tools: tuple[str, ...]) -> dict[str, object]:
    return {
        "service": "kogwistar-llm-wiki",
        "api_version": API_VERSION,
        "schema_version": CAPABILITIES_SCHEMA_VERSION,
        "protocols": {"rest": True, "openai_responses": True, "openai_chat": True, "a2a": True, "mcp": True},
        "mcp_tools": list(mcp_tools),
        "modes": ["deterministic", "codex"],
        "mutation_policy": "validate_then_explicit_confirm",
        "write_path": {"available": True, "node_grounding": True, "edge_grounding": True},
    }


def _models() -> dict[str, object]:
    return {"object": "list", "data": [{"id": "llm-wiki-deterministic", "object": "model", "owned_by": "kogwistar-llm-wiki"}]}


__all__ = ["build_workbench_handler", "create_workbench_server", "serve_workbench"]
