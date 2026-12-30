"""Read-only node history and knowledge diff tools.

The Python surfaces mirror the Kogwistar core event log
(``GraphKnowledgeEngine.metadata.iter_entity_event_envelopes``) without
replaying mutations. The Rust MCP runtime implements the same payload
contracts in ``rust/crates/kogwistar-llm-wiki-port/src/mcp_runtime.rs``.
"""

from __future__ import annotations

import json
from collections.abc import Mapping, Sequence
from datetime import UTC, datetime
from typing import Literal, cast

from ..models import NamespaceEngines
from ..utils import _temporary_namespace
from .host import AgentGatewayHost, JsonObject, ToolArguments

__all__ = [
    "AgentVersionHistoryToolsMixin",
    "build_knowledge_diff_payload",
    "build_node_history_payload",
    "collect_workspace_events",
    "parse_as_of_ms",
]


def parse_as_of_ms(value: object) -> int | None:
    """Parse an epoch-ms number, ISO-8601 string, or absent value."""
    if value is None:
        return None
    if isinstance(value, bool):
        raise ValueError("as_of must be an epoch-ms integer or ISO-8601 timestamp")
    if isinstance(value, int):
        return value
    text = str(value).strip()
    if not text:
        return None
    if text.isdigit():
        return int(text)
    try:
        parsed = datetime.fromisoformat(text.replace("Z", "+00:00"))
    except ValueError as exc:
        raise ValueError("as_of must be an epoch-ms integer or ISO-8601 timestamp") from exc
    if parsed.tzinfo is None:
        parsed = parsed.replace(tzinfo=UTC)
    return int(parsed.timestamp() * 1000)


def collect_workspace_events(
    engines: NamespaceEngines,
    workspace_id: str,
    *,
    from_ms: int | None = None,
    until_ms: int | None = None,
) -> list[dict[str, object]]:
    """Collect node event envelopes across the three knowledge namespaces."""
    from ..configuration.workspace import WorkspaceNamespaces

    namespaces = WorkspaceNamespaces(workspace_id)
    events: list[dict[str, object]] = []
    for namespace in (
        namespaces.source_space,
        namespaces.base_kg_space,
        namespaces.curated_kg_space,
    ):
        with _temporary_namespace(engines.kg, namespace):
            for envelope in engines.kg.metadata.iter_entity_event_envelopes(
                namespace=namespace
            ):
                created_at_ms = int(envelope.created_at)
                # The installed core uses epoch milliseconds; this conversion
                # keeps a second-resolution backend lossless in the same field.
                if created_at_ms < 1_000_000_000_000:
                    created_at_ms *= 1000
                if from_ms is not None and created_at_ms < from_ms:
                    continue
                if until_ms is not None and created_at_ms > until_ms:
                    continue
                try:
                    payload = json.loads(envelope.payload_json)
                except (TypeError, ValueError):
                    payload = {}
                if not isinstance(payload, dict):
                    payload = {}
                events.append(
                    {
                        "namespace": namespace,
                        "seq": int(envelope.seq),
                        "event_id": envelope.event_id,
                        "entity_kind": envelope.entity_kind,
                        "entity_id": envelope.entity_id,
                        "op": envelope.op,
                        "created_at_ms": created_at_ms,
                        "payload": payload,
                    }
                )
    return sorted(events, key=lambda event: (int(event["created_at_ms"]), int(event["seq"])))


