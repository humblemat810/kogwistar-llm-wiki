"""Gateway mixin for the ontology-driven document_edit MCP tool.

Implements page-group assembly over source_document nodes using the
page-document-assembler ontology
(:mod:`kogwistar_llm_wiki.ontology.resolver`). Every edit proposal passes
ontology validation before reaching propose/confirm; arbitrary graph editing
is never exposed.

Backed by a per-workspace DocumentEditStore under the data dir (same pattern
as CurationGuidelineStore). The store and resolver are optional: when absent,
document_edit returns a no_workspace_ontology error.
"""

from __future__ import annotations

import hashlib
import json
import os
import threading
import time
from pathlib import Path
from typing import cast

from ..ontology.resolver import (
    EditValidationResult,
    OntologyResolver,
    CitedSpan,
)
from .document_edit_apply import apply_document_edit
from .host import AgentGatewayHost, JsonObject, ToolArguments

__all__ = [
    "AgentDocumentEditToolsMixin",
    "DocumentEditProposal",
    "DocumentEditStore",
    "build_document_edit_proposal",
    "compute_document_edit_digest",
]


_NAME_UNSAFE_PATTERN = __import__("re").compile(r"[^A-Za-z0-9._-]")


def _workspace_name_safe(workspace_id: str) -> str:
    safe = _NAME_UNSAFE_PATTERN.sub("_", workspace_id)
    return safe[:64] or "ws"


class DocumentEditProposal:
    """A validated document_edit proposal, ready for propose/confirm.

    Frozen after construction; carries the ontology validation result plus
    a content digest so provenance stamping can trace which bias shaped
    the edit decision.
    """

    def __init__(
        self,
        workspace_id: str,
        operation: str,
        document_id: str | None,
        page_node_ids: tuple[str, ...],
        source_cluster_id: str | None,
        validation: EditValidationResult,
        digest: str,
        updated_at_ms: int,
        target_node_id: str | None = None,
        replacement_node_id: str | None = None,
        reason: str | None = None,
    ) -> None:
        self.workspace_id = workspace_id
        self.operation = operation
        self.document_id = document_id
        self.page_node_ids = page_node_ids
        self.source_cluster_id = source_cluster_id
        self.validation = validation
        self.digest = digest
        self.updated_at_ms = updated_at_ms
        self.target_node_id = target_node_id
        self.replacement_node_id = replacement_node_id
        self.reason = reason

    def model_dump(self) -> dict[str, object]:
        return {
            "workspace_id": self.workspace_id,
            "operation": self.operation,
            "document_id": self.document_id,
            "page_node_ids": list(self.page_node_ids),
            "source_cluster_id": self.source_cluster_id,
            "valid": self.validation.valid,
            "errors": list(self.validation.errors),
            "proposed_mutations": list(self.validation.proposed_mutations),
            "digest": self.digest,
            "updated_at_ms": self.updated_at_ms,
            "target_node_id": self.target_node_id,
            "replacement_node_id": self.replacement_node_id,
            "reason": self.reason,
        }


