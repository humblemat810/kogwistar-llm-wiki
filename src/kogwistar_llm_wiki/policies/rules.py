"""LLM-Wiki policy instances built on reusable Kogwistar protocols."""

from __future__ import annotations

from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
from typing import cast

from kogwistar.engine_core.models import Node
from kogwistar.policy import (
    DefaultArtifactVisibilityPolicy,
    DefaultDerivedKnowledgePolicy,
    DefaultProjectionEligibilityPolicy,
    DefaultPromotionPolicy,
    DefaultWisdomPolicy,
    PolicyEntityLike,
    PromotionContext,
    PromotionDecision,
    SourceQueryDecision,
)
from kogwistar.json_types import JsonValue

from .promotion_review import PromotionReviewContext, PromotionReviewer


def _and_where(*clauses: Mapping[str, JsonValue]) -> dict[str, JsonValue]:
    """Build a portable Chroma conjunction for app-owned metadata filters."""
    return {"$and": [dict(clause) for clause in clauses]}


@dataclass(frozen=True, slots=True)
class LlmWikiArtifactTaxonomy:
    maintenance_job_request: str = "maintenance_job_request"
    candidate_link: str = "candidate_link"
    promotion_candidate: str = "promotion_candidate"
    promoted_knowledge: str = "promoted_knowledge"
    derived_knowledge: str = "derived_knowledge"
    execution_wisdom: str = "execution_wisdom"
    workflow_step_exec_entity_type: str = "workflow_step_exec"


@dataclass(frozen=True, slots=True)
class LlmWikiPromotionPolicy:
    default_accept_threshold: float = 0.95
    auto_accept_mode: str = "threshold"
    reviewer: PromotionReviewer | None = None
    approval_mode: str = "automatic"

    def decide(
        self,
        *,
        promotion_mode: str,
        auto_accept_threshold: float,
        auto_accept_mode: str = "threshold",
        reviewer: PromotionReviewer | None = None,
        approval_mode: str | None = None,
        review_context: PromotionReviewContext | None = None,
        metadata: Mapping[str, JsonValue] | None = None,
    ) -> PromotionDecision:
        accepted_mode = str(auto_accept_mode or "threshold").strip().lower()
        if accepted_mode == "llm":
            return self._decide_llm(
                promotion_mode=promotion_mode,
                reviewer=reviewer or self.reviewer,
                approval_mode=approval_mode or self.approval_mode,
                review_context=review_context,
                metadata=metadata,
            )
        # threshold path -- unchanged default policy
        core = DefaultPromotionPolicy(default_accept_threshold=self.default_accept_threshold)
        return core.decide(
            PromotionContext(
                promotion_mode=promotion_mode,
                auto_accept_threshold=auto_accept_threshold,
                default_accept_threshold=self.default_accept_threshold,
                metadata=dict(metadata or {}),
                promotion_approved=str(promotion_mode or "").strip().lower() == "sync",
            )
        )

    def _decide_llm(
        self,
        *,
        promotion_mode: str,
        reviewer: PromotionReviewer | None,
        approval_mode: str,
        review_context: PromotionReviewContext | None,
        metadata: Mapping[str, JsonValue] | None,
    ) -> PromotionDecision:
        base_meta = dict(metadata or {})
        base_meta["auto_accept_mode"] = "llm"
        mode = str(promotion_mode or "").strip().lower()
        if mode != "sync":
            return PromotionDecision(
                False, "promotion was not explicitly approved", metadata=base_meta
            )
        if reviewer is None:
            return PromotionDecision(
                False,
                "llm promotion check unavailable (no reviewer configured)",
                metadata=base_meta,
            )
        if review_context is None:
            return PromotionDecision(
                False,
                "llm promotion check unavailable (no review context)",
                metadata=base_meta,
            )
        try:
            verdict = reviewer.review(review_context)
        except Exception as exc:  # fail closed: never auto-promote on error
            return PromotionDecision(
                False,
                f"llm promotion check failed: {type(exc).__name__}",
                metadata=base_meta,
            )
        verdict_meta = {
            **base_meta,
            "promotion_verdict": verdict.verdict,
            "promotion_confidence": verdict.confidence,
            "promotion_evidence_ids": list(verdict.evidence_ids),
        }
        # grounding: cited evidence ids must come from the reviewed pack
        allowed = review_context.allowed_evidence_ids()
        if not set(verdict.evidence_ids).issubset(allowed):
            return PromotionDecision(
                False,
                "llm critic cited evidence outside the reviewed pack",
                metadata=verdict_meta,
            )
        v = str(verdict.verdict).strip().lower()
        if v == "reject":
            return PromotionDecision(False, "llm critic rejected promotion", metadata=verdict_meta)
        if v == "review":
            return PromotionDecision(False, "llm critic requested human review", metadata=verdict_meta)
        if v != "approve":
            return PromotionDecision(False, "llm critic returned invalid verdict", metadata=verdict_meta)
        eff_mode = str(approval_mode or "automatic").strip().lower()
        verdict_meta["promotion_approved"] = eff_mode == "automatic"
        if eff_mode == "human":
            return PromotionDecision(
                False,
                "llm critic approved but approval_mode requires human review",
                metadata=verdict_meta,
            )
        return PromotionDecision(
            True,
            "llm critic approved promotion",
            metadata=verdict_meta,
        )


