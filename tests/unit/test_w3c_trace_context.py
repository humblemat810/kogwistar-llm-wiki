"""Frozen acceptance batch for the W3C trace context contract.

The vectors come from the shared fixture so the Python edge and the Rust
edge cannot drift apart.
"""

from __future__ import annotations

import json
from pathlib import Path

import pytest

from kogwistar_llm_wiki.agent.w3c_trace import (
    W3cTraceContext,
    W3cTraceContextError,
    parse_trace_context_headers,
)

FIXTURE = Path(__file__).resolve().parents[1] / "fixtures" / "w3c-trace-context-v1.json"


def _fixture() -> dict[str, object]:
    return json.loads(FIXTURE.read_text(encoding="utf-8"))


def test_the_valid_vectors_parse_into_every_w3c_field() -> None:
    for case in _fixture()["valid"]:
        context = W3cTraceContext.parse_headers(
            case["traceparent"],
            case.get("tracestate"),
        )
        assert context.trace_id == case["expected"]["trace_id"]
        assert context.span_id == case["expected"]["span_id"]
        assert context.parent_span_id == case["expected"]["parent_span_id"]
        assert context.trace_flags == case["expected"]["trace_flags"]
        assert context.tracestate == case["expected"]["tracestate"]
        assert context.to_traceparent() == case["rendered"]


def test_the_invalid_vectors_are_rejected_with_the_expected_reason() -> None:
    for case in _fixture()["invalid"]:
        with pytest.raises(W3cTraceContextError) as error:
            W3cTraceContext.parse_traceparent(case["traceparent"])
        assert error.value.reason == case["error"]


def test_legacy_trace_ids_never_fabricate_a_context() -> None:
    for trace_id in _fixture()["legacy_trace_ids"]:
        assert W3cTraceContext.from_legacy_trace_id(trace_id) is None


def test_the_header_helper_ignores_a_malformed_context() -> None:
    assert parse_trace_context_headers(None) is None
    assert parse_trace_context_headers({}) is None
    assert parse_trace_context_headers({"traceparent": "nonsense"}) is None
    parsed = parse_trace_context_headers(
        {
            "traceparent": "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
            "tracestate": "vendor=value",
        }
    )
    assert parsed is not None
    assert parsed.tracestate == "vendor=value"


def test_the_trace_payload_shape_keeps_every_field() -> None:
    context = W3cTraceContext.parse_headers(
        "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
        "vendor=value",
    )
    payload = context.to_dict()
    assert payload["trace_id"] == "4bf92f3577b34da6a3ce929d0e0e4736"
    assert payload["span_id"] == "00f067aa0ba902b7"
    assert payload["trace_flags"] == 1
    assert payload["tracestate"] == "vendor=value"
    assert "parent_span_id" not in payload


def test_the_mcp_trace_payload_carries_the_w3c_context() -> None:
    from kogwistar_llm_wiki.agent import mcp_server

    token = mcp_server._MCP_REQUEST_HEADERS.set(
        {
            "x-trace-id": "legacy-trace",
            "traceparent": "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
            "tracestate": "vendor=value",
        }
    )
    try:
        payload = mcp_server._trace_payload(
            "query",
            {"workspace_id": "ws"},
            object(),
            "committed",
        )
    finally:
        mcp_server._MCP_REQUEST_HEADERS.reset(token)

    assert payload["trace_id"] == "legacy-trace"
    context = payload["trace_context"]
    assert context["trace_id"] == "4bf92f3577b34da6a3ce929d0e0e4736"
    assert context["span_id"] == "00f067aa0ba902b7"
    assert context["trace_flags"] == 1
    assert context["tracestate"] == "vendor=value"


def test_the_mcp_trace_payload_keeps_the_legacy_identifier_without_w3c_headers() -> None:
    from kogwistar_llm_wiki.agent import mcp_server

    token = mcp_server._MCP_REQUEST_HEADERS.set({"x-trace-id": "legacy-trace"})
    try:
        payload = mcp_server._trace_payload(
            "query",
            {"workspace_id": "ws"},
            object(),
            "committed",
        )
    finally:
        mcp_server._MCP_REQUEST_HEADERS.reset(token)

    assert payload["trace_id"] == "legacy-trace"
    assert "trace_context" not in payload
