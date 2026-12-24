"""Workspace-scoped advisory curation guideline (soft prompt-context layer).

This module implements step 1 of
``doc/adr_curation_guideline_soft_prompt_layer.md``: the guideline artifact,
its content digest, the per-workspace store, and the reader/authorization
boundary.

A guideline is a workspace-scoped, advisory behavioural preference that biases
curation attention (what the proposer/critic/refiner prioritise). It is prompt
context only. Per the ADR's Never-validate rule it never validates, never
rejects, never relaxes a check, and never crosses a workspace ACL boundary. The
hard structural authority remains the kogwistar core ontology.

ADR Revision 1 splits the single text into optional scoped attention sections:
``extraction_guideline`` (parser/extraction seams) and ``curation_guideline``
(curation seams). A scoped seam renders its own section when present and falls
back to the shared ``guideline`` otherwise; the shared text is never rendered
for a scope that has its own section. Artifacts created before Revision 1
(no scoped sections) keep their exact digest.

Step 1 deliberately changes no prompt behaviour: when no guideline exists for a
workspace, ``CurationGuidelineStore.read`` returns ``None`` and
``render_guidance_block`` returns ``None``, so callers leave prompts
byte-identical. Prompt injection lands in later ADR steps.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import threading
import time
from pathlib import Path
from typing import Literal, Protocol

from pydantic import BaseModel, ConfigDict, Field

__all__ = [
    "CurationGuideline",
    "CurationGuidelineStore",
    "OrientationHints",
    "PromptGuidance",
    "build_curation_guideline",
    "compute_guideline_digest",
    "render_guidance_block",
    "resolve_guidance_block",
    "resolve_guidance_stamp",
]

_NAME_UNSAFE = re.compile(r"[^A-Za-z0-9._-]")


class OrientationHints(BaseModel):
    """Advisory vocabulary preferences; never a type system.

    ``salience`` lists concepts the guideline wants surfaced more; ``demote``
    lists concepts to de-emphasise. Both are free-form advisory vocabulary and
    are never used to validate or filter structured output.
    """

    model_config = ConfigDict(extra="forbid", frozen=True)

    salience: tuple[str, ...] = ()
    demote: tuple[str, ...] = ()


class CurationGuideline(BaseModel):
    """A workspace-scoped, advisory behavioural guideline for curation.

    Immutable and self-describing: ``guideline_digest`` is a content digest so
    later provenance stamping can trace which bias shaped a curated artifact.

    ``extraction_guideline`` and ``curation_guideline`` are optional scoped
    attention sections (ADR Revision 1). They bias prompts only and are never
    used for validation or authorization.
    """

    model_config = ConfigDict(extra="forbid", frozen=True)

    version: int = Field(default=1, ge=1)
    workspace_id: str = Field(min_length=1)
    guideline: str = Field(min_length=1)
    extraction_guideline: str | None = None
    curation_guideline: str | None = None
    orientation_hints: OrientationHints | None = None
    guideline_digest: str = Field(min_length=1)
    updated_at_ms: int = Field(ge=0)


def _normalized_digest_payload(
    *,
    guideline: str,
    orientation_hints: OrientationHints | None,
    version: int,
    extraction_guideline: str | None = None,
    curation_guideline: str | None = None,
) -> dict[str, object]:
    payload: dict[str, object] = {"version": version, "guideline": guideline.strip()}
    # Scoped sections join the normalized payload only when present, so
    # unscoped artifacts keep the exact pre-Revision-1 digest.
    if extraction_guideline is not None:
        payload["extraction_guideline"] = extraction_guideline.strip()
    if curation_guideline is not None:
        payload["curation_guideline"] = curation_guideline.strip()
    if orientation_hints is not None:
        payload["salience"] = [item.strip() for item in orientation_hints.salience if item.strip()]
        payload["demote"] = [item.strip() for item in orientation_hints.demote if item.strip()]
    return payload


def compute_guideline_digest(
    *,
    guideline: str,
    orientation_hints: OrientationHints | None,
    version: int,
    extraction_guideline: str | None = None,
    curation_guideline: str | None = None,
) -> str:
    """Return a canonical ``sha256:`` digest over normalized guideline content.

    Mirrors the ontology package digest convention so provenance stamping is
    exact: equivalent content (modulo surrounding whitespace and blank hint
    entries) yields the same digest.
    """

    payload = _normalized_digest_payload(
        guideline=guideline,
        orientation_hints=orientation_hints,
        version=version,
        extraction_guideline=extraction_guideline,
        curation_guideline=curation_guideline,
    )
    canonical = json.dumps(payload, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    return "sha256:" + hashlib.sha256(canonical.encode("utf-8")).hexdigest()


def build_curation_guideline(
    *,
    workspace_id: str,
    guideline: str,
    extraction_guideline: str | None = None,
    curation_guideline: str | None = None,
    orientation_hints: OrientationHints | None = None,
    version: int = 1,
    updated_at_ms: int | None = None,
) -> CurationGuideline:
    """Construct a guideline artifact, computing its content digest."""

    return CurationGuideline(
        version=version,
        workspace_id=workspace_id,
        guideline=guideline,
        extraction_guideline=extraction_guideline,
        curation_guideline=curation_guideline,
        orientation_hints=orientation_hints,
        guideline_digest=compute_guideline_digest(
            guideline=guideline,
            orientation_hints=orientation_hints,
            version=version,
            extraction_guideline=extraction_guideline,
            curation_guideline=curation_guideline,
        ),
        updated_at_ms=int(time.time() * 1000) if updated_at_ms is None else int(updated_at_ms),
    )


GuidanceScope = Literal["extraction", "curation"]


def _scoped_text(guideline: CurationGuideline, scope: GuidanceScope | None) -> str:
    """Return the effective guideline text for ``scope``.

    A scoped seam renders its own section when present and non-empty; the
    shared ``guideline`` is the scope-local fallback. ``None`` (unscoped)
    always renders the shared text.
    """

    if scope == "extraction" and guideline.extraction_guideline is not None:
        scoped = guideline.extraction_guideline.strip()
        if scoped:
            return scoped
    elif scope == "curation" and guideline.curation_guideline is not None:
        scoped = guideline.curation_guideline.strip()
        if scoped:
            return scoped
    return guideline.guideline.strip()


def render_guidance_block(
    guideline: CurationGuideline | None, scope: GuidanceScope | None = None
) -> str | None:
    """Render the advisory guidance block appended after a system prompt.

    Returns ``None`` when no guideline is present so callers leave prompts
    byte-identical. The block is advisory prompt context only; it is never used
    for validation or authorization.

    ``scope`` selects the attention section (ADR Revision 1): ``"extraction"``
    and ``"curation"`` render their scoped section when present, falling back to
    the shared text. Curation seams must never pass ``"extraction"``; parser
    seams (ADR step 3) render ``"extraction"``.
    """

    if guideline is None:
        return None
    lines = [
        "Curation guideline (advisory; biases curation attention only and never "
        "overrides schema, ACL, provenance, transaction, or validation rules):",
        _scoped_text(guideline, scope),
    ]
    hints = guideline.orientation_hints
    if hints is not None:
        salience = [item.strip() for item in hints.salience if item.strip()]
        demote = [item.strip() for item in hints.demote if item.strip()]
        if salience:
            lines.append("Prefer surfacing: " + ", ".join(salience) + ".")
        if demote:
            lines.append("De-emphasize: " + ", ".join(demote) + ".")
    return "\n".join(lines)


class PromptGuidance(Protocol):
    """Resolver seam consumed by prompt-build sites.

    Implementations return the advisory guideline for a workspace, or ``None``.
    They must never raise for an absent or unreadable guideline; an error while
    resolving guidance must degrade to ``None`` so prompt building is unaffected.
    """

    def curation_guideline(self, workspace_id: str) -> CurationGuideline | None: ...


def resolve_guidance_block(
    guidance: PromptGuidance | None,
    workspace_id: str,
    scope: GuidanceScope | None = None,
) -> str | None:
    """Resolve and render the advisory guidance block for ``workspace_id``.

    Prompt-build sites use this helper so guideline resolution never becomes a
    hard dependency of a prompt path: a missing resolver, an empty workspace
    id, a resolver exception, or an absent guideline all degrade to ``None``
    (ADR never-validate rule: guidance never becomes a hard dependency).

    ``scope`` follows :func:`render_guidance_block`: curation seams pass
    ``"curation"`` and never read the extraction section.
    """

    if guidance is None or not workspace_id:
        return None
    try:
        guideline = guidance.curation_guideline(workspace_id)
    except Exception:
        return None
    return render_guidance_block(guideline, scope=scope)


def resolve_guidance_stamp(
    guidance: PromptGuidance | None,
    workspace_id: str,
) -> dict[str, str | int] | None:
    """Resolve the descriptive provenance stamp for a workspace guideline.

    ADR step 4: when a guideline is in effect, maintenance events for the
    resulting operation record its ``guideline_digest`` and ``version`` so an
    operator can trace which advisory bias shaped a curated artifact. The
    stamp is descriptive provenance only: it never participates in
    authorization, validation, or any decision outcome (never-validate rule).

    Like :func:`resolve_guidance_block`, a missing resolver, an empty
    workspace id, a resolver exception, or an absent guideline all degrade to
    ``None`` so stamping never becomes a hard dependency of an operation.
    """

    if guidance is None or not workspace_id:
        return None
    try:
        guideline = guidance.curation_guideline(workspace_id)
    except Exception:
        return None
    if guideline is None:
        return None
    return {
        "guideline_digest": guideline.guideline_digest,
        "version": guideline.version,
    }


class CurationGuidelineStore:
    """Per-workspace guideline artifact storage under the data dir.

    Modeled on ``MaintenanceControl``: one JSON file per workspace, thread-safe
    writes, and corrupt-tolerant reads (a corrupt or foreign file reads as
    absent rather than raising, so prompt building never breaks). Reads are
    authorized by the calling context, which only ever asks for the workspace
    of the job being processed; the content check additionally guarantees a
    file bound to another workspace is never served.
    """

    def __init__(self, data_dir: str | os.PathLike[str]) -> None:
        self.root = Path(data_dir) / "curation"
        self._lock = threading.RLock()

    def _path(self, workspace_id: str) -> Path:
        safe = _NAME_UNSAFE.sub("_", workspace_id)[:64] or "ws"
        digest = hashlib.sha256(workspace_id.encode("utf-8")).hexdigest()[:16]
        return self.root / f"{safe}--{digest}.json"

    def read(self, workspace_id: str) -> CurationGuideline | None:
        """Return the guideline for ``workspace_id``, or ``None`` if absent.

        A missing, corrupt, non-object, invalid, or workspace-mismatched file
        all degrade to ``None``; this never raises.
        """

        try:
            raw = json.loads(self._path(workspace_id).read_text(encoding="utf-8"))
        except (FileNotFoundError, OSError, ValueError, json.JSONDecodeError):
            return None
        if not isinstance(raw, dict):
            return None
        try:
            guideline = CurationGuideline.model_validate(raw)
        except Exception:
            return None
        # Workspace isolation: never serve a guideline bound to another workspace.
        if guideline.workspace_id != workspace_id:
            return None
        return guideline

    def curation_guideline(self, workspace_id: str) -> CurationGuideline | None:
        """``PromptGuidance`` implementation; delegates to :meth:`read`."""

        return self.read(workspace_id)

    def write(self, guideline: CurationGuideline) -> None:
        """Persist ``guideline`` atomically for its own workspace."""

        if not guideline.workspace_id:
            raise ValueError("guideline requires a non-empty workspace_id")
        with self._lock:
            self.root.mkdir(parents=True, exist_ok=True)
            path = self._path(guideline.workspace_id)
            payload = json.dumps(
                guideline.model_dump(mode="json"), ensure_ascii=False, sort_keys=True
            )
            temp = path.with_name(path.name + ".tmp")
            temp.write_text(payload, encoding="utf-8")
            os.replace(temp, path)

    def clear(self, workspace_id: str) -> None:
        """Remove the guideline for ``workspace_id`` (idempotent)."""

        with self._lock:
            try:
                self._path(workspace_id).unlink()
            except FileNotFoundError:
                pass
