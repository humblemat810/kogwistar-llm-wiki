
from pydantic import ValidationError
import json
import pytest

from kogwistar_llm_wiki import IngestPipeline
from kogwistar_llm_wiki.models import IngestPipelineRequest
from kogwistar_llm_wiki.policies.promotion_review import (
    PromotionCriticResponse,
    PromotionReviewContext,
    build_promotion_reviewer,
)
from kogwistar_llm_wiki.policies.rules import LlmWikiPolicies, LlmWikiPromotionPolicy
from kogwistar_llm_wiki.configuration.workspace import WorkspaceNamespaces
from kogwistar_llm_wiki.utils import _temporary_namespace


class _FakeProviderSettings:
    class _Parser:
        def model_copy(self, *, update):
            return self

    parser = _Parser()


class _FakeReviewer:
    def __init__(
        self,
        *,
        verdict="approve",
        confidence=0.9,
        explanation="ok",
        evidence_ids=("n1",),
        raise_on_review=False,
        cite_from_context=False,
    ) -> None:
        self.verdict = verdict
        self.confidence = confidence
        self.explanation = explanation
        self.evidence_ids = tuple(evidence_ids)
        self.raise_on_review = raise_on_review
        self.cite_from_context = cite_from_context
        self.calls = 0

    def review(self, context):
        self.calls += 1
        if self.raise_on_review:
            raise RuntimeError("reviewer boom")
        if self.cite_from_context and context.node_ids:
            evidence_ids = tuple(context.node_ids[:2])
        else:
            evidence_ids = self.evidence_ids
        return PromotionCriticResponse(
            verdict=self.verdict,
            confidence=self.confidence,
            explanation=self.explanation,
            evidence_ids=evidence_ids,
        )


def _build_pipeline(namespace_engines, *, reviewer=None, auto_accept_mode="threshold", approval_mode="automatic"):
    policies = LlmWikiPolicies(
        promotion=LlmWikiPromotionPolicy(
            reviewer=reviewer,
            auto_accept_mode=auto_accept_mode,
            approval_mode=approval_mode,
        )
    )
    return IngestPipeline(namespace_engines, policies=policies)


def _make_request(**overrides):
    request = IngestPipelineRequest(
        workspace_id="llm-gate",
        source_uri="file:///contracts/llm-gate.txt",
        title="Llm Gate Doc",
        raw_text="Alpha shall deliver beta within 14 days. Gamma may terminate with notice.",
    )
    if overrides:
        request = request.model_copy(update=overrides)
    return request


# --- threshold path (unchanged default) ---


def test_threshold_sync_promotes(pipeline):
    request = _make_request(promotion_mode="sync")
    artifacts = pipeline.run(request)
    assert artifacts.promoted_entity_id is not None


def test_threshold_sync_threshold_above_default_rejects(pipeline):
    request = _make_request(promotion_mode="sync", auto_accept_threshold=0.99)
    artifacts = pipeline.run(request)
    assert artifacts.promoted_entity_id is None


def test_threshold_pending_never_auto_promotes(pipeline):
    request = _make_request(promotion_mode="pending")
    artifacts = pipeline.run(request)
    assert artifacts.promoted_entity_id is None


# --- llm path: reviewer seam ---


def test_llm_mode_no_reviewer_is_fail_closed(pipeline):
    request = _make_request(promotion_mode="sync", auto_accept_mode="llm")
    artifacts = pipeline.run(request)
    assert artifacts.promoted_entity_id is None


def test_llm_mode_reviewer_exception_is_fail_closed(namespace_engines):
    pipeline = _build_pipeline(
        namespace_engines, reviewer=_FakeReviewer(raise_on_review=True), auto_accept_mode="llm"
    )
    request = _make_request(promotion_mode="sync", auto_accept_mode="llm")
    artifacts = pipeline.run(request)
    assert artifacts.promoted_entity_id is None
    assert pipeline.policies.promotion.reviewer.calls == 1


def test_llm_mode_approve_automatic_promotes_and_audits(namespace_engines):
    reviewer = _FakeReviewer(verdict="approve", confidence=0.92, explanation="grounded", cite_from_context=True)
    pipeline = _build_pipeline(
        namespace_engines, reviewer=reviewer, auto_accept_mode="llm", approval_mode="automatic"
    )
    request = _make_request(promotion_mode="sync", auto_accept_mode="llm", approval_mode="automatic")
    artifacts = pipeline.run(request)
    assert artifacts.promoted_entity_id is not None
    assert reviewer.calls == 1
    # Promotion writes the entity into the workspace's curated graph space;
    # read it back there instead of the ambient namespace.
    ns = WorkspaceNamespaces("llm-gate")
    with _temporary_namespace(pipeline.engines.kg, ns.curated_kg_space):
        promoted = pipeline.engines.kg.read.get_nodes(ids=[artifacts.promoted_entity_id])
    assert promoted, "promoted entity must be readable in the curated graph space"
    meta = promoted[0].metadata
    assert meta["promotion_decision_reason"] == "llm critic approved promotion"
    decision_meta = json.loads(meta["promotion_decision_metadata"])
    assert decision_meta["auto_accept_mode"] == "llm"
    assert decision_meta["promotion_verdict"] == "approve"
    assert decision_meta["promotion_confidence"] == 0.92
    assert isinstance(decision_meta["promotion_evidence_ids"], list)
    assert len(decision_meta["promotion_evidence_ids"]) >= 1
    assert decision_meta["promotion_approved"] is True


def test_llm_mode_approve_human_pending(namespace_engines):
    reviewer = _FakeReviewer(verdict="approve")
    pipeline = _build_pipeline(
        namespace_engines, reviewer=reviewer, auto_accept_mode="llm", approval_mode="human"
    )
    request = _make_request(promotion_mode="sync", auto_accept_mode="llm", approval_mode="human")
    artifacts = pipeline.run(request)
    assert artifacts.promoted_entity_id is None
    assert reviewer.calls == 1


