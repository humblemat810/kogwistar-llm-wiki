# The bootstrap must run before package imports; those imports intentionally
# follow the environment setup below.
from __future__ import annotations

import os
import socket

__version__ = "0.7.12"


def _configure_multi_worker_parser_log() -> None:
    """Give scaled maintenance replicas independent parser SQLite logs."""

    enabled = os.getenv("KOGWISTAR_MAINTENANCE_MULTI_WORKER", "").strip().lower()
    if enabled not in {"1", "true", "yes", "on"}:
        return
    hostname = socket.gethostname().strip() or "worker"
    data_dir = os.getenv("KOGWISTAR_DATA_DIR", ".").strip() or "."
    log_path = os.path.join(
        data_dir,
        "logs",
        f"document_ingest-{hostname}.sqlite",
    )
    os.environ.setdefault("KG_DOC_PARSER_DOCUMENT_INGEST_LOG_DB", log_path)


_configure_multi_worker_parser_log()

from .agent.gateway import AgentGateway, AgentTurn
from .agent.mcp_server import build_agent_mcp
from .archiving.archive_contracts import (
    ARCHIVE_FORMAT_VERSION,
    ArchiveError,
    RestoreReport,
)
from .archiving.operations import (
    create_archive,
    restore_archive,
    restore_backend_snapshot,
)
from .archiving.validation import (
    inspect_archive,
    verify_archive,
)
from .codex.codex_workbench_agent import (
    CodexAppServerRunner,
    CodexCliCockpitResponder,
    CodexCliResponder,
    CodexCliSettings,
    HostCockpitResponder,
)
from .codex.streaming_provider import CodexAppServerProvider
from .configuration.settings_service import SettingsService
from .configuration.workspace import (
    GraphSpace,
    GraphSpaceNamespace,
    WorkspaceNamespaces,
)
from .disambiguation.contact_book import (
    AddressBookClaim,
    AddressBookEntry,
    build_address_book_projection,
    compose_contact_observation_providers,
    compose_contact_scan_observation_providers,
)
from .disambiguation.contact_matching import (
    ContactChannel,
    ContactIdentityObservation,
    ContactPointClaim,
    ContactVerification,
    contact_evidence_snapshot_id,
    contact_match_basis,
    discover_contact_match_candidates,
)
from .disambiguation.selection import (
    DefaultDisambiguationReviewPolicy,
    DisambiguationReviewPick,
    DisambiguationReviewSelection,
    DisambiguationReviewService,
    select_disambiguation_review_requests,
)
from .disambiguation.service import DisambiguationAnswerRecord, DisambiguationService
from .embeddings.multimodal_dereference import (
    DereferenceStatus,
    EmbeddingDereferenceResult,
    EmbeddingReferenceDereferencer,
    EmbeddingReferenceResolver,
)
from .embeddings.multimodal_grounding import (
    EvidenceClosureResolver,
    EvidenceClosureValidator,
    EvidencePack,
    EvidencePackReference,
    GroundingComposition,
    GroundingValidationError,
    HigherOrderGrounding,
    PinnedEntityRef,
    ResolvedEntityGrounding,
    SourceEvidenceRef,
)
from .embeddings.multimodal_projection import (
    DEFAULT_COLQWEN_MODEL,
    DEFAULT_COLQWEN_REVISION,
    AssetResolver,
    ChromaMultimodalProjectionStore,
    ColQwenNativeEncoder,
    EmbeddingProfileMismatch,
    EmbeddingSet,
    FakeMultimodalEncoder,
    InMemoryMultimodalProjectionStore,
    MultimodalEmbeddingProfile,
    MultimodalEncoder,
    MultimodalImageQueryEncoder,
    MultimodalProjectionStore,
    MultimodalSearchHit,
    MultimodalSourceUnit,
    PgVectorMultimodalProjectionStore,
    ProjectionIntegrityError,
    SQLiteMultimodalProjectionStore,
    embed_pending,
    score_embedding_sets,
    to_core_embedding_profile,
)
from .embeddings.multimodal_remote import (
    EmbeddingProtocolError,
    EmbeddingServiceError,
    EmbeddingServiceSettings,
    EmbeddingServiceUnavailable,
    RemoteMultimodalEncoder,
)
from .embeddings.multimodal_sources import (
    LocalFileAssetResolver,
    MappingAssetResolver,
    MultimodalSourceBundle,
    audio_interval_unit,
    build_source_bundle,
    manifest_units,
    pdf_manifest_units,
    split_text_units,
    video_interval_unit,
    video_region_track_unit,
    webpage_units,
)
from .embeddings.vllm_remote import VllmEmbeddingSettings, VllmMultimodalEncoder
from .ingest_pipeline import (
    IngestPipeline,
    build_in_memory_namespace_engines,
)
from .memory import (
    MemoryDisabledError,
    MemoryEvidence,
    MemoryRecord,
    MemoryService,
    MemoryValidationError,
)
from .models import (
    IngestPipelineArtifacts,
    IngestPipelineRequest,
    NamespaceEngines,
    ObsidianBuildResult,
    ProjectionEntity,
    ProjectionSnapshot,
)
from .otel import LlmWikiTelemetry
from .policies.rules import LlmWikiPolicies, build_default_policies
from .seeding.bundle_models import GraphSeedBundle
from .seeding.operations import (
    SeedBundleResult,
    dump_seed_bundle,
    export_graph_seed_bundle,
    load_seed_bundle,
    seed_graph_bundle,
)
from .workbench.investigation_history import (
    InvestigationHistoryRecord,
    InvestigationHistoryService,
)
from .workbench.query import (
    GraphSpaceQueryResult,
    GraphSpaceQueryService,
    workspace_graph_spaces,
)
from .workbench.review_query import ReviewChainResult, ReviewQueryService
from .workbench.semantic_lens import (
    InvestigationOutcome,
    LensEdge,
    LensNode,
    LensParticipation,
    ProposalValidation,
    RetrievalMode,
    RetrievalStatus,
    SelectionExplanation,
    SemanticLensRequest,
    SemanticLensService,
    SemanticLensSnapshot,
    validate_edit_proposal,
)
from .workbench.workbench import GroundedAnswer, KnowledgeWorkbench, WorkbenchTurn
from .workbench.workbench_api import WorkbenchApi
from .workbench.workbench_background import (
    CodexWorkbenchDispatcher,
    CodexWorkbenchWorker,
    WorkbenchInteraction,
    WorkbenchInteractionStore,
)
from .workbench.workbench_http import build_workbench_handler, serve_workbench

