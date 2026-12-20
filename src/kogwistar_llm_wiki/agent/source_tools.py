"""Source and maintenance lookup helpers for the agent gateway."""

from __future__ import annotations

import json
from collections.abc import Mapping, Sequence
from pathlib import PurePosixPath
from typing import TYPE_CHECKING, Literal, cast
from urllib.parse import urlparse

from ..models import IngestPipelineRequest
from ..parsing.parse_views import ParseViewResolver
from ..utils import _temporary_namespace
from .gateway_source import (
    decode_metadata_mapping,
    fetch_source_text,
    validate_agent_source_uri,
    validate_supplied_provenance,
)
from .host import AgentGatewayHost, JsonObject, SourceDocumentRecord, ToolArguments

if TYPE_CHECKING:
    from ..workbench.workbench_api import WorkbenchApi

_MAX_SOURCE_DISCOVERY_NODES = 128


def _candidate_uri(candidate: Mapping[str, object]) -> str:
    metadata = candidate.get("metadata")
    if not isinstance(metadata, Mapping):
        return ""
    return str(metadata.get("source_uri") or "")


ProvenancePolicy = Literal["required", "optional", "disabled"]
ParseLimitValue = int | float | str


def _provenance_policy(value: object) -> ProvenancePolicy:
    policy = str(value or "optional").strip().lower()
    if policy not in {"required", "optional", "disabled"}:
        raise ValueError("provenance_policy must be required, optional, or disabled")
    return policy  # type: ignore[return-value]


def _parse_limits(value: object) -> dict[str, ParseLimitValue]:
    if value is None:
        return {}
    if not isinstance(value, Mapping):
        raise TypeError("parse_limits must be an object when supplied")
    limits: dict[str, ParseLimitValue] = {}
    for key, item in value.items():
        if not isinstance(key, str) or not isinstance(item, (int, float, str)):
            raise TypeError("parse_limits values must be scalar JSON values")
        limits[key] = item
    return limits


def _float_argument(value: object, default: float) -> float:
    if isinstance(value, bool):
        return float(value)
    if isinstance(value, (int, float)):
        return float(value)
    if isinstance(value, str):
        try:
            return float(value)
        except ValueError:
            return default
    return default