def test_llm_mode_reject_pending(namespace_engines):
    reviewer = _FakeReviewer(verdict="reject")
    pipeline = _build_pipeline(namespace_engines, reviewer=reviewer, auto_accept_mode="llm")
    request = _make_request(promotion_mode="sync", auto_accept_mode="llm")
    artifacts = pipeline.run(request)
    assert artifacts.promoted_entity_id is None
    # The absence assertion is only meaningful when scanned inside the curated
    # graph space; an ambient scan would prove nothing about promotion.
    ns = WorkspaceNamespaces("llm-gate")
    with _temporary_namespace(pipeline.engines.kg, ns.curated_kg_space):
        curated = pipeline.engines.kg.read.get_nodes(where={"artifact_kind": "promoted_knowledge", "workspace_id": "llm-gate"})
    assert not curated


def test_llm_mode_review_pending(namespace_engines):
    reviewer = _FakeReviewer(verdict="review")
    pipeline = _build_pipeline(namespace_engines, reviewer=reviewer, auto_accept_mode="llm")
    request = _make_request(promotion_mode="sync", auto_accept_mode="llm")
    artifacts = pipeline.run(request)
    assert artifacts.promoted_entity_id is None


def test_llm_mode_approve_with_outside_pack_evidence_is_fail_closed(namespace_engines):
    reviewer = _FakeReviewer(verdict="approve", evidence_ids=("nonexistent-node",))
    pipeline = _build_pipeline(namespace_engines, reviewer=reviewer, auto_accept_mode="llm")
    request = _make_request(promotion_mode="sync", auto_accept_mode="llm")
    artifacts = pipeline.run(request)
    assert artifacts.promoted_entity_id is None


def test_llm_mode_pending_still_never_promotes(namespace_engines):
    reviewer = _FakeReviewer(verdict="approve")
    pipeline = _build_pipeline(namespace_engines, reviewer=reviewer, auto_accept_mode="llm")
    request = _make_request(promotion_mode="pending", auto_accept_mode="llm")
    artifacts = pipeline.run(request)
    assert artifacts.promoted_entity_id is None
    assert reviewer.calls == 0  # hard gate: critic never runs


# --- review context ---


def test_promotion_review_context_allowed_ids():
    ctx = PromotionReviewContext(
        workspace_id="w",
        source_document_id="sd",
        promotion_candidate_id="pc",
        promotion_evidence_pack_id="pe",
        title="t",
        raw_text="some text",
        node_ids=["n1", "n2"],
        edge_ids=["e1"],
    )
    assert ctx.allowed_evidence_ids() == {"n1", "n2", "e1"}


def test_promotion_review_context_excludes_source_and_candidate_ids():
    ctx = PromotionReviewContext(
        workspace_id="w",
        source_document_id="sd",
        promotion_candidate_id="pc",
        promotion_evidence_pack_id="pe",
        title="t",
        raw_text="some text",
        node_ids=["n1"],
        edge_ids=[],
    )
    assert "sd" not in ctx.allowed_evidence_ids()
    assert "pc" not in ctx.allowed_evidence_ids()


def test_promotion_review_context_serializes_for_llm_prompt():
    ctx = PromotionReviewContext(
        workspace_id="w",
        source_document_id="sd",
        promotion_candidate_id="pc",
        promotion_evidence_pack_id="pe",
        title="t",
        raw_text="some text",
        node_ids=["n1"],
        edge_ids=["e1"],
    )
    payload = ctx.model_dump(mode="json")
    assert payload["title"] == "t"
    assert payload["node_ids"] == ["n1"]


def test_promotion_critic_response_enum_and_bounds():
    PromotionCriticResponse(verdict="approve", confidence=0.0, explanation="x", evidence_ids=("a",))
    PromotionCriticResponse(verdict="review", confidence=1.0, explanation="x", evidence_ids=("a",))
    PromotionCriticResponse(verdict="reject", confidence=0.5, explanation="x", evidence_ids=("a",))
    with pytest.raises(ValidationError):
        PromotionCriticResponse(verdict="maybe", confidence=0.5, explanation="x", evidence_ids=("a",))
    with pytest.raises(ValidationError):
        PromotionCriticResponse(verdict="approve", confidence=1.5, explanation="x", evidence_ids=("a",))
    with pytest.raises(ValidationError):
        PromotionCriticResponse(verdict="approve", confidence=0.5, explanation="", evidence_ids=("a",))


def test_build_promotion_reviewer_returns_callable_reviewer(monkeypatch):
    from kogwistar_llm_wiki.policies import promotion_review as pr

    class _FakeModel:
        def with_structured_output(self, schema):
            return self

        def invoke(self, messages, config=None):
            assert isinstance(messages, list)
            assert messages[0][0] == "system"  # static KV-cache-friendly prefix
            assert "human" in [role for role, _ in messages]
            return {
                "parsed": {"verdict": "approve", "confidence": 0.8, "explanation": "ok", "evidence_ids": ["n1"]}
            }

    monkeypatch.setattr(pr, "build_chat_model", lambda spec: _FakeModel())
    reviewer = build_promotion_reviewer(_FakeProviderSettings())
    assert callable(reviewer)
    result = reviewer(
        PromotionReviewContext(
            workspace_id="w",
            source_document_id="sd",
            promotion_candidate_id="pc",
            promotion_evidence_pack_id="pe",
            title="t",
            raw_text="tx",
            node_ids=["n1"],
            edge_ids=[],
        )
    )
    assert result.verdict == "approve"
    assert result.confidence == 0.8