@dataclass(frozen=True, slots=True)
class LlmWikiVisibilityPolicy:
    """Owns app-level visibility semantics, including projection eligibility."""
    taxonomy: LlmWikiArtifactTaxonomy = field(default_factory=LlmWikiArtifactTaxonomy)
    _core: DefaultArtifactVisibilityPolicy = field(default_factory=DefaultArtifactVisibilityPolicy)

    def visibility_for(self, metadata: Mapping[str, JsonValue]) -> str:
        meta = dict(metadata or {})
        artifact_kind = str(meta.get("artifact_kind") or "").strip()
        if artifact_kind == self.taxonomy.promoted_knowledge:
            return "projection" if meta.get("projection_visible") is True else "knowledge"
        if artifact_kind in {
            self.taxonomy.candidate_link,
            self.taxonomy.promotion_candidate,
        }:
            return "review"
        if artifact_kind in {
            self.taxonomy.maintenance_job_request,
            self.taxonomy.derived_knowledge,
            self.taxonomy.execution_wisdom,
        }:
            explicit = str(meta.get("visibility") or "").strip().lower()
            if explicit:
                return self._core.visibility_for(meta)
            return "internal" if artifact_kind == self.taxonomy.maintenance_job_request else "wisdom"
        return self._core.visibility_for(meta)

    def is_projection_eligible(self, metadata: Mapping[str, JsonValue]) -> bool:
        return DefaultProjectionEligibilityPolicy(
            visibility_policy=self,
        ).is_projection_eligible(dict(metadata or {}))


@dataclass(frozen=True, slots=True)
class LlmWikiDerivedKnowledgePolicy:
    taxonomy: LlmWikiArtifactTaxonomy = field(default_factory=LlmWikiArtifactTaxonomy)
    _core: DefaultDerivedKnowledgePolicy = field(default_factory=DefaultDerivedKnowledgePolicy)

    def group_key(self, node: Node) -> str:
        return self._core.group_key(cast(PolicyEntityLike, node))

    def source_query(self, *, workspace_id: str) -> SourceQueryDecision:
        self._core.source_query(workspace_id=workspace_id)
        return SourceQueryDecision(
            # Chroma's ``where`` grammar accepts one top-level operator.  Keep
            # the two source predicates explicit so this remains valid for
            # both the persistent Chroma backend and the in-memory backend.
            where=_and_where(
                {"artifact_kind": self.taxonomy.promoted_knowledge},
                {"workspace_id": workspace_id},
            )
        )

    def source_where(self, *, workspace_id: str) -> dict[str, object]:
        return cast(dict[str, object], self.source_query(workspace_id=workspace_id).where)

    def match_where(self, *, workspace_id: str, label: str) -> dict[str, object]:
        return cast(dict[str, object], _and_where(
            {"artifact_kind": self.taxonomy.derived_knowledge},
            {"workspace_id": workspace_id},
            {"label": label},
        ))

    def build_metadata(
        self,
        *,
        workspace_id: str,
        label: str,
        source_node_ids: list[str],
        replaces_ids: list[str],
        created_at_ms: int,
        artifact_kind: str | None = None,
    ) -> dict[str, object]:
        return cast(dict[str, object], self._core.build_metadata(
            workspace_id=workspace_id,
            label=label,
            source_node_ids=source_node_ids,
            replaces_ids=replaces_ids,
            created_at_ms=created_at_ms,
            artifact_kind=artifact_kind or self.taxonomy.derived_knowledge,
        ))


