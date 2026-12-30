"""Transport-neutral workbench API adapter.

HTTP, CLI, and local desktop callers can share this adapter.  It intentionally
contains no web framework and delegates all graph access to ``IngestPipeline``.
"""

from __future__ import annotations

import base64
import binascii
import hashlib
import inspect
import json
import threading
import time
import uuid
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from typing import Protocol, cast

from kogwistar.json_types import JsonObject, JsonValue

from ..compose.options import ComposeOptions, validate_options
from ..compose.rendering import render_compose
from ..compose.validation import check_compose_text
from ..configuration.resource_authorizer import ResourceAuthorizer
from ..configuration.settings_service import SettingsService
from ..configuration.workspace import GraphSpace
from ..disambiguation.contact_book import (
    ContactObservationProvider,
    ContactScanObservationProvider,
    build_address_book_projection,
    compose_contact_observation_providers,
)
from ..disambiguation.contact_matching import (
    AuthorizeContactStream,
    ContactIdentityObservation,
    contact_evidence_snapshot_id,
    contact_match_basis,
)
from ..disambiguation.disambiguation_contracts import DisambiguationDecisionKind
from ..disambiguation.service import DisambiguationService
from ..embeddings.multimodal_dereference import EmbeddingReferenceDereferencer
from ..embeddings.multimodal_projection import (
    AssetResolver,
    MultimodalSearchHit,
    MultimodalSourceUnit,
)
from ..embeddings.multimodal_remote import EmbeddingServiceUnavailable
from ..embeddings.retrieval_experiment import (
    RetrievalBatch,
    pipeline_multimodal_retriever,
)
from ..ingest_pipeline import IngestPipeline
from ..maintenance.crosslink_reviews import CrosslinkGroupReviewService
from ..maintenance.maintenance_patch_apply import apply_maintenance_patch_for_scope
from ..maintenance.maintenance_patches import MaintenancePatch
from ..memory import MemoryService
from ..providers.model_catalog import available_models
from .investigation_history import InvestigationHistoryRecord
from .semantic_lens import (
    InvestigationOutcome,
    RetrievalMode,
    SemanticLensRequest,
    SemanticLensSnapshot,
    validate_edit_proposal,
)
from .workbench import KnowledgeWorkbench, WorkbenchMode
from .workbench_background import (
    CodexWorkbenchDispatcher,
    CodexWorkbenchWorker,
    ProgressCallback,
    WorkbenchInteraction,
    WorkbenchInteractionStore,
)
from .workbench_cockpit import (
    CockpitResponder,
    WorkbenchCockpit,
    validate_cockpit_proposal,
)


class AgentResponder(Protocol):
    """Produce a synchronous answer for one semantic-lens request."""

    def __call__(self, request: SemanticLensRequest, snapshot: SemanticLensSnapshot, /) -> str: ...


class ProgressAgentResponder(Protocol):
    """Produce an answer while reporting bounded progress callbacks."""

    def __call__(
        self,
        request: SemanticLensRequest,
        snapshot: SemanticLensSnapshot,
        progress: ProgressCallback,
        /,
    ) -> str: ...


class TraceSink(Protocol):
    """Receive one structured workbench trace event."""

    def __call__(self, event: dict[str, object], /) -> None: ...


class MultimodalNamespaceResolver(Protocol):
    """Return namespaces visible to a workspace for multimodal retrieval."""

    def __call__(self, workspace_id: str, /) -> Sequence[str]: ...


class MultimodalSourceMapResolver(Protocol):
    """Resolve one source unit to an authorized source-map payload."""

    def __call__(
        self, unit: MultimodalSourceUnit, /
    ) -> Mapping[str, object] | None: ...

_MAX_CONTACT_PAGE_SIZE = 1000
_MAX_CONTACT_SNAPSHOT_ITEMS = 5000
_MAX_CONTACT_CURSOR_CHARS = 4096
_MAX_CONTACT_QUERY_CHARS = 200


def _payload_int(value: object, default: int) -> int:
    if value is None:
        return default
    if isinstance(value, bool):
        return int(value)
    if isinstance(value, int):
        return value
    if isinstance(value, float):
        return int(value)
    try:
        return int(str(value))
    except ValueError:
        return default


def _payload_float(value: object, default: float) -> float:
    if value is None:
        return default
    if isinstance(value, (int, float)) and not isinstance(value, bool):
        return float(value)
    try:
        return float(str(value))
    except ValueError:
        return default


def _payload_strings(value: object) -> tuple[str, ...]:
    if not isinstance(value, (list, tuple)):
        return ()
    return tuple(str(item) for item in value if item)


def _multimodal_hit_payload(hit: MultimodalSearchHit) -> dict[str, object]:
    return {
        "view_id": hit.view_id,
        "score": hit.score,
        "source_id": hit.source_id,
        "source_revision_id": hit.source_revision_id,
        "modality": hit.modality,
        "locator": hit.locator,
        "metadata": dict(hit.metadata),
        "embedding_reference_id": hit.embedding_reference_id,
        "dereference_status": hit.dereference_status,
        "multimodal_span": (
            hit.multimodal_span.model_dump(mode="json")
            if hit.multimodal_span is not None
            else None
        ),
    }


@dataclass(frozen=True, slots=True)
class _ContactObservationSource:
    provider: ContactObservationProvider
    owns_stream: AuthorizeContactStream
    authorize_stream: AuthorizeContactStream
    scan_provider: ContactScanObservationProvider | None = None


def _normalize_contact_query(query: str) -> str:
    if not isinstance(query, str):
        raise TypeError("contact query must be a string")
    if len(query) > _MAX_CONTACT_QUERY_CHARS:
        raise ValueError(f"contact query must be at most {_MAX_CONTACT_QUERY_CHARS} characters")
    return " ".join(query.casefold().split())


def _contact_snapshot_fingerprint(
    items: Sequence[Mapping[str, object]], *, query: str = ""
) -> str:
    payload = json.dumps(
        {"query": query, "results": items},
        ensure_ascii=False,
        sort_keys=True,
        separators=(",", ":"),
    ).encode("utf-8")
    return hashlib.sha256(payload).hexdigest()


def _encode_contact_cursor(
    *, workspace_id: str, kind: str, snapshot_fingerprint: str, offset: int
) -> str:
    payload = json.dumps(
        {
            "v": 1,
            "workspace": hashlib.sha256(workspace_id.encode("utf-8")).hexdigest(),
            "kind": kind,
            "snapshot": snapshot_fingerprint,
            "offset": offset,
        },
        sort_keys=True,
        separators=(",", ":"),
    ).encode("utf-8")
    return base64.urlsafe_b64encode(payload).decode("ascii").rstrip("=")


def _decode_contact_cursor(
    token: str | None,
    *,
    workspace_id: str,
    kind: str,
    snapshot_fingerprint: str,
    item_count: int,
) -> int:
    if token is None:
        return 0
    if not isinstance(token, str) or not token or len(token) > _MAX_CONTACT_CURSOR_CHARS:
        raise ValueError("contact directory cursor is invalid")
    try:
        raw = base64.b64decode(
            token + "=" * (-len(token) % 4), altchars=b"-_", validate=True
        )
        payload = json.loads(raw)
    except (binascii.Error, UnicodeDecodeError, ValueError) as exc:
        raise ValueError("contact directory cursor is invalid") from exc
    expected = {
        "v": 1,
        "workspace": hashlib.sha256(workspace_id.encode("utf-8")).hexdigest(),
        "kind": kind,
        "snapshot": snapshot_fingerprint,
    }
    if not isinstance(payload, Mapping) or any(
        payload.get(key) != value for key, value in expected.items()
    ):
        raise ValueError("contact directory cursor is stale or does not match request")
    offset = payload.get("offset")
    if type(offset) is not int or not 0 <= offset <= item_count:
        raise ValueError("contact directory cursor is invalid")
    return offset


