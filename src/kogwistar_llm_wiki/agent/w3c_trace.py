"""W3C trace context with explicit span identity.

The existing ``x-trace-id`` compatibility path keeps carrying a single
identifier. This module adds the full context so a trace id, the parent span
id, the trace flags and the tracestate survive the trip instead of being
collapsed into one string.

This is the transport level context. It is deliberately separate from the
runtime trace context, which is the server installed identity of a run, token
and step and is never taken from caller state.
"""

from __future__ import annotations

from dataclasses import dataclass
from typing import Final

__all__ = [
    "W3cTraceContext",
    "W3cTraceContextError",
    "parse_trace_context_headers",
]

_TRACESTATE_MAX_LENGTH: Final = 512


class W3cTraceContextError(ValueError):
    """Raised when a W3C trace context header is malformed."""

    def __init__(self, reason: str) -> None:
        super().__init__(reason)
        self.reason = reason


@dataclass(frozen=True, slots=True)
class W3cTraceContext:
    """An explicit W3C trace context.

    ``span_id`` identifies the span this context belongs to.
    ``parent_span_id`` is only set when the local code created a child span of
    a remote span.
    """

    trace_id: str
    span_id: str
    parent_span_id: str | None
    trace_flags: int
    tracestate: str | None

    @classmethod
    def parse_traceparent(cls, header: str) -> W3cTraceContext:
        """Parse a ``traceparent`` header."""
        parts = header.strip().split("-")
        if len(parts) != 4:
            raise W3cTraceContextError("invalid_traceparent")
        version, trace_id, span_id, trace_flags = parts
        if version != "00":
            raise W3cTraceContextError("unsupported_version")
        if not _is_lower_hex(trace_id, 32) or int(trace_id, 16) == 0:
            raise W3cTraceContextError("invalid_trace_id")
        if not _is_lower_hex(span_id, 16) or int(span_id, 16) == 0:
            raise W3cTraceContextError("invalid_span_id")
        if not _is_lower_hex(trace_flags, 2):
            raise W3cTraceContextError("invalid_trace_flags")
        return cls(
            trace_id=trace_id,
            span_id=span_id,
            parent_span_id=None,
            trace_flags=int(trace_flags, 16),
            tracestate=None,
        )

    @classmethod
    def parse_headers(
        cls,
        traceparent: str,
        tracestate: str | None = None,
    ) -> W3cTraceContext:
        """Build a context from a ``traceparent`` and a ``tracestate`` header."""
        context = cls.parse_traceparent(traceparent)
        if tracestate is not None:
            context = context.with_tracestate(tracestate)
        return context

    def with_tracestate(self, tracestate: str) -> W3cTraceContext:
        """Attach a tracestate value, preserved verbatim."""
        if len(tracestate) > _TRACESTATE_MAX_LENGTH or any(
            character.isprintable() is False for character in tracestate
        ):
            raise W3cTraceContextError("invalid_tracestate")
        return W3cTraceContext(
            trace_id=self.trace_id,
            span_id=self.span_id,
            parent_span_id=self.parent_span_id,
            trace_flags=self.trace_flags,
            tracestate=tracestate,
        )

    def to_traceparent(self) -> str:
        """Render the context as a ``traceparent`` header."""
        return f"00-{self.trace_id}-{self.span_id}-{self.trace_flags:02x}"

    def to_dict(self) -> dict[str, object]:
        """Render the context for a trace payload."""
        payload: dict[str, object] = {
            "trace_id": self.trace_id,
            "span_id": self.span_id,
            "trace_flags": self.trace_flags,
        }
        if self.parent_span_id is not None:
            payload["parent_span_id"] = self.parent_span_id
        if self.tracestate is not None:
            payload["tracestate"] = self.tracestate
        return payload

    @classmethod
    def from_legacy_trace_id(cls, trace_id: str) -> W3cTraceContext | None:
        """Never fabricate a context from a legacy identifier.

        Legacy identifiers are not W3C trace ids, so the legacy field keeps
        carrying the original value and no context is invented.
        """
        return None


def _is_lower_hex(value: str, length: int) -> bool:
    """Report whether the value is lowercase hexadecimal of the expected length."""
    if len(value) != length:
        return False
    return all(character in "0123456789abcdef" for character in value)


def parse_trace_context_headers(
    headers: dict[str, str] | None,
) -> W3cTraceContext | None:
    """Parse the W3C headers of a request, when they are present and valid.

    A malformed header is ignored rather than rejected: the compatibility
    ``x-trace-id`` path stays authoritative for the trace identifier.
    """
    if not headers:
        return None
    traceparent = headers.get("traceparent")
    if not traceparent:
        return None
    try:
        return W3cTraceContext.parse_headers(
            traceparent,
            headers.get("tracestate"),
        )
    except W3cTraceContextError:
        return None
