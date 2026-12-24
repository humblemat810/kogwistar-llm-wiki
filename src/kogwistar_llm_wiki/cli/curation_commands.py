"""CLI surface for the workspace curation guideline (ADR soft prompt layer).

``llm-wiki curation-guideline {set,show,clear}`` writes through the existing
``CurationGuidelineStore``; no new storage semantics are introduced and the
guideline remains advisory (never used for validation or authorization).
"""

from __future__ import annotations

import argparse
import json
import os
from typing import cast

from kogwistar.json_types import JsonValue

from ..curation_guideline import (
    CurationGuideline,
    CurationGuidelineStore,
    OrientationHints,
    build_curation_guideline,
)

JsonObject = dict[str, JsonValue]


def _resolve_data_dir(args: argparse.Namespace) -> str:
    data_dir = getattr(args, "data_dir", None) or os.environ.get("KOGWISTAR_DATA_DIR")
    if not data_dir:
        raise ValueError(
            "curation-guideline requires --data-dir or KOGWISTAR_DATA_DIR to locate "
            "the workspace guideline store"
        )
    return str(data_dir)


def _payload(guideline: CurationGuideline | None) -> JsonObject | None:
    if guideline is None:
        return None
    return cast(JsonObject, guideline.model_dump(mode="json"))


def curation_guideline(args: argparse.Namespace) -> None:
    """Handle ``curation-guideline set|show|clear``."""

    store = CurationGuidelineStore(_resolve_data_dir(args))
    workspace_id = str(args.workspace).strip()
    if not workspace_id:
        raise ValueError("curation-guideline requires a non-empty --workspace")
    command = str(args.curation_guideline_command)
    if command == "set":
        guideline = str(args.guideline or "")
        if not guideline.strip():
            raise ValueError("--guideline must not be blank")
        salience = tuple(str(item) for item in (args.salience or ()))
        demote = tuple(str(item) for item in (args.demote or ()))
        hints = (
            OrientationHints(salience=salience, demote=demote)
            if salience or demote
            else None
        )
        built = build_curation_guideline(
            workspace_id=workspace_id,
            guideline=guideline,
            extraction_guideline=args.extraction_guideline,
            curation_guideline=args.curation_guideline,
            orientation_hints=hints,
            version=int(args.version),
        )
        present_before = store.read(workspace_id) is not None
        store.write(built)
        result: JsonObject = {
            "operation": "set",
            "workspace_id": workspace_id,
            "present_before": present_before,
            "guideline": _payload(built),
        }
    elif command == "show":
        current = store.read(workspace_id)
        result = {
            "operation": "show",
            "workspace_id": workspace_id,
            "present": current is not None,
            "guideline": _payload(current),
        }
    elif command == "clear":
        present_before = store.read(workspace_id) is not None
        store.clear(workspace_id)
        result = {
            "operation": "clear",
            "workspace_id": workspace_id,
            "present_before": present_before,
            "guideline": None,
        }
    else:  # pragma: no cover - argparse restricts the command set
        raise ValueError(f"unknown curation-guideline command: {command}")
    print(json.dumps(result, sort_keys=True))