class WorkbenchApi:
    def __init__(
        self,
        pipeline: IngestPipeline,
        *,
        agent_responder: AgentResponder | ProgressAgentResponder | None = None,
        cockpit_responder: CockpitResponder | None = None,
        codex_worker_count: int = 0,
        trace_sink: TraceSink | None = None,
        settings_path: str | None = None,
        resource_authorizer: ResourceAuthorizer | None = None,
        contact_authorize_stream: AuthorizeContactStream | None = None,
        contact_observation_provider: ContactObservationProvider | None = None,
        multimodal_asset_resolver: AssetResolver | None = None,
        multimodal_dereferencer: EmbeddingReferenceDereferencer | None = None,
        multimodal_allowed_namespaces: MultimodalNamespaceResolver | None = None,
        multimodal_source_map_resolver: MultimodalSourceMapResolver | None = None,
    ) -> None:
        self.pipeline = pipeline
        self.codex_memory = MemoryService(pipeline.engines)
        self.settings = SettingsService(
            pipeline,
            path=settings_path,
            codex_memory=self.codex_memory,
        )
        self.agent_responder = agent_responder
        self.cockpit_responder = cockpit_responder
        self._resource_authorizer = resource_authorizer
        self._multimodal_asset_resolver = multimodal_asset_resolver
        self._multimodal_dereferencer = multimodal_dereferencer
        self._multimodal_allowed_namespaces = multimodal_allowed_namespaces
        self._multimodal_source_map_resolver = multimodal_source_map_resolver or getattr(
            pipeline, "resolve_multimodal_source_map", None
        )
        self._contact_authorize_stream = contact_authorize_stream or (
            lambda _workspace_id, _stream_id: False
        )
        self._contact_acl_configured = contact_authorize_stream is not None
        self._contact_observation_provider = contact_observation_provider
        self._contact_observation_sources: dict[str, _ContactObservationSource] = {}
        self._composed_contact_observation_provider: ContactObservationProvider | None = None
        self.interactions = WorkbenchInteractionStore(pipeline.engines)
        self._confirmation_locks: dict[tuple[str, str], threading.Lock] = {}
        self._confirmation_locks_guard = threading.Lock()
        self.dispatcher: CodexWorkbenchDispatcher | None = None
        if codex_worker_count > 0:
            if agent_responder is None and cockpit_responder is None:
                raise ValueError("Codex background workers require an agent_responder or cockpit_responder")
            worker = CodexWorkbenchWorker(
                pipeline.engines,
                execute_turn=self._execute_background_turn,
                trace_sink=trace_sink,
            )
            self.dispatcher = CodexWorkbenchDispatcher(worker, worker_count=codex_worker_count)

    def authorize_resource(
        self, workspace_id: str, resource_type: str, resource_id: str, action: str
    ) -> bool:
        """Fail closed unless the host supplies an application resource ACL."""
        authorizer = self._resource_authorizer
        return bool(
            authorizer
            and authorizer(workspace_id, resource_type, resource_id, action)
        )

    def multimodal_capture(self, payload: Mapping[str, object]) -> dict[str, object]:
        """Capture trusted, revision-bound multimodal projection units.

        This is deliberately a capture operation only.  It does not accept
        embedding references supplied by a caller and it never writes graph
        truth from a projection payload.
        """
        workspace_id = str(payload.get("workspace_id") or "").strip()
        raw_units = payload.get("units")
        if not workspace_id or not isinstance(raw_units, list) or not raw_units:
            raise ValueError("multimodal_capture requires workspace_id and a non-empty units list")
        if len(raw_units) > 100:
            raise ValueError("multimodal_capture accepts at most 100 units")
        units: list[MultimodalSourceUnit] = []
        for raw_unit in raw_units:
            if not isinstance(raw_unit, Mapping):
                raise TypeError("multimodal_capture units must be objects")
            if raw_unit.get("embedding_reference") is not None:
                raise ValueError("embedding_reference is host-generated and cannot be supplied")
            unit = MultimodalSourceUnit.from_payload(raw_unit)
            if unit.workspace_id != workspace_id:
                raise PermissionError("multimodal unit belongs to a different workspace")
            source_namespace = unit.source_namespace or workspace_id
            if source_namespace != workspace_id and not self.authorize_resource(
                workspace_id, "source_namespace", source_namespace, "write"
            ):
                raise PermissionError("source namespace is not authorized for this workspace")
            if not self.authorize_resource(workspace_id, "source", unit.source_id, "write"):
                raise PermissionError("source is not authorized for multimodal capture")
            if not self.authorize_resource(
                workspace_id, "source_revision", unit.source_revision_id, "write"
            ):
                raise PermissionError("source revision is not authorized for multimodal capture")
            source_map_resolver = self._multimodal_source_map_resolver
            if not callable(source_map_resolver):
                raise PermissionError("authoritative source map is not configured")
            source_map = source_map_resolver(unit)
            if source_map is None:
                raise PermissionError("authoritative source map revision is unavailable")
            if not isinstance(source_map, Mapping):
                raise PermissionError("authoritative source map has invalid shape")
            self._validate_multimodal_source_map(unit, source_map)
            units.append(unit)
        count = self.pipeline.capture_multimodal_units(units)
        return {
            "status": "captured",
            "workspace_id": workspace_id,
            "count": count,
            "view_ids": [unit.view_id for unit in units],
            "stage_counts": self.pipeline.multimodal_projection_store.stage_counts(
                workspace_id=workspace_id
            )
            if self.pipeline.multimodal_projection_store is not None
            else {},
        }

    @staticmethod
    def _validate_multimodal_source_map(
        unit: MultimodalSourceUnit, source_map: Mapping[str, object]
    ) -> None:
        """Require a projection view to match trusted source-map evidence."""
        for field, expected in (
            ("workspace_id", unit.workspace_id),
            ("source_namespace", unit.source_namespace or unit.workspace_id),
            ("source_id", unit.source_id),
            ("source_revision_id", unit.source_revision_id),
        ):
            if str(source_map.get(field) or "") != expected:
                raise ValueError(f"multimodal unit does not match source map {field}")
        raw_text = source_map.get("raw_text")
        source_digest = str(source_map.get("source_digest") or "").strip()
        if isinstance(raw_text, str):
            digest = hashlib.sha256(raw_text.encode("utf-8")).hexdigest()
            if source_digest and source_digest != digest:
                raise ValueError("source map text digest is inconsistent")
            locator = dict(unit.locator)
            start = locator.get("start_char")
            end = locator.get("end_char")
            if start is not None or end is not None:
                if type(start) is not int or type(end) is not int or not 0 <= start <= end <= len(raw_text):
                    raise ValueError("multimodal source span is outside the source map")
                if unit.text != raw_text[start:end]:
                    raise ValueError("multimodal text does not match the source map span")
            elif unit.modality == "text":
                raise ValueError("text projection requires a bounded source map span")
        elif unit.modality == "text":
            raise ValueError("text projection requires source map text")
        expected_ref = str(source_map.get("content_ref") or "").strip()
        if expected_ref and unit.content_ref != expected_ref:
            raise ValueError("multimodal asset reference does not match the source map")
        expected_asset_hash = str(source_map.get("asset_sha256") or "").strip().lower()
        if unit.modality != "text" and (
            not expected_asset_hash or unit.asset_sha256 != expected_asset_hash
        ):
            raise ValueError("multimodal asset digest does not match the source map")

    def multimodal_index(self, payload: Mapping[str, object]) -> dict[str, object]:
        """Promote pending units using the configured, host-owned resolver."""
        workspace_id = str(payload.get("workspace_id") or "").strip()
        if not workspace_id:
            raise ValueError("multimodal_index requires workspace_id")
        if not self.authorize_resource(
            workspace_id, "multimodal_projection", workspace_id, "write"
        ):
            raise PermissionError("multimodal projection is not authorized")
        raw_batch_size = payload.get("batch_size", 8)
        if isinstance(raw_batch_size, bool) or not isinstance(raw_batch_size, int):
            raise TypeError("batch_size must be a positive integer")
        batch_size = max(1, min(int(raw_batch_size), 32))
        if self.pipeline.multimodal_projection_store is None:
            return {
                "status": "disabled",
                "workspace_id": workspace_id,
                "reason": "multimodal_projection_not_configured",
            }
        try:
            embedded = self.pipeline.embed_multimodal_pending(
                batch_size=batch_size,
                max_units=batch_size,
                resolver=self._multimodal_asset_resolver,
                workspace_id=workspace_id,
            )
        except EmbeddingServiceUnavailable as exc:
            return {
                "status": "degraded",
                "workspace_id": workspace_id,
                "reason": str(exc),
                "stage_counts": self.pipeline.multimodal_projection_store.stage_counts(
                    workspace_id=workspace_id
                ),
            }
        return {
            "status": "indexed",
            "workspace_id": workspace_id,
            "embedded_count": embedded,
            "stage_counts": self.pipeline.multimodal_projection_store.stage_counts(
                workspace_id=workspace_id
            ),
            "profile_fingerprint": (
                self.pipeline.multimodal_encoder.profile.fingerprint
                if self.pipeline.multimodal_encoder is not None
                else None
            ),
        }

    def multimodal_status(self, *, workspace_id: str) -> dict[str, object]:
        """Return bounded projection and encoder readiness diagnostics."""
        if not workspace_id:
            raise ValueError("workspace_id is required")
        if not self.authorize_resource(
            workspace_id, "multimodal_projection", workspace_id, "read"
        ):
            raise PermissionError("multimodal projection is not authorized")
        encoder = self.pipeline.multimodal_encoder
        store = self.pipeline.multimodal_projection_store
        if encoder is None or store is None:
            return {
                "status": "disabled",
                "workspace_id": workspace_id,
                "stage_counts": {},
            }
        readiness: dict[str, object] = {"ready": True}
        if hasattr(encoder, "readiness"):
            readiness = dict(encoder.readiness())
        return {
            "status": "ready" if readiness.get("ready", False) else "degraded",
            "workspace_id": workspace_id,
            "readiness": readiness,
            "profile": {
                "fingerprint": encoder.profile.fingerprint,
                "model": encoder.profile.model,
                "dimension": encoder.profile.dimension,
                "metric": encoder.profile.metric,
            },
            "stage_counts": store.stage_counts(workspace_id=workspace_id),
        }

    def multimodal_search(self, payload: Mapping[str, object]) -> dict[str, object]:
        """Run authorized text-to-multimodal retrieval through the host adapter."""
        workspace_id = str(payload.get("workspace_id") or "").strip()
        query_text = str(payload.get("query_text") or "").strip()
        image_content_ref = str(payload.get("image_content_ref") or "").strip()
        if not workspace_id or not query_text and not image_content_ref:
            raise ValueError(
                "multimodal_search requires workspace_id and query_text or image_content_ref"
            )
        raw_limit = payload.get("limit", 10)
        if isinstance(raw_limit, bool) or not isinstance(raw_limit, int):
            raise TypeError("limit must be a positive integer")
        limit = max(1, min(raw_limit, 100))
        if self.pipeline.multimodal_encoder is None or self.pipeline.multimodal_projection_store is None:
            return {"status": "disabled", "workspace_id": workspace_id, "hits": []}
        if self._resource_authorizer is None:
            return {
                "status": "degraded",
                "workspace_id": workspace_id,
                "reason": "source_authorization_not_configured",
                "hits": [],
            }
        image_query: object | None = None
        if image_content_ref:
            if not self.authorize_resource(
                workspace_id, "asset", image_content_ref, "read"
            ):
                raise PermissionError("query asset is not authorized")
            if self._multimodal_asset_resolver is None:
                return {
                    "status": "degraded",
                    "workspace_id": workspace_id,
                    "reason": "query_asset_resolver_not_configured",
                    "hits": [],
                }
            query_unit = MultimodalSourceUnit(
                view_id="multimodal-query",
                workspace_id=workspace_id,
                source_id="multimodal-query",
                source_revision_id="multimodal-query",
                modality="image",
                locator={"kind": "whole_image"},
                content_ref=image_content_ref,
            )
            image_query = self._multimodal_asset_resolver.resolve(query_unit)
            read = getattr(image_query, "read", None)
            if callable(read):
                image_query = read()

        def authorize_source(unit: MultimodalSourceUnit) -> None:
            source_namespace = unit.source_namespace or unit.workspace_id
            if not self.authorize_resource(
                workspace_id, "source_namespace", source_namespace, "read"
            ):
                raise PermissionError("source namespace is not authorized")
            if not self.authorize_resource(workspace_id, "source", unit.source_id, "read"):
                raise PermissionError("source is not authorized")
            if not self.authorize_resource(
                workspace_id, "source_revision", unit.source_revision_id, "read"
            ):
                raise PermissionError("source revision is not authorized")

        namespaces = tuple(
            self._multimodal_allowed_namespaces(workspace_id)
            if self._multimodal_allowed_namespaces is not None
            else (workspace_id,)
        )
        if workspace_id not in namespaces:
            raise PermissionError("configured multimodal namespaces omit the workspace")
        retrieve = pipeline_multimodal_retriever(
            self.pipeline,
            workspace_id=workspace_id,
            authorize_source=authorize_source,
            limit=limit,
            overfetch_factor=4,
            image_query=image_query,
            dereferencer=self._multimodal_dereferencer,
            allowed_namespaces=namespaces,
        )
        batch = retrieve(query_text, None)
        if not isinstance(batch, RetrievalBatch):
            raise TypeError("multimodal retriever returned an invalid result")
        return {
            "status": "ok",
            "workspace_id": workspace_id,
            "profile_fingerprint": self.pipeline.multimodal_encoder.profile.fingerprint,
            "hits": [_multimodal_hit_payload(candidate.hit) for candidate in batch.candidates],
            "timing_ms": {
                "query_embedding": batch.query_embedding_ms,
                "vector_search": batch.vector_search_ms,
                "reference_resolution": batch.reference_resolution_ms,
            },
        }

    def list_crosslink_group_reviews(self, *, workspace_id: str, limit: int = 100) -> dict[str, object]:
        """List pending provider-generated cross-link groups for a workspace."""
        groups = CrosslinkGroupReviewService(self.pipeline.engines).list_pending(
            workspace_id=workspace_id, limit=limit
        )
        return {
            "status": "ok",
            "workspace_id": workspace_id,
            "groups": [
                {
                    "artifact_id": str(group.id),
                    "label": group.label,
                    "summary": group.summary,
                    "metadata": dict(group.metadata or {}),
                }
                for group in groups
            ],
        }

    def decide_crosslink_group_reviews(
        self,
        *,
        workspace_id: str,
        decisions: Sequence[Mapping[str, object]],
        actor_id: str,
        authority_claims: Mapping[str, object] | None = None,
    ) -> dict[str, object]:
        """Record independent, version-checked decisions for a bounded batch."""
        results = CrosslinkGroupReviewService(self.pipeline.engines).decide_batch(
            workspace_id=workspace_id,
            decisions=decisions,
            actor_id=actor_id,
            authority_claims=authority_claims,
        )
        return {"status": "ok", "workspace_id": workspace_id, "results": results}

    def register_contact_observation_source(
        self,
        source_id: str,
        *,
        provider: ContactObservationProvider,
        owns_stream: AuthorizeContactStream,
        authorize_stream: AuthorizeContactStream,
        scan_provider: ContactScanObservationProvider | None = None,
    ) -> None:
        """Register a trusted channel adapter without adding channel policy here."""
        if not isinstance(source_id, str) or not source_id.strip():
            raise ValueError("contact source_id must not be empty")
        if not callable(provider) or not callable(owns_stream) or not callable(authorize_stream):
            raise TypeError("contact source provider and callbacks must be callable")
        if scan_provider is not None and not callable(scan_provider):
            raise TypeError("contact scan provider must be callable")
        normalized_id = source_id.strip()
        if normalized_id in self._contact_observation_sources:
            raise ValueError(f"contact observation source is already registered: {normalized_id}")
        self._contact_observation_sources[normalized_id] = _ContactObservationSource(
            provider=provider,
            owns_stream=owns_stream,
            authorize_stream=authorize_stream,
            scan_provider=scan_provider,
        )
        self._composed_contact_observation_provider = None

    def contact_scan_observation_providers(
        self,
    ) -> dict[str, ContactScanObservationProvider]:
        """Return explicitly registered source scan adapters for worker bootstrap."""
        return {
            source_id: source.scan_provider
            for source_id, source in self._contact_observation_sources.items()
            if source.scan_provider is not None
        }

    def authorize_contact_stream(self, workspace_id: str, stream_id: str) -> bool:
        """Apply source ownership and host ACL checks for contact evidence."""
        return self._authorize_contact_stream(workspace_id, stream_id)

    def _authorize_contact_stream(self, workspace_id: str, stream_id: str) -> bool:
        sources = self._contact_observation_sources
        if not sources:
            return bool(
                self._contact_acl_configured
                and self._contact_authorize_stream(workspace_id, stream_id)
            )
        owners = [
            source
            for source in sources.values()
            if source.owns_stream(workspace_id, stream_id)
        ]
        if len(owners) > 1:
            return False
        if not owners:
            return bool(
                self._contact_acl_configured
                and self._contact_authorize_stream(workspace_id, stream_id)
            )
        source_allowed = bool(owners[0].authorize_stream(workspace_id, stream_id))
        host_allowed = (
            self._contact_authorize_stream(workspace_id, stream_id)
            if self._contact_acl_configured
            else True
        )
        return bool(source_allowed and host_allowed)

    def _contact_provider(self) -> ContactObservationProvider | None:
        if self._contact_observation_provider is not None and not self._contact_observation_sources:
            return self._contact_observation_provider
        if not self._contact_observation_sources and self._contact_observation_provider is None:
            return None
        if self._composed_contact_observation_provider is None:
            providers = {
                source_id: source.provider
                for source_id, source in self._contact_observation_sources.items()
            }
            if self._contact_observation_provider is not None:
                providers["host-configured"] = self._contact_observation_provider
            self._composed_contact_observation_provider = compose_contact_observation_providers(
                providers
            )
        return self._composed_contact_observation_provider

    @property
    def _contact_acl_available(self) -> bool:
        return self._contact_acl_configured or bool(self._contact_observation_sources)

    def list_contact_matches(
        self, *, workspace_id: str, limit: int = 100, cursor: str | None = None
    ) -> dict[str, object]:
        """Page a bounded, ACL-visible snapshot of contact review suggestions."""
        if not isinstance(workspace_id, str) or not workspace_id.strip():
            raise ValueError("workspace_id must not be empty")
        if type(limit) is not int or not 1 <= limit <= _MAX_CONTACT_PAGE_SIZE:
            raise ValueError("limit must be between 1 and 1000")
        service = DisambiguationService(self.pipeline.engines)
        candidates = service.list_current_contact_candidates(
            workspace_id=workspace_id,
            authorize_stream=self._authorize_contact_stream,
            limit=_MAX_CONTACT_SNAPSHOT_ITEMS,
        )
        observations = (
            self._load_authorized_contact_observations(workspace_id)
            if candidates and self._contact_acl_available
            else {}
        )
        results: list[dict[str, object]] = []
        for candidate in candidates:
            result = candidate.model_dump(mode="json")
            pair = [
                observations[entity_id]
                for entity_id in candidate.entity_ids
                if entity_id in observations
            ]
            if len(pair) == 2 and contact_match_basis(pair[0], pair[1]) != candidate.metadata.get(
                "match_basis"
            ):
                continue
            current = len(pair) == 2 and contact_evidence_snapshot_id(
                pair[0], pair[1], basis=str(candidate.metadata.get("match_basis") or "")
            ) == candidate.evidence_snapshot_id
            result["evidence_available"] = current
            result["evidence_stale"] = bool(pair) and not current
            result["evidence"] = [
                {
                    "entity_id": item.entity_id,
                    "stream_id": item.stream_id,
                    "display_names": list(item.display_names),
                    "contact_points": [point.model_dump(mode="json") for point in item.contact_points],
                    "source_document_ids": list(item.source_document_ids),
                    "evidence_revision_ids": list(item.evidence_revision_ids),
                }
                for item in pair
            ] if current else []
            results.append(result)
        fingerprint = _contact_snapshot_fingerprint(results)
        offset = _decode_contact_cursor(
            cursor,
            workspace_id=workspace_id,
            kind="matches",
            snapshot_fingerprint=fingerprint,
            item_count=len(results),
        )
        page = results[offset : offset + limit]
        next_offset = offset + len(page)
        return {
            "status": "ok",
            "workspace_id": workspace_id,
            "candidate_window_may_be_incomplete": (
                len(candidates) >= _MAX_CONTACT_SNAPSHOT_ITEMS
            ),
            "snapshot_id": fingerprint,
            "next_cursor": (
                _encode_contact_cursor(
                    workspace_id=workspace_id,
                    kind="matches",
                    snapshot_fingerprint=fingerprint,
                    offset=next_offset,
                )
                if next_offset < len(results)
                else None
            ),
            "results": page,
        }

    def decide_contact_match(
        self,
        *,
        workspace_id: str,
        candidate_key: str,
        evidence_snapshot_id: str,
        expected_evidence_version: int,
        decision: str,
        confirmed: bool,
        actor_id: str | None = None,
    ) -> dict[str, object]:
        """Record confirmed identity judgment; never apply a graph patch here."""
        if not isinstance(workspace_id, str) or not workspace_id.strip():
            raise ValueError("workspace_id must not be empty")
        if (
            not isinstance(candidate_key, str)
            or len(candidate_key) != 78
            or not candidate_key.startswith("contact-match:")
            or any(char not in "0123456789abcdef" for char in candidate_key[14:])
        ):
            raise ValueError("candidate_key must be a contact-match SHA-256 identifier")
        if not isinstance(evidence_snapshot_id, str) or not evidence_snapshot_id.strip():
            raise ValueError("evidence_snapshot_id must not be empty")
        if type(expected_evidence_version) is not int or expected_evidence_version < 0:
            raise ValueError("expected_evidence_version must be non-negative")
        if decision not in {
            DisambiguationDecisionKind.SAME_ENTITY.value,
            DisambiguationDecisionKind.DISTINCT_ENTITIES.value,
        }:
            raise ValueError("decision must be same_entity or distinct_entities")
        if confirmed is not True:
            raise ValueError("confirmed must be true to record a contact decision")
        if not self._contact_acl_available:
            raise PermissionError("contact stream authorization is not configured")

        with self._confirmation_lock(workspace_id, f"contact:{candidate_key}"):
            service = DisambiguationService(self.pipeline.engines)
            candidates = service.list_current_contact_candidates(
                workspace_id=workspace_id,
                authorize_stream=self._authorize_contact_stream,
                limit=_MAX_CONTACT_SNAPSHOT_ITEMS,
            )
            candidate = next((item for item in candidates if item.candidate_key == candidate_key), None)
            if candidate is None:
                return {"status": "not_found", "workspace_id": workspace_id}
            if self._contact_provider() is None:
                return {"status": "unavailable", "workspace_id": workspace_id,
                        "reason": "current_contact_evidence_provider_not_configured"}
            observations = self._load_authorized_contact_observations(workspace_id)
            pair = [observations[item] for item in candidate.entity_ids if item in observations]
            current = len(pair) == 2 and contact_evidence_snapshot_id(
                pair[0], pair[1], basis=str(candidate.metadata.get("match_basis") or "")
            ) == candidate.evidence_snapshot_id
            if not current:
                return {"status": "stale", "workspace_id": workspace_id,
                        "candidate_key": candidate_key,
                        "current_evidence_version": candidate.last_reconciled_evidence_version,
                        "reason": "source_evidence_changed_or_unavailable"}
            if candidate.evidence_snapshot_id != evidence_snapshot_id or (
                candidate.last_reconciled_evidence_version != expected_evidence_version
            ):
                return {"status": "stale", "workspace_id": workspace_id,
                        "candidate_key": candidate_key,
                        "current_evidence_snapshot_id": candidate.evidence_snapshot_id,
                        "current_evidence_version": candidate.last_reconciled_evidence_version}
            result = service.record_user_answer(
                candidate,
                evidence_version=expected_evidence_version + 1,
                decision=DisambiguationDecisionKind(decision),
                actor_id=actor_id,
            )
        return {"status": "recorded", "workspace_id": workspace_id,
                "candidate_key": candidate_key, "evidence_snapshot_id": evidence_snapshot_id,
                "evidence_version": result.reconciliation.new_evidence_version,
                "decision": result.decision_kind, "decision_node_id": result.decision_node_id,
                "patch_id": result.patch_id, "patch_intent": result.patch_intent,
                "graph_patch_status": "not_applied"}

    def _load_authorized_contact_observations(
        self, workspace_id: str
    ) -> dict[str, ContactIdentityObservation]:
        provider = self._contact_provider()
        if provider is None:
            return {}
        observations = provider(
            workspace_id, _MAX_CONTACT_SNAPSHOT_ITEMS, self._authorize_contact_stream
        )
        if (
            not isinstance(observations, Sequence)
            or len(observations) > _MAX_CONTACT_SNAPSHOT_ITEMS
        ):
            raise ValueError("contact observation provider must return a bounded sequence")
        by_entity: dict[str, ContactIdentityObservation] = {}
        for observation in observations:
            if not isinstance(observation, ContactIdentityObservation):
                raise TypeError("contact observation provider returned an invalid observation")
            if observation.workspace_id != workspace_id:
                raise ValueError("contact observation provider returned another workspace")
            if not self._authorize_contact_stream(workspace_id, observation.stream_id):
                raise PermissionError("contact observation source stream is not authorized")
            if observation.entity_id in by_entity:
                raise ValueError("contact observation provider returned duplicate entities")
            by_entity[observation.entity_id] = observation
        return by_entity

    def list_address_book(
        self,
        *,
        workspace_id: str,
        limit: int = 500,
        cursor: str | None = None,
        query: str = "",
    ) -> dict[str, object]:
        """Page complete, resolved address-book groups from one bounded snapshot."""
        if not isinstance(workspace_id, str) or not workspace_id.strip():
            raise ValueError("workspace_id must not be empty")
        normalized_query = _normalize_contact_query(query)
        if type(limit) is not int or not 1 <= limit <= _MAX_CONTACT_PAGE_SIZE:
            raise ValueError("limit must be between 1 and 1000")
        provider = self._contact_provider()
        if provider is None or not self._contact_acl_available:
            return {"status": "unavailable", "workspace_id": workspace_id,
                    "reason": "authorized contact observation provider is not configured",
                    "results": []}
        observations = provider(
            workspace_id, _MAX_CONTACT_SNAPSHOT_ITEMS, self._authorize_contact_stream
        )
        if (
            not isinstance(observations, Sequence)
            or len(observations) > _MAX_CONTACT_SNAPSHOT_ITEMS
        ):
            raise ValueError("contact observation provider exceeded limit")
        decisions = DisambiguationService(self.pipeline.engines).list_current_contact_candidates(
            workspace_id=workspace_id,
            authorize_stream=self._authorize_contact_stream,
            limit=_MAX_CONTACT_SNAPSHOT_ITEMS,
        )
        entries = build_address_book_projection(
            observations, decisions,
            authorize_stream=self._authorize_contact_stream,
            max_observations=_MAX_CONTACT_SNAPSHOT_ITEMS,
            max_decisions=_MAX_CONTACT_SNAPSHOT_ITEMS,
        )
        results = [
            {
                "contact_id": entry.contact_id,
                "entity_ids": list(entry.entity_ids),
                "display_names": list(entry.display_names),
                "contact_points": [
                    {
                        "point": claim.point.model_dump(mode="json"),
                        "stream_id": claim.stream_id,
                        "entity_id": claim.entity_id,
                        "source_document_ids": list(claim.source_document_ids),
                        "evidence_revision_ids": list(claim.evidence_revision_ids),
                        "observed_at_ms": claim.observed_at_ms,
                    }
                    for claim in entry.contact_points
                ],
            }
            for entry in entries
        ]
        if normalized_query:
            results = [
                result
                for result in results
                if normalized_query
                in " ".join(
                    [
                        *(str(name) for name in result["display_names"]),
                        *(
                            " ".join(
                                str(value)
                                for value in (
                                    claim["point"].get("channel", ""),
                                    claim["point"].get("provider", ""),
                                    claim["point"].get("value", ""),
                                )
                            )
                            for claim in result["contact_points"]
                        ),
                    ]
                ).casefold()
            ]
        fingerprint = _contact_snapshot_fingerprint(results, query=normalized_query)
        offset = _decode_contact_cursor(
            cursor,
            workspace_id=workspace_id,
            kind="address_book",
            snapshot_fingerprint=fingerprint,
            item_count=len(results),
        )
        page = results[offset : offset + limit]
        next_offset = offset + len(page)
        return {"status": "ok", "workspace_id": workspace_id,
                "observation_window_may_be_incomplete": (
                    len(observations) >= _MAX_CONTACT_SNAPSHOT_ITEMS
                    or len(decisions) >= _MAX_CONTACT_SNAPSHOT_ITEMS
                ),
                "snapshot_id": fingerprint,
                "next_cursor": (
                    _encode_contact_cursor(
                        workspace_id=workspace_id,
                        kind="address_book",
                        snapshot_fingerprint=fingerprint,
                        offset=next_offset,
                    )
                    if next_offset < len(results)
                    else None
                ),
                "results": page}

    def readiness(self) -> JsonObject:
        """Check that owned engines are open and SQL backends accept a probe."""
        engines = self.pipeline.engines
        if getattr(engines, "_closed", False):
            return {"ready": False, "service": "kogwistar-llm-wiki", "reason": "engines_closed"}
        checks: dict[str, JsonValue] = {}
        try:
            for name in ("conversation", "workflow", "kg", "wisdom", "derived_knowledge"):
                engine = getattr(engines, name, None)
                if engine is None:
                    continue
                backend = getattr(engine, "backend", None)
                sql_engine = getattr(backend, "engine", None)
                if sql_engine is not None and hasattr(sql_engine, "connect"):
                    with sql_engine.connect() as connection:
                        connection.exec_driver_sql("SELECT 1")
                    checks[name] = "ok"
                else:
                    checks[name] = "open"
            multimodal = getattr(self.pipeline, "multimodal_encoder", None)
            if multimodal is not None and hasattr(multimodal, "readiness"):
                snapshot = multimodal.readiness()
                checks["multimodal_embedding"] = "ok" if snapshot.get("ready") else "degraded"
        except Exception as exc:
            return {"ready": False, "service": "kogwistar-llm-wiki", "checks": checks, "reason": str(exc)}
        return {"ready": True, "service": "kogwistar-llm-wiki", "checks": checks}

    def get_settings(self, *, workspace_id: str = "default") -> JsonObject:
        return self.settings.snapshot(workspace_id=workspace_id)

    def settings_health(self, *, workspace_id: str = "default") -> JsonObject:
        return self.settings.health(workspace_id=workspace_id, readiness=self.readiness())

    def update_desired_settings(
        self, *, workspace_id: str, changes: Mapping[str, JsonValue]
    ) -> JsonObject:
        return self.settings.update_desired(changes, workspace_id=workspace_id)

    def apply_settings(
        self, *, workspace_id: str, confirmed: bool
    ) -> JsonObject:
        return self.settings.apply(workspace_id=workspace_id, confirmed=confirmed)

    def recall_memory(
        self,
        *,
        workspace_id: str,
        query_text: str = "",
        include_inferred: bool = True,
        limit: int | None = None,
        authorized_stream_ids: Sequence[str] | None = None,
    ) -> JsonObject:
        return self.codex_memory.recall(
            workspace_id=workspace_id,
            query_text=query_text,
            include_inferred=include_inferred,
            limit=limit,
            authorized_stream_ids=authorized_stream_ids,
        )

    def capture_memory(
        self, payload: Mapping[str, JsonValue] | list[Mapping[str, JsonValue]]
    ) -> JsonObject:
        return self.codex_memory.capture(payload)

    def review_memory(
        self,
        *,
        workspace_id: str,
        kind: str | None = None,
        confidence: str | None = None,
        lifecycle_status: str | None = None,
        limit: int = 50,
        authorized_stream_ids: Sequence[str] | None = None,
    ) -> JsonObject:
        return self.codex_memory.review(
            workspace_id=workspace_id,
            kind=kind,
            confidence=confidence,
            lifecycle_status=lifecycle_status,
            limit=limit,
            authorized_stream_ids=authorized_stream_ids,
        )

    def compose_preview(self, payload: Mapping[str, object]) -> JsonObject:
        """Return a generated Compose bundle without writing files or secrets."""
        options = ComposeOptions(
            backend=str(payload.get("backend") or "postgres"),
            workspace=str(payload.get("workspace_id") or "default"),
            project_name=str(payload.get("project_name") or "llm-wiki"),
            mode=str(payload.get("mode") or "gpu"),
            with_otel=bool(payload.get("with_otel", False)),
            with_oauth=bool(payload.get("with_oauth", False)),
            auth_mode=str(payload.get("auth_mode") or "disabled"),
            model_revision=str(payload.get("model_revision") or ""),
            embedding_dimension=_payload_int(payload.get("embedding_dimension"), 1024),
            embedding_max_model_len=_payload_int(payload.get("embedding_max_model_len"), 8192),
            embedding_crop_token_budget=_payload_int(payload.get("embedding_crop_token_budget"), 7680),
            embedding_gpu_memory_utilization=_payload_float(
                payload.get("embedding_gpu_memory_utilization"), 0.86
            ),
            embedding_vllm_enforce_eager=bool(payload.get("embedding_vllm_enforce_eager", True)),
            embedding_vllm_max_num_seqs=_payload_int(payload.get("embedding_vllm_max_num_seqs"), 1),
        )
        errors = validate_options(options)
        return cast(
            JsonObject,
            {"valid": not errors, "errors": errors, "yaml": render_compose(options) if not errors else None},
        )

    @staticmethod
    def compose_check(payload: Mapping[str, object]) -> JsonObject:
        text = payload.get("yaml")
        if not isinstance(text, str) or not text.strip():
            raise ValueError("yaml must be a non-empty string")
        return check_compose_text(text)

    @staticmethod
    def available_models(role: str, *, provider: str | None = None, base_url: str | None = None) -> dict[str, object]:
        if role not in {"parser", "maintenance"}:
            raise ValueError("role must be parser or maintenance")
        return available_models(role, provider=provider, base_url=base_url)

    def get_lens(self, payload: Mapping[str, object]) -> dict[str, object]:
        request = _lens_request(payload)
        result = self.pipeline.resolve_semantic_lens(request).to_dict()
        multimodal = self._multimodal_route(payload, query_text=request.query_text)
        if multimodal is not None:
            result["multimodal"] = multimodal
        return result

    def _multimodal_route(
        self,
        payload: Mapping[str, object],
        *,
        query_text: str,
    ) -> dict[str, object] | None:
        """Add an optional authorized multimodal route without changing graph truth."""
        if payload.get("include_multimodal", False) is not True or not query_text.strip():
            return None
        result = self.multimodal_search(
            {
                "workspace_id": str(payload.get("workspace_id") or ""),
                "query_text": query_text,
                "limit": payload.get("multimodal_limit", 10),
            }
        )
        result["route"] = "multimodal_projection"
        return result

    def ask(
        self,
        payload: Mapping[str, object],
        *,
        progress: ProgressCallback | None = None,
    ) -> dict[str, object]:
        """Run one grounded user turn through deterministic or injected-agent mode."""
        request = _lens_request(payload)
        mode = _workbench_mode(payload.get("mode"))
        session_id = str(payload.get("session_id") or "default")
        workbench = KnowledgeWorkbench(
            lens_service=self.pipeline.semantic_lens_service,
            history_service=self.pipeline.investigation_history_service,
            clock_ms=lambda: int(time.time() * 1000),
        )
        responder = None
        agent_status = "not_requested"
        if mode == "codex":
            if self.cockpit_responder is not None:
                requested_interaction_id = str(payload.get("interaction_id") or "")
                if requested_interaction_id:
                    existing = self.interactions.get(
                        workspace_id=request.workspace_id,
                        interaction_id=requested_interaction_id,
                    )
                    if existing is not None and existing.status in {"completed", "failed"}:
                        if existing.response is not None:
                            return existing.response
                        raise RuntimeError(existing.error or "existing cockpit interaction failed")
                response = self._ask_cockpit(request=request, session_id=session_id, progress=progress or _ignore_progress)
                interaction_id = requested_interaction_id or str(uuid.uuid4())
                response["interaction_id"] = interaction_id
                stored_interaction, created = self.interactions.persist_result(
                    workspace_id=request.workspace_id,
                    interaction_id=interaction_id,
                    session_id=session_id,
                    submitted_at_ms=_payload_int(payload.get("submitted_at_ms"), int(time.time() * 1000)),
                    response=response,
                )
                if not created and stored_interaction.response is not None:
                    return stored_interaction.response
                return response
            if self.agent_responder is None:
                agent_status = "not_configured"
            else:
                agent_status = "active"

                agent_responder = self.agent_responder

                def answer_from_agent(snapshot: SemanticLensSnapshot) -> str:
                    return _invoke_agent_responder(
                        agent_responder,
                        request,
                        snapshot,
                        progress or _ignore_progress,
                    )

                responder = answer_from_agent
        turn = workbench.ask(
            request=request,
            session_id=session_id,
            mode=mode,
            agent_answer=responder,
        )
        response = {
            "mode": mode,
            "agent_status": agent_status,
            "answer": {
                "text": turn.answer.answer,
                "outcome": turn.answer.outcome,
                "lens_id": turn.answer.lens_id,
                "source_watermark": turn.answer.source_watermark,
                "cited_entity_ids": list(turn.answer.cited_entity_ids),
                "insufficiency_reason": turn.answer.insufficiency_reason,
            },
            "snapshot": turn.snapshot.to_dict(),
            "history": _history_record(turn.history),
        }
        multimodal = self._multimodal_route(payload, query_text=request.query_text)
        if multimodal is not None:
            response["multimodal"] = multimodal
        return response

    def _ask_cockpit(
        self,
        *,
        request: SemanticLensRequest,
        session_id: str,
        progress: ProgressCallback,
    ) -> dict[str, object]:
        assert self.cockpit_responder is not None
        cockpit = WorkbenchCockpit(
            resolve_lens=self.pipeline.resolve_semantic_lens,
            query_history=lambda workspace_id, target_session_id, limit: self.get_history(
                workspace_id=workspace_id,
                session_id=target_session_id,
                limit=limit,
            ),
        )
        result = cockpit.run(
            request=request,
            session_id=session_id,
            responder=self.cockpit_responder,
            progress=progress,
        )
        snapshot = cockpit.last_snapshot
        if snapshot is None:
            raise RuntimeError("cockpit completed without a final lens snapshot")
        outcome = result
        history = self.pipeline.investigation_history_service.record(
            workspace_id=request.workspace_id,
            session_id=session_id,
            question=request.query_text,
            action_kind="codex_cockpit",
            snapshot=snapshot,
            outcome=InvestigationOutcome(
                outcome=outcome.outcome,
                session_id=session_id,
                lens_id=snapshot.lens_id,
                source_watermark=snapshot.source_watermark,
                cited_entity_ids=tuple(outcome.cited_entity_ids),
                proposal=outcome.proposal,
            ),
            created_at_ms=int(time.time() * 1000),
        )
        return {
            "mode": "codex",
            "agent_status": "cockpit_active",
            "answer": {
                "text": outcome.answer,
                "outcome": outcome.outcome,
                "lens_id": snapshot.lens_id,
                "source_watermark": snapshot.source_watermark,
                "cited_entity_ids": outcome.cited_entity_ids,
                "proposal": outcome.proposal,
            },
            "snapshot": snapshot.to_dict(),
            "history": _history_record(history),
            "cockpit_trace": outcome.trace,
            "cockpit_observations": outcome.observations,
            "proposal_request": outcome.final_request,
        }

    def submit_interaction(self, payload: Mapping[str, object]) -> dict[str, object]:
        """Persist and schedule one Codex turn without blocking the HTTP caller."""
        if self.dispatcher is None or (self.agent_responder is None and self.cockpit_responder is None):
            raise RuntimeError("Codex background worker is not configured")
        validated = _lens_request(payload)
        stored_payload = {**dict(payload), "workspace_id": validated.workspace_id, "mode": "codex"}
        interaction = self.interactions.enqueue(
            stored_payload,
            max_retries=_payload_int(payload.get("max_retries"), 3),
        )
        self.dispatcher.notify(interaction.workspace_id)
        return interaction.to_dict()

    def get_interaction(self, *, workspace_id: str, interaction_id: str) -> dict[str, object] | None:
        interaction = self.interactions.get(workspace_id=workspace_id, interaction_id=interaction_id)
        return None if interaction is None else interaction.to_dict()

    def recover_interactions(self, workspace_id: str) -> None:
        if self.dispatcher is None:
            raise RuntimeError("Codex background worker is not configured")
        self.dispatcher.recover(workspace_id)

    def close(self) -> None:
        if self.dispatcher is not None:
            self.dispatcher.close()

    def _execute_background_turn(
        self,
        payload: Mapping[str, object],
        progress: ProgressCallback,
    ) -> Mapping[str, object]:
        progress()
        response = self.ask(payload, progress=progress)
        response["interaction_id"] = str(payload["interaction_id"])
        progress()
        return response

    def get_history(
        self,
        *,
        workspace_id: str,
        session_id: str | None = None,
        limit: int = 100,
    ) -> list[dict[str, object]]:
        records = self.pipeline.query_investigation_history(
            workspace_id=workspace_id,
            session_id=session_id,
            limit=limit,
        )
        return [
            {
                "id": record.id,
                "workspace_id": record.workspace_id,
                "session_id": record.session_id,
                "lens_id": record.lens_id,
                "source_watermark": record.source_watermark,
                "question": record.question,
                "action_kind": record.action_kind,
                "outcome": record.outcome,
                "cited_entity_ids": list(record.cited_entity_ids),
                "proposal": record.proposal,
                "insufficiency_reason": record.insufficiency_reason,
                "created_at_ms": record.created_at_ms,
            }
            for record in records
        ]

    def validate_proposal(self, payload: Mapping[str, object]) -> dict[str, object]:
        request_payload = payload.get("request")
        proposal = payload.get("proposal")
        if not isinstance(request_payload, Mapping) or not isinstance(proposal, Mapping):
            return {"accepted": False, "requires_confirmation": True, "reason": "invalid_proposal_request"}
        request = _lens_request(request_payload)
        snapshot = self.pipeline.resolve_semantic_lens(request)
        if isinstance(proposal.get("maintenance_patch"), dict):
            accepted, reason = validate_cockpit_proposal(
                snapshot,
                dict(proposal),
                expected_workspace_id=request.workspace_id,
            )
            return {
                "accepted": accepted,
                "requires_confirmation": True,
                "reason": reason,
                "target_ids": list(proposal.get("target_ids") or ()),
                "lens_id": snapshot.lens_id,
            }
        validation = validate_edit_proposal(snapshot, proposal)
        return {
            "accepted": validation.accepted,
            "requires_confirmation": validation.requires_confirmation,
            "reason": validation.reason,
            "target_ids": list(validation.target_ids),
            "lens_id": snapshot.lens_id,
        }

    def confirm_cockpit_proposal(self, payload: Mapping[str, object]) -> dict[str, object]:
        workspace_id = str(payload.get("workspace_id") or "")
        interaction_id = str(payload.get("interaction_id") or "")
        if not workspace_id or not interaction_id:
            return {"status": "rejected", "reason": "interaction_confirmation_required"}
        interaction = self.interactions.get(workspace_id=workspace_id, interaction_id=interaction_id)
        if interaction is None or interaction.status != "completed" or not interaction.response:
            return {"status": "rejected", "reason": "completed_interaction_not_found"}
        prior_confirmation = self.interactions.get_confirmation(
            workspace_id=workspace_id,
            interaction_id=interaction_id,
        )
        if prior_confirmation is not None:
            return prior_confirmation
        with self._confirmation_lock(workspace_id, interaction_id):
            return self._confirm_cockpit_proposal_locked(
                payload=payload,
                workspace_id=workspace_id,
                interaction_id=interaction_id,
                interaction=interaction,
            )

    def _confirm_cockpit_proposal_locked(
        self,
        *,
        payload: Mapping[str, object],
        workspace_id: str,
        interaction_id: str,
        interaction: WorkbenchInteraction,
    ) -> dict[str, object]:
        prior_confirmation = self.interactions.get_confirmation(
            workspace_id=workspace_id,
            interaction_id=interaction_id,
        )
        if prior_confirmation is not None:
            return prior_confirmation
        stored_response = interaction.response
        assert stored_response is not None
        stored_answer = stored_response.get("answer")
        stored_proposal = stored_answer.get("proposal") if isinstance(stored_answer, Mapping) else None
        stored_request = stored_response.get("proposal_request")
        if not isinstance(stored_proposal, dict) or not isinstance(stored_request, Mapping):
            return {"status": "rejected", "reason": "stored_proposal_not_found"}
        supplied_proposal = payload.get("proposal")
        if supplied_proposal is not None and supplied_proposal != stored_proposal:
            return {"status": "rejected", "reason": "proposal_does_not_match_interaction"}
        request = _lens_request(stored_request)
        snapshot = self.pipeline.resolve_semantic_lens(request)
        valid, reason = validate_cockpit_proposal(
            snapshot,
            stored_proposal,
            expected_workspace_id=workspace_id,
        )
        if not valid:
            return {"status": "rejected", "reason": reason, "lens_id": snapshot.lens_id}
        if not bool(payload.get("confirmed", False)):
            return {"status": "confirmation_required", "reason": reason, "lens_id": snapshot.lens_id}
        patch = MaintenancePatch.model_validate(stored_proposal["maintenance_patch"])
        expected_revisions = stored_proposal.get("expected_revisions")
        result = apply_maintenance_patch_for_scope(
            self.pipeline.engines,
            patch,
            expected_revisions=expected_revisions if isinstance(expected_revisions, Mapping) else None,
        )
        confirmation_outcome = "proposal_applied" if result.status.value == "applied" else "proposal_rejected"
        response = {
            "status": result.status.value,
            "patch_id": result.patch_id,
            "artifact_id": result.artifact_id,
            "applied_count": result.applied_count,
            "skipped_count": result.skipped_count,
            "failed_count": result.failed_count,
            "validation": result.validation.model_dump(mode="json"),
            "lens": self.pipeline.resolve_semantic_lens(request).to_dict(),
        }
        stored_confirmation, created = self.interactions.persist_confirmation(
            workspace_id=workspace_id,
            interaction_id=interaction_id,
            payload=response,
        )
        if not created:
            return stored_confirmation
        self.pipeline.investigation_history_service.record(
            workspace_id=workspace_id,
            session_id=interaction.session_id,
            question=str(stored_request.get("query_text") or ""),
            action_kind="codex_cockpit_confirmation",
            snapshot=snapshot,
            outcome=InvestigationOutcome(
                outcome=confirmation_outcome,
                session_id=interaction.session_id,
                lens_id=snapshot.lens_id,
                source_watermark=snapshot.source_watermark,
                cited_entity_ids=tuple(str(value) for value in stored_proposal.get("evidence_ids") or ()),
                proposal=stored_proposal,
            ),
            created_at_ms=int(time.time() * 1000),
        )
        return response

    def _confirmation_lock(self, workspace_id: str, interaction_id: str) -> threading.Lock:
        key = (workspace_id, interaction_id)
        with self._confirmation_locks_guard:
            return self._confirmation_locks.setdefault(key, threading.Lock())