def compute_document_edit_digest(
    workspace_id: str,
    operation: str,
    document_id: str | None,
    page_node_ids: tuple[str, ...],
    source_cluster_id: str | None,
    version: int = 1,
    topic_node_id: str | None = None,
    claim_node_id: str | None = None,
    target_node_id: str | None = None,
    replacement_node_id: str | None = None,
    reason: str | None = None,
) -> str:
    payload: dict[str, object] = {
        "version": version,
        "workspace_id": workspace_id,
        "operation": operation,
        "document_id": document_id,
        "page_node_ids": sorted(page_node_ids),
        "source_cluster_id": source_cluster_id,
    }
    # Optional topology identifiers only enter the digest when set, so legacy
    # operation digests stay byte-stable across this extension.
    if topic_node_id is not None:
        payload["topic_node_id"] = topic_node_id
    if claim_node_id is not None:
        payload["claim_node_id"] = claim_node_id
    if target_node_id is not None:
        payload["target_node_id"] = target_node_id
    if replacement_node_id is not None:
        payload["replacement_node_id"] = replacement_node_id
    if reason is not None:
        payload["reason"] = reason
    canonical = json.dumps(payload, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    return "sha256:" + hashlib.sha256(canonical.encode("utf-8")).hexdigest()


def build_document_edit_proposal(
    workspace_id: str,
    operation: str,
    document_id: str | None,
    page_node_ids: tuple[str, ...],
    source_cluster_id: str | None,
    validation: EditValidationResult,
    version: int = 1,
    updated_at_ms: int | None = None,
    topic_node_id: str | None = None,
    claim_node_id: str | None = None,
    target_node_id: str | None = None,
    replacement_node_id: str | None = None,
    reason: str | None = None,
) -> DocumentEditProposal:
    if not workspace_id:
        raise ValueError("workspace_id is required")
    digest = compute_document_edit_digest(
        workspace_id=workspace_id,
        operation=operation,
        document_id=document_id,
        page_node_ids=page_node_ids,
        source_cluster_id=source_cluster_id,
        version=version,
        topic_node_id=topic_node_id,
        claim_node_id=claim_node_id,
        target_node_id=target_node_id,
        replacement_node_id=replacement_node_id,
        reason=reason,
    )
    return DocumentEditProposal(
        workspace_id=workspace_id,
        operation=operation,
        document_id=document_id,
        page_node_ids=page_node_ids,
        source_cluster_id=source_cluster_id,
        validation=validation,
        digest=digest,
        updated_at_ms=int(time.time() * 1000) if updated_at_ms is None else int(updated_at_ms),
    )


class DocumentEditStore:
    """Per-workspace document edit proposal storage under the data dir.

    Modeled on CurationGuidelineStore: one JSON file per workspace, thread-safe
    writes, corrupt-tolerant reads.
    """

    def __init__(self, data_dir: str | os.PathLike[str]) -> None:
        self.root = Path(data_dir) / "document_edit"
        self._lock = threading.RLock()

    def _path(self, workspace_id: str) -> Path:
        safe = _workspace_name_safe(workspace_id)
        digest = hashlib.sha256(workspace_id.encode("utf-8")).hexdigest()[:16]
        return self.root / f"{safe}--{digest}.json"

    def read(self, workspace_id: str) -> dict[str, DocumentEditProposal] | None:
        try:
            raw = json.loads(self._path(workspace_id).read_text(encoding="utf-8"))
        except (FileNotFoundError, OSError, ValueError, json.JSONDecodeError):
            return None
        if not isinstance(raw, dict):
            return None
        result: dict[str, DocumentEditProposal] = {}
        for key, item in raw.items():
            if not isinstance(item, dict):
                continue
            try:
                proposal = DocumentEditProposal(
                    workspace_id=str(item["workspace_id"]),
                    operation=str(item["operation"]),
                    document_id=item.get("document_id"),
                    page_node_ids=tuple(str(n) for n in item.get("page_node_ids", [])),
                    source_cluster_id=item.get("source_cluster_id"),
                    validation=_restore_validation(item),
                    digest=str(item["digest"]),
                    updated_at_ms=int(item["updated_at_ms"]),
                    target_node_id=item.get("target_node_id"),
                    replacement_node_id=item.get("replacement_node_id"),
                    reason=item.get("reason"),
                )
                result[key] = proposal
            except Exception:
                continue
        return result or None

    def write(self, proposal: DocumentEditProposal) -> None:
        if not proposal.workspace_id:
            raise ValueError("proposal requires a non-empty workspace_id")
        key = f"{proposal.operation}:{proposal.document_id or 'all'}"
        with self._lock:
            self.root.mkdir(parents=True, exist_ok=True)
            path = self._path(proposal.workspace_id)
            existing: dict[str, object] = {}
            if path.exists():
                try:
                    existing = json.loads(path.read_text(encoding="utf-8"))
                except (ValueError, json.JSONDecodeError):
                    existing = {}
            existing[key] = proposal.model_dump()
            payload = json.dumps(existing, ensure_ascii=False, sort_keys=True)
            temp = path.with_name(path.name + ".tmp")
            temp.write_text(payload, encoding="utf-8")
            os.replace(temp, path)

    def clear(self, workspace_id: str) -> None:
        with self._lock:
            try:
                self._path(workspace_id).unlink()
            except FileNotFoundError:
                pass


def _restore_validation(item: dict[str, object]) -> EditValidationResult:
    mutations = item.get("proposed_mutations", [])
    if not isinstance(mutations, list):
        mutations = []
    return EditValidationResult(
        valid=bool(item.get("valid", False)),
        errors=tuple(str(e) for e in item.get("errors", [])),
        proposed_mutations=tuple(
            cast(dict[str, object], m) for m in mutations if isinstance(m, dict)
        ),
        source_cluster_id=item.get("source_cluster_id"),
    )


class AgentDocumentEditToolsMixin(AgentGatewayHost):
    """Supplies ``document_edit`` plus the store/resolver attributes it needs."""

    document_edit_store: DocumentEditStore | None = None
    ontology_resolver: OntologyResolver | None = None

    def document_edit(self, arguments: ToolArguments) -> JsonObject:
        workspace_id = str(arguments.get("workspace_id") or "").strip()
        if not workspace_id:
            return {"valid": False, "errors": ["workspace_id_required"]}
        store = self.document_edit_store
        resolver = self.ontology_resolver
        if store is None or resolver is None:
            return {"valid": False, "errors": ["no_workspace_ontology"]}
        operation = str(arguments.get("operation") or "validate")
        document_id = str(arguments.get("document_id") or "").strip() or None
        page_node_ids = tuple(str(n) for n in arguments.get("page_node_ids", []) or [])
        source_cluster_id = str(arguments.get("source_cluster_id") or "").strip() or None
        page_number_raw = arguments.get("page_number_map") or {}
        page_number_map: dict[str, int] = {}
        if isinstance(page_number_raw, dict):
            for k, v in page_number_raw.items():
                try:
                    page_number_map[str(k)] = int(v)
                except (TypeError, ValueError):
                    pass
        target_spans = _parse_cited_spans(arguments.get("target_spans"))
        source_texts = _parse_source_texts(arguments.get("source_texts"))
        origin_starts = _parse_origin_starts(arguments.get("origin_starts"))
        topic_node_id = str(arguments.get("topic_node_id") or "").strip() or None
        topic = str(arguments.get("topic") or "").strip() or None
        claim_node_id = str(arguments.get("claim_node_id") or "").strip() or None
        claim_type = str(arguments.get("claim_type") or "").strip() or None
        description = str(arguments.get("description") or "").strip() or None
        confidence_raw = arguments.get("confidence")
        confidence: float | None = None
        if confidence_raw is not None:
            try:
                confidence = float(cast(object, confidence_raw))
            except (TypeError, ValueError):
                confidence = None
        evidence_node_ids = tuple(
            str(n) for n in arguments.get("evidence_node_ids", []) or []
        )
        target_node_id = str(arguments.get("target_node_id") or "").strip() or None
        replacement_node_id = str(arguments.get("replacement_node_id") or "").strip() or None
        reason = str(arguments.get("reason") or "").strip() or None
        validation = resolver.validate_edit(
            workspace_id=workspace_id,
            operation=operation,
            document_id=document_id,
            page_node_ids=page_node_ids,
            source_cluster_id=source_cluster_id,
            page_number_map=page_number_map,
            cited_spans=target_spans,
            source_texts=source_texts,
            origin_starts=origin_starts,
            topic_node_id=topic_node_id,
            topic=topic,
            claim_node_id=claim_node_id,
            claim_type=claim_type,
            description=description,
            confidence=confidence,
            evidence_node_ids=evidence_node_ids,
            target_node_id=target_node_id,
            replacement_node_id=replacement_node_id,
            reason=reason,
        )
        proposal = build_document_edit_proposal(
            workspace_id=workspace_id,
            operation=operation,
            document_id=document_id,
            page_node_ids=page_node_ids,
            source_cluster_id=source_cluster_id,
            validation=validation,
            topic_node_id=topic_node_id,
            claim_node_id=claim_node_id,
            target_node_id=target_node_id,
            replacement_node_id=replacement_node_id,
            reason=reason,
        )
        apply_requested = bool(arguments.get("apply", True))
        if validation.valid and apply_requested:
            package = resolver.package
            endpoint_namespaces = (
                package.endpoint_resolution.namespaces
                if package is not None and package.endpoint_resolution is not None
                else None
            )
            apply_result = apply_document_edit(
                self.api.pipeline.engines,
                proposal,
                endpoint_namespaces=endpoint_namespaces,
            )
            store.write(proposal)
        elif validation.valid:
            apply_result = {
                "applied": False,
                "apply_errors": [],
                "proposal_only": True,
            }
            store.write(proposal)
        else:
            apply_result = {
                "applied": False,
                "apply_errors": list(validation.errors),
            }
        return {
            "operation": operation,
            "workspace_id": workspace_id,
            "document_id": document_id,
            "valid": validation.valid,
            "errors": list(validation.errors),
            "proposed_mutations": list(validation.proposed_mutations),
            "source_cluster_id": validation.source_cluster_id,
            "digest": proposal.digest,
            "apply": apply_result,
        }


def _parse_cited_spans(raw: object) -> dict[str, CitedSpan]:
    """Parse the MCP ``target_spans`` argument into typed CitedSpan values.

    Each value is a mapping with optional ``doc_id``, ``excerpt``,
    ``start_char``, ``end_char`` (exclusive; ``-1`` marks end-of-source) and
    ``source_cluster_id`` keys, mirroring core ``Span`` offset fields.
    """
    result: dict[str, CitedSpan] = {}
    if not isinstance(raw, dict):
        return result
    for node_id, item in raw.items():
        if not isinstance(item, dict):
            continue
        start_char = _optional_int(item.get("start_char"))
        end_char = _optional_int(item.get("end_char"))
        result[str(node_id)] = CitedSpan(
            doc_id=str(item["doc_id"]) if item.get("doc_id") else None,
            excerpt=str(item.get("excerpt") or ""),
            start_char=start_char,
            end_char=end_char,
            source_cluster_id=str(item["source_cluster_id"])
            if item.get("source_cluster_id")
            else None,
        )
    return result


def _parse_source_texts(raw: object) -> dict[str, str]:
    result: dict[str, str] = {}
    if not isinstance(raw, dict):
        return result
    for node_id, text in raw.items():
        if isinstance(text, str):
            result[str(node_id)] = text
    return result


def _parse_origin_starts(raw: object) -> dict[str, int]:
    result: dict[str, int] = {}
    if not isinstance(raw, dict):
        return result
    for node_id, value in raw.items():
        parsed = _optional_int(value)
        if parsed is not None:
            result[str(node_id)] = parsed
    return result


def _optional_int(value: object) -> int | None:
    if value is None or isinstance(value, bool):
        return None
    if isinstance(value, int):
        return value
    try:
        return int(cast(object, value))
    except (TypeError, ValueError):
        return None
