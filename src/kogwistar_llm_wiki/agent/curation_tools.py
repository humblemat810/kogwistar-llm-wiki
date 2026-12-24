"""Gateway mixin for the workspace curation guideline tool.

Implements the user-facing write path for the ADR soft prompt-context layer:
``get``/``set``/``clear`` over ``CurationGuidelineStore``. The guideline stays
advisory; it is never used for validation or authorization, and no new storage
semantics are introduced here.
"""

from __future__ import annotations

from collections.abc import Sequence
from typing import cast

from kogwistar.json_types import JsonValue

from ..curation_guideline import (
    CurationGuideline,
    CurationGuidelineStore,
    OrientationHints,
    build_curation_guideline,
)
from .host import AgentGatewayHost, JsonObject, ToolArguments


def _guideline_payload(guideline: CurationGuideline | None) -> JsonObject | None:
    if guideline is None:
        return None
    return cast(JsonObject, guideline.model_dump(mode="json"))


def _hint_words(value: JsonValue, field: str) -> tuple[str, ...]:
    if value is None:
        return ()
    if not isinstance(value, Sequence) or isinstance(value, (str, bytes)):
        raise ValueError(f"curation_guideline {field} must be a list of strings")
    return tuple(str(item) for item in value)


class AgentCurationToolsMixin(AgentGatewayHost):
    """Supplies ``curation_guideline`` plus the store attribute it needs."""

    curation_guideline_store: CurationGuidelineStore | None = None

    def curation_guideline(self, arguments: ToolArguments) -> JsonObject:
        store = self.curation_guideline_store
        if store is None:
            raise ValueError(
                "curation_guideline requires a configured curation guideline store"
            )
        workspace_id = str(arguments.get("workspace_id") or "").strip()
        if not workspace_id:
            raise ValueError("curation_guideline requires workspace_id")
        operation = str(arguments.get("operation") or "get")
        current = store.read(workspace_id)
        if operation == "get":
            return {
                "operation": "get",
                "workspace_id": workspace_id,
                "present": current is not None,
                "guideline": _guideline_payload(current),
            }
        if operation == "clear":
            present_before = current is not None
            store.clear(workspace_id)
            return {
                "operation": "clear",
                "workspace_id": workspace_id,
                "present_before": present_before,
                "guideline": None,
            }
        if operation == "set":
            raw_guideline = arguments.get("guideline")
            guideline = str(raw_guideline) if raw_guideline is not None else ""
            if not guideline.strip():
                raise ValueError(
                    "curation_guideline set requires a non-blank guideline"
                )
            extraction = arguments.get("extraction_guideline")
            curation = arguments.get("curation_guideline")
            salience = _hint_words(arguments.get("salience"), "salience")
            demote = _hint_words(arguments.get("demote"), "demote")
            hints = (
                OrientationHints(salience=salience, demote=demote)
                if salience or demote
                else None
            )
            version_value = arguments.get("version")
            version = (
                int(version_value) if version_value is not None and version_value != "" else 1
            )
            built = build_curation_guideline(
                workspace_id=workspace_id,
                guideline=guideline,
                extraction_guideline=(
                    str(extraction) if extraction is not None else None
                ),
                curation_guideline=(
                    str(curation) if curation is not None else None
                ),
                orientation_hints=hints,
                version=version,
            )
            present_before = current is not None
            store.write(built)
            return {
                "operation": "set",
                "workspace_id": workspace_id,
                "present_before": present_before,
                "guideline": _guideline_payload(built),
            }
        raise ValueError(f"unknown curation_guideline operation: {operation}")