CodexMemoryError = MemoryValidationError
CodexMemoryRecord = MemoryRecord
CodexMemoryService = MemoryService

__all__ = [
    "ARCHIVE_FORMAT_VERSION",
    "DEFAULT_COLQWEN_MODEL",
    "DEFAULT_COLQWEN_REVISION",
    "AddressBookClaim",
    "AddressBookEntry",
    "AgentGateway",
    "AgentTurn",
    "ArchiveError",
    "AssetResolver",
    "ChromaMultimodalProjectionStore",
    "CodexAppServerProvider",
    "CodexAppServerRunner",
    "CodexCliCockpitResponder",
    "CodexCliResponder",
    "CodexCliSettings",
    "CodexMemoryError",
    "CodexMemoryRecord",
    "CodexMemoryService",
    "CodexWorkbenchDispatcher",
    "CodexWorkbenchWorker",
    "ColQwenNativeEncoder",
    "ContactChannel",
    "ContactIdentityObservation",
    "ContactPointClaim",
    "ContactVerification",
    "DefaultDisambiguationReviewPolicy",
    "DereferenceStatus",
    "DisambiguationAnswerRecord",
    "DisambiguationReviewPick",
    "DisambiguationReviewSelection",
    "DisambiguationReviewService",
    "DisambiguationService",
    "EmbeddingDereferenceResult",
    "EmbeddingProfileMismatch",
    "EmbeddingProtocolError",
    "EmbeddingReferenceDereferencer",
    "EmbeddingReferenceResolver",
    "EmbeddingServiceError",
    "EmbeddingServiceSettings",
    "EmbeddingServiceUnavailable",
    "EmbeddingSet",
    "EvidenceClosureResolver",
    "EvidenceClosureValidator",
    "EvidencePack",
    "EvidencePackReference",
    "FakeMultimodalEncoder",
    "GraphSeedBundle",
    "GraphSpace",
    "GraphSpaceNamespace",
    "GraphSpaceQueryResult",
    "GraphSpaceQueryService",
    "GroundedAnswer",
    "GroundingComposition",
    "GroundingValidationError",
    "HigherOrderGrounding",
    "HostCockpitResponder",
    "InMemoryMultimodalProjectionStore",
    "IngestPipeline",
    "IngestPipelineArtifacts",
    "IngestPipelineRequest",
    "InvestigationHistoryRecord",
    "InvestigationHistoryService",
    "InvestigationOutcome",
    "KnowledgeWorkbench",
    "LensEdge",
    "LensNode",
    "LensParticipation",
    "LlmWikiPolicies",
    "LlmWikiTelemetry",
    "LocalFileAssetResolver",
    "MappingAssetResolver",
    "MemoryDisabledError",
    "MemoryEvidence",
    "MemoryRecord",
    "MemoryService",
    "MemoryValidationError",
    "MultimodalEmbeddingProfile",
    "MultimodalEncoder",
    "MultimodalImageQueryEncoder",
    "MultimodalProjectionStore",
    "MultimodalSearchHit",
    "MultimodalSourceBundle",
    "MultimodalSourceUnit",
    "NamespaceEngines",
    "ObsidianBuildResult",
    "PgVectorMultimodalProjectionStore",
    "PinnedEntityRef",
    "ProjectionEntity",
    "ProjectionIntegrityError",
    "ProjectionSnapshot",
    "ProposalValidation",
    "RemoteMultimodalEncoder",
    "ResolvedEntityGrounding",
    "RestoreReport",
    "RetrievalMode",
    "RetrievalStatus",
    "ReviewChainResult",
    "ReviewQueryService",
    "SQLiteMultimodalProjectionStore",
    "SeedBundleResult",
    "SelectionExplanation",
    "SemanticLensRequest",
    "SemanticLensService",
    "SemanticLensSnapshot",
    "SettingsService",
    "SourceEvidenceRef",
    "VllmEmbeddingSettings",
    "VllmMultimodalEncoder",
    "WorkbenchApi",
    "WorkbenchInteraction",
    "WorkbenchInteractionStore",
    "WorkbenchTurn",
    "WorkspaceNamespaces",
    "audio_interval_unit",
    "build_address_book_projection",
    "build_agent_mcp",
    "build_default_policies",
    "build_in_memory_namespace_engines",
    "build_source_bundle",
    "build_workbench_handler",
    "compose_contact_observation_providers",
    "compose_contact_scan_observation_providers",
    "contact_evidence_snapshot_id",
    "contact_match_basis",
    "create_archive",
    "discover_contact_match_candidates",
    "dump_seed_bundle",
    "embed_pending",
    "export_graph_seed_bundle",
    "inspect_archive",
    "load_seed_bundle",
    "manifest_units",
    "pdf_manifest_units",
    "restore_archive",
    "restore_backend_snapshot",
    "score_embedding_sets",
    "seed_graph_bundle",
    "select_disambiguation_review_requests",
    "serve_workbench",
    "split_text_units",
    "to_core_embedding_profile",
    "validate_edit_proposal",
    "verify_archive",
    "video_interval_unit",
    "video_region_track_unit",
    "webpage_units",
    "workspace_graph_spaces",
]
# ruff: noqa: E402