class AgentSourceMixin(AgentGatewayHost):
    """Keep source discovery and queue inspection out of the protocol façade."""

    api: WorkbenchApi

    def multimodal_capture(self, arguments: ToolArguments) -> JsonObject:
        return cast(JsonObject, self.api.multimodal_capture(arguments))

    def multimodal_index(self, arguments: ToolArguments) -> JsonObject:
        return cast(JsonObject, self.api.multimodal_index(arguments))

    def _source_request(
        self,
        arguments: ToolArguments,
        *,
        allow_existing_revision: bool = False,
    ) -> IngestPipelineRequest:
        workspace_id = str(arguments.get("workspace_id") or "").strip()
        source_uri = str(arguments.get("source_uri") or arguments.get("uri") or "").strip()
        raw_text = arguments.get("raw_text")
        if not workspace_id or not source_uri:
            raise ValueError("ingest requires workspace_id and source_uri")
        if raw_text is None:
            raw_text = fetch_source_text(source_uri)
        if not isinstance(raw_text, str) or not raw_text.strip():
            raise ValueError("ingest requires non-empty raw_text or a fetchable source_uri")
        validate_agent_source_uri(source_uri)
        policy = _provenance_policy(arguments.get("provenance_policy"))
        provenance = arguments.get("provenance")
        if provenance is not None and not isinstance(provenance, Mapping):
            raise ValueError("provenance must be an object when supplied")
        if policy == "required" and not isinstance(provenance, Mapping):
            raise ValueError("required provenance was not supplied")
        parse_limits = _parse_limits(arguments.get("parse_limits"))
        if isinstance(provenance, Mapping):
            validate_supplied_provenance(
                provenance,
                workspace_id=workspace_id,
                source_uri=source_uri,
                raw_text=raw_text,
                require_identity=policy == "required",
            )
            if provenance.get("source_revision_id") and not allow_existing_revision:
                raise ValueError(
                    "provenance source_revision_id cannot be resolved for a new source; use reingest"
                )
        title = str(arguments.get("title") or PurePosixPath(urlparse(source_uri).path).name or source_uri)
        request = IngestPipelineRequest(
            workspace_id=workspace_id,
            source_uri=source_uri,
            title=title,
            raw_text=raw_text,
            source_format=str(arguments.get("source_format") or "text"),
            operation_mode=str(arguments.get("operation_mode") or "parse_first"),
            parser_mode=str(arguments.get("parser_mode") or "heuristic"),
            parser_lane=str(arguments.get("parser_lane") or "page_index"),
            promotion_mode=str(arguments.get("promotion_mode") or "pending"),
            auto_accept_threshold=_float_argument(arguments.get("auto_accept_threshold"), 0.95),
            auto_accept_mode=str(arguments.get("auto_accept_mode") or "threshold"),
            approval_mode=str(arguments.get("approval_mode") or "automatic"),
            llm_provider=str(arguments.get("llm_provider"))
            if arguments.get("llm_provider") is not None
            else None,
            llm_model=str(arguments.get("llm_model"))
            if arguments.get("llm_model") is not None
            else None,
            provenance_policy=policy,
            provenance=dict(provenance) if isinstance(provenance, Mapping) else None,
            parse_limits=parse_limits,
        )
        declared_source_id = (
            str((provenance or {}).get("source_document_id") or "").strip()
            if isinstance(provenance, Mapping)
            else ""
        )
        if declared_source_id:
            expected_source_id = self.api.pipeline._source_document_id(request)
            if declared_source_id != expected_source_id:
                raise ValueError("provenance source_document_id does not match request source identity")
        return request

    def _load_source_request(
        self,
        *,
        workspace_id: str,
        source_uri: str = "",
        source_document_id: str = "",
        candidates: Sequence[SourceDocumentRecord] | None = None,
    ) -> IngestPipelineRequest | None:
        if candidates is None:
            candidates = self._source_documents(workspace_id)
        by_id = next(
            (item for item in candidates if source_document_id and str(item["id"]) == source_document_id),
            None,
        )
        by_uri = next((item for item in candidates if source_uri and _candidate_uri(item) == source_uri), None)
        if by_id is not None and by_uri is not None and str(by_id["id"]) != str(by_uri["id"]):
            raise ValueError("source_document_id and source_uri identify different sources")
        candidate = by_id or by_uri
        if candidate is None:
            return None
        raw_metadata = candidate.get("metadata")
        if not isinstance(raw_metadata, Mapping):
            raise TypeError("source metadata is not a mapping")
        return self._source_request_from_candidate(
            workspace_id=workspace_id,
            source_id=str(candidate.get("id") or ""),
            metadata={str(key): value for key, value in raw_metadata.items()},
            content=str(candidate.get("content") or ""),
        )
    def _load_source_request_by_id(
        self, *, workspace_id: str, source_document_id: str
    ) -> IngestPipelineRequest | None:
        """Resolve a requested source through its active revision, without catalog scans."""
        ns = self.api.pipeline.namespaces_for(workspace_id)
        resolver = ParseViewResolver(
            self.api.pipeline.engines.conversation.meta_sqlite,
            workspace_id=workspace_id,
        )
        with _temporary_namespace(self.api.pipeline.engines.kg, ns.source_space):
            resolution = resolver.resolve(
                source_document_id,
                fallback_revision_document_id=source_document_id,
            )
            if not resolution.revision_document_id:
                return None
            try:
                document = self.api.pipeline.engines.kg.read.get_document(
                    resolution.revision_document_id
                )
            except ValueError:
                return None
        metadata = dict(document.metadata or {})
        declared_workspace = str(metadata.get("workspace_id") or "").strip()
        if not declared_workspace:
            # workspace_id may be nested inside the metadata JSON string
            raw_metadata = metadata.get("metadata")
            if isinstance(raw_metadata, str):
                try:
                    parsed = json.loads(raw_metadata)
                    if isinstance(parsed, dict):
                        declared_workspace = str(parsed.get("workspace_id") or "").strip()
                except (json.JSONDecodeError, TypeError):
                    pass
        if declared_workspace != workspace_id:
            return None
        declared_source_id = str(
            metadata.get("logical_source_document_id")
            or metadata.get("source_document_id")
            or ""
        ).strip()
        if declared_source_id and declared_source_id != source_document_id:
            return None
        return self._source_request_from_candidate(
            workspace_id=workspace_id,
            source_id=source_document_id,
            metadata=metadata,
            content=str(document.content or ""),
        )

    @staticmethod
    def _source_request_from_candidate(
        *,
        workspace_id: str,
        source_id: str,
        metadata: JsonObject,
        content: str,
    ) -> IngestPipelineRequest:
        return IngestPipelineRequest(
            workspace_id=workspace_id,
            source_uri=str(metadata.get("source_uri") or ""),
            title=str(metadata.get("title") or source_id),
            raw_text=content,
            source_format=str(metadata.get("source_format") or "text"),
            operation_mode=str(metadata.get("operation_mode") or "parse_first"),
            parser_mode=str(metadata.get("parser_mode") or "heuristic"),
            parser_lane=str(metadata.get("parser_lane") or "page_index"),
            promotion_mode=str(metadata.get("promotion_mode") or "pending"),
            provenance_policy=_provenance_policy(metadata.get("provenance_policy")),
            provenance=cast(
                dict[str, object] | None,
                decode_metadata_mapping(metadata.get("provenance")),
            ),
            parse_limits=_parse_limits(metadata.get("parse_limits")),
        )

    def _source_documents(self, workspace_id: str) -> list[SourceDocumentRecord]:
        ns = self.api.pipeline.namespaces_for(workspace_id)
        with _temporary_namespace(self.api.pipeline.engines.kg, ns.source_space):
            nodes = self.api.pipeline.engines.kg.read.get_nodes(
                limit=_MAX_SOURCE_DISCOVERY_NODES + 1,
                include=["documents", "metadatas"],
            )
        if len(nodes) > _MAX_SOURCE_DISCOVERY_NODES:
            raise ValueError(
                "topic-based maintenance source discovery is limited to "
                f"{_MAX_SOURCE_DISCOVERY_NODES} source-graph nodes; pass explicit "
                "source_document_ids to target a larger workspace"
            )
        resolver = ParseViewResolver(
            self.api.pipeline.engines.conversation.meta_sqlite,
            workspace_id=workspace_id,
        )
        candidates_by_source: dict[str, list[tuple[int, str, SourceDocumentRecord]]] = {}
        for node in nodes:
            metadata = dict(getattr(node, "metadata", {}) or {})
            if metadata.get("graph_space") != "source" and metadata.get("artifact_kind") != "source_revision":
                continue
            declared_workspace = str(metadata.get("workspace_id") or "").strip()
            if declared_workspace != workspace_id:
                continue
            source_id = str(
                metadata.get("logical_source_document_id")
                or metadata.get("source_document_id")
                or metadata.get("doc_id")
                or ""
            ).strip()
            raw_text = metadata.get("source_raw_text")
            if not isinstance(raw_text, str):
                raw_text = getattr(node, "content", None)
            if not source_id or not isinstance(raw_text, str):
                continue
            revision_document_id = str(metadata.get("revision_document_id") or "").strip()
            if not revision_document_id and metadata.get("legacy_alias"):
                revision_document_id = source_id
            try:
                created_at_ms = int(metadata.get("created_at_ms") or 0)
            except (TypeError, ValueError):
                created_at_ms = 0
            candidate: SourceDocumentRecord = {
                "id": source_id,
                "metadata": metadata,
                "content": raw_text,
                "revision_document_id": revision_document_id,
            }
            candidates_by_source.setdefault(source_id, []).append(
                (created_at_ms, revision_document_id, candidate)
            )

        result: list[SourceDocumentRecord] = []
        for source_id, candidates in candidates_by_source.items():
            fallback_revision = max(candidates, key=lambda item: item[0])[1]
            resolution = resolver.resolve(
                source_id,
                fallback_revision_document_id=fallback_revision,
            )
            active = [
                item
                for item in candidates
                if item[1] and item[1] == resolution.revision_document_id
            ]
            if not active and not resolution.is_legacy:
                continue
            selected = max(
                active or candidates,
                key=lambda item: (
                    1 if item[2]["metadata"].get("artifact_kind") == "source_revision" else 0,
                    item[0],
                ),
            )
            result.append(selected[2])
        return result

    def _source_ids_for_topic(
        self,
        workspace_id: str,
        topic: str,
        *,
        candidates: Sequence[SourceDocumentRecord] | None = None,
    ) -> list[str]:
        terms = {term.lower() for term in topic.split() if len(term) > 2}
        matches = []
        if candidates is None:
            candidates = self._source_documents(workspace_id)
        for item in candidates:
            haystack = " ".join(
                [str(item["content"]), json.dumps(item["metadata"], sort_keys=True)]
            ).lower()
            if not terms or any(term in haystack for term in terms):
                matches.append(str(item["id"]))
        return matches

    def _maintenance_jobs(
        self,
        workspace_id: str,
        *,
        source_document_id: str | None = None,
        errors: list[str] | None = None,
    ) -> list[dict[str, object]]:
        ns = self.api.pipeline.namespaces_for(workspace_id)
        jobs = []
        for status in ("PENDING", "DOING", "DONE", "FAILED"):
            try:
                rows = self.api.pipeline.engines.conversation.jobs.list(
                    namespace=ns.maintenance_jobs,
                    status=status,
                    limit=10_000,
                )
            except Exception as exc:
                if errors is not None:
                    errors.append(f"{type(exc).__name__}: {exc}")
                rows = []
            for job in rows:
                if source_document_id and str(job.entity_id) != source_document_id:
                    continue
                public_status = "completed" if status == "DONE" else status.lower()
                jobs.append(
                    {
                        "job_id": str(job.job_id),
                        "status": public_status,
                        "entity_id": str(job.entity_id),
                        "job_kind": str(job.job_kind),
                        "payload": dict(job.payload),
                    }
                )
        return jobs