def _lens_request(payload: Mapping[str, object]) -> SemanticLensRequest:
    def integer(name: str, default: int) -> int:
        return _payload_int(payload.get(name), default)

    source_watermark = payload.get("source_watermark")
    if not isinstance(source_watermark, (str, int)):
        source_watermark = None

    return SemanticLensRequest(
        workspace_id=str(payload["workspace_id"]),
        graph_spaces=_payload_strings(payload.get("graph_spaces")) or (GraphSpace.CURATED_KG.value,),
        query_text=str(payload.get("query_text") or ""),
        semantic_retrieval=bool(payload.get("semantic_retrieval", False)),
        retrieval_mode=_retrieval_mode(payload.get("retrieval_mode")),
        retrieval_required=bool(payload.get("retrieval_required", False)),
        similarity_threshold=(
            None
            if payload.get("similarity_threshold") is None
            else _payload_float(payload["similarity_threshold"], 0.0)
        ),
        source_evidence_required=bool(payload.get("source_evidence_required", False)),
        explicit_anchor_ids=_payload_strings(payload.get("explicit_anchor_ids")),
        hop_limit=integer("hop_limit", 1),
        max_nodes=integer("max_nodes", 40),
        max_edges=integer("max_edges", 80),
        max_hyperedges=integer("max_hyperedges", 12),
        pinned_node_ids=_payload_strings(payload.get("pinned_node_ids")),
        source_watermark=source_watermark,
        include_tombstones=bool(payload.get("include_tombstones", False)),
        as_of=(
            payload["as_of"]
            if isinstance(payload.get("as_of"), (str, int))
            else None
        ),
    )