def build_node_history_payload(
    node_id: str,
    events: Sequence[Mapping[str, object]],
    *,
    as_of_ms: int | None = None,
    current: Mapping[str, object] | None = None,
) -> dict[str, object]:
    """Build a bounded ADD/REPLACE/TOMBSTONE version chain for one node."""
    selected: list[dict[str, object]] = []
    for event in events:
        if str(event.get("entity_id") or "") != node_id:
            continue
        created_at_ms = int(event.get("created_at_ms") or 0)
        if as_of_ms is not None and created_at_ms > as_of_ms:
            continue
        payload = event.get("payload") or {}
        if not isinstance(payload, Mapping):
            payload = {}
        lifecycle_patch = payload.get("lifecycle_patch") or {}
        if not isinstance(lifecycle_patch, Mapping):
            lifecycle_patch = {}
        selected.append(
            {
                "op": str(event.get("op") or ""),
                "created_at_ms": created_at_ms,
                "reason": payload.get("reason"),
                "deleted_by": payload.get("deleted_by"),
                "redirect_to_id": lifecycle_patch.get("redirect_to_id"),
            }
        )
    redirect_chain = [
        str(version["redirect_to_id"])
        for version in selected
        if version.get("redirect_to_id") is not None
    ]
    tombstoned = any(version["op"] in {"REPLACE", "TOMBSTONE"} for version in selected)
    return {
        "node_id": node_id,
        "versions": selected,
        "redirect_chain": redirect_chain,
        "tombstoned": tombstoned,
        "current": dict(current) if current is not None else {"id": node_id},
        "as_of_ms": as_of_ms,
    }


def build_knowledge_diff_payload(
    events: Sequence[Mapping[str, object]],
    *,
    since_ms: int | None = None,
    until_ms: int | None = None,
) -> dict[str, object]:
    """Classify node events into added/superseded/tombstoned buckets."""
    buckets: dict[Literal["added", "superseded", "tombstoned"], list[dict[str, object]]] = {
        "added": [],
        "superseded": [],
        "tombstoned": [],
    }
    for event in events:
        created_at_ms = int(event.get("created_at_ms") or 0)
        if since_ms is not None and created_at_ms < since_ms:
            continue
        if until_ms is not None and created_at_ms > until_ms:
            continue
        op = str(event.get("op") or "")
        item = {
            "entity_id": event.get("entity_id"),
            "namespace": event.get("namespace"),
            "created_at_ms": created_at_ms,
        }
        if op == "ADD":
            buckets["added"].append(item)
        elif op == "REPLACE":
            buckets["superseded"].append(item)
        elif op == "TOMBSTONE":
            buckets["tombstoned"].append(item)
    return {
        "counts": {name: len(items) for name, items in buckets.items()},
        **cast(dict[str, object], buckets),
        "since_ms": since_ms,
        "until_ms": until_ms,
    }


class AgentVersionHistoryToolsMixin(AgentGatewayHost):
    """Implements read-only ``node_history`` and ``knowledge_diff`` tools."""

    def node_history(self, arguments: ToolArguments) -> JsonObject:
        workspace_id = str(arguments.get("workspace_id") or "").strip()
        node_id = str(arguments.get("node_id") or "").strip()
        if not workspace_id:
            return {"errors": ["workspace_id_required"]}
        if not node_id:
            return {"errors": ["node_id_required"]}
        try:
            as_of_ms = parse_as_of_ms(arguments.get("as_of"))
        except ValueError as exc:
            return {"errors": [str(exc)]}
        events = collect_workspace_events(self.api.pipeline.engines, workspace_id)
        return build_node_history_payload(node_id, events, as_of_ms=as_of_ms)

    def knowledge_diff(self, arguments: ToolArguments) -> JsonObject:
        workspace_id = str(arguments.get("workspace_id") or "").strip()
        if not workspace_id:
            return {"errors": ["workspace_id_required"]}
        try:
            since_ms = parse_as_of_ms(arguments.get("since_ms"))
            until_ms = parse_as_of_ms(arguments.get("until_ms"))
        except ValueError as exc:
            return {"errors": [str(exc)]}
        events = collect_workspace_events(
            self.api.pipeline.engines,
            workspace_id,
            from_ms=since_ms,
            until_ms=until_ms,
        )
        return build_knowledge_diff_payload(
            events,
            since_ms=since_ms,
            until_ms=until_ms,
        )