@dataclass(frozen=True, slots=True)
class LlmWikiWisdomPolicy:
    min_failure_signals: int = 2
    taxonomy: LlmWikiArtifactTaxonomy = field(default_factory=LlmWikiArtifactTaxonomy)
    _core: DefaultWisdomPolicy = field(init=False, repr=False)

    def __post_init__(self) -> None:
        object.__setattr__(self, "_core", DefaultWisdomPolicy(min_failure_signals=self.min_failure_signals))

    def source_query(self, *, workspace_id: str) -> SourceQueryDecision:
        return SourceQueryDecision(
            where=_and_where(
                {"entity_type": self.taxonomy.workflow_step_exec_entity_type},
                {"workspace_id": workspace_id},
            )
        )

    def source_where(self, *, workspace_id: str) -> dict[str, object]:
        return cast(dict[str, object], self.source_query(workspace_id=workspace_id).where)

    def match_where(self, *, workspace_id: str, step_op: str) -> dict[str, object]:
        return cast(dict[str, object], _and_where(
            {"artifact_kind": self.taxonomy.execution_wisdom},
            {"workspace_id": workspace_id},
            {"step_op": step_op},
        ))

    def build_metadata(
        self,
        *,
        workspace_id: str,
        step_op: str,
        failure_count: int,
        evidence_run_ids: list[str],
        replaces_ids: list[str],
        created_at_ms: int,
        artifact_kind: str | None = None,
    ) -> dict[str, object]:
        return cast(dict[str, object], self._core.build_metadata(
            workspace_id=workspace_id,
            step_op=step_op,
            failure_count=failure_count,
            evidence_run_ids=evidence_run_ids,
            replaces_ids=replaces_ids,
            created_at_ms=created_at_ms,
            artifact_kind=artifact_kind or self.taxonomy.execution_wisdom,
        ))


@dataclass(frozen=True, slots=True)
class LlmWikiLifecyclePolicy:
    taxonomy: LlmWikiArtifactTaxonomy = field(default_factory=LlmWikiArtifactTaxonomy)

    def requires_provenance(self, artifact_kind: str) -> bool:
        return str(artifact_kind or "").strip() in {
            self.taxonomy.promoted_knowledge,
            self.taxonomy.derived_knowledge,
            self.taxonomy.execution_wisdom,
        }

    def replacement_ids(self, existing: Sequence[PolicyEntityLike | str]) -> list[str]:
        out: list[str] = []
        for item in existing:
            item_id = getattr(item, "id", item)
            text = str(item_id or "").strip()
            if text:
                out.append(text)
        return out


@dataclass(frozen=True, slots=True)
class LlmWikiProjectionPolicy:
    """Projection eligibility stays policy-owned instead of namespace-owned."""
    visibility: LlmWikiVisibilityPolicy = field(default_factory=LlmWikiVisibilityPolicy)

    def is_projection_eligible(self, metadata: Mapping[str, JsonValue]) -> bool:
        return self.visibility.is_projection_eligible(metadata)


@dataclass(frozen=True, slots=True)
class LlmWikiPolicies:
    taxonomy: LlmWikiArtifactTaxonomy = field(default_factory=LlmWikiArtifactTaxonomy)
    promotion: LlmWikiPromotionPolicy | None = None
    visibility: LlmWikiVisibilityPolicy | None = None
    derived_knowledge: LlmWikiDerivedKnowledgePolicy | None = None
    wisdom: LlmWikiWisdomPolicy | None = None
    projection: LlmWikiProjectionPolicy | None = None
    lifecycle: LlmWikiLifecyclePolicy | None = None

    def __post_init__(self) -> None:
        if self.promotion is None:
            object.__setattr__(self, "promotion", LlmWikiPromotionPolicy())
        if self.visibility is None:
            object.__setattr__(
                self,
                "visibility",
                LlmWikiVisibilityPolicy(taxonomy=self.taxonomy),
            )
        if self.derived_knowledge is None:
            object.__setattr__(
                self,
                "derived_knowledge",
                LlmWikiDerivedKnowledgePolicy(taxonomy=self.taxonomy),
            )
        if self.wisdom is None:
            object.__setattr__(
                self,
                "wisdom",
                LlmWikiWisdomPolicy(taxonomy=self.taxonomy),
            )
        if self.projection is None:
            visibility = self.visibility
            if visibility is None:
                visibility = LlmWikiVisibilityPolicy(taxonomy=self.taxonomy)
                object.__setattr__(self, "visibility", visibility)
            object.__setattr__(
                self,
                "projection",
                LlmWikiProjectionPolicy(visibility=visibility),
            )
        if self.lifecycle is None:
            object.__setattr__(
                self,
                "lifecycle",
                LlmWikiLifecyclePolicy(taxonomy=self.taxonomy),
            )


def build_default_policies() -> LlmWikiPolicies:
    return LlmWikiPolicies()


__all__ = [
    "LlmWikiArtifactTaxonomy",
    "LlmWikiDerivedKnowledgePolicy",
    "LlmWikiLifecyclePolicy",
    "LlmWikiPolicies",
    "LlmWikiProjectionPolicy",
    "LlmWikiPromotionPolicy",
    "LlmWikiVisibilityPolicy",
    "LlmWikiWisdomPolicy",
    "build_default_policies",
]