def _retrieval_mode(value: object) -> RetrievalMode:
    mode = str(value or "auto")
    if mode not in {"auto", "graph", "semantic", "flat"}:
        raise ValueError("retrieval_mode must be auto, graph, semantic, or flat")
    return cast(RetrievalMode, mode)


def _workbench_mode(value: object) -> WorkbenchMode:
    mode = str(value or "deterministic")
    if mode not in {"deterministic", "codex"}:
        raise ValueError("mode must be deterministic or codex")
    return cast(WorkbenchMode, mode)


def _history_record(record: InvestigationHistoryRecord) -> dict[str, object]:
    return {
        "id": record.id,
        "session_id": record.session_id,
        "lens_id": record.lens_id,
        "outcome": record.outcome,
        "created_at_ms": record.created_at_ms,
    }


def _invoke_agent_responder(
    responder: AgentResponder | ProgressAgentResponder,
    request: SemanticLensRequest,
    snapshot: SemanticLensSnapshot,
    progress: ProgressCallback,
) -> str:
    """Keep legacy two-argument listeners while enabling live progress."""
    try:
        parameters = inspect.signature(responder).parameters.values()
        accepts_progress = any(parameter.kind == inspect.Parameter.VAR_POSITIONAL for parameter in parameters) or sum(
            parameter.kind in {inspect.Parameter.POSITIONAL_ONLY, inspect.Parameter.POSITIONAL_OR_KEYWORD}
            for parameter in parameters
        ) >= 3
    except (TypeError, ValueError):
        accepts_progress = False
    if accepts_progress:
        return cast(ProgressAgentResponder, responder)(request, snapshot, progress)
    return cast(AgentResponder, responder)(request, snapshot)


def _ignore_progress() -> None:
    return


__all__ = ["WorkbenchApi"]
