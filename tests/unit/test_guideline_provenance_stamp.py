"""Frozen batch — ADR step 4: provenance stamping of ``guideline_digest``.

Covers the frozen test shape of
``doc/adr_curation_guideline_soft_prompt_layer.md`` for rollout step 4
(provenance stamping of ``guideline_digest`` in maintenance events):

* a guideline in effect ⇒ the operation's maintenance event carries
  ``guideline_digest`` and ``version`` as a descriptive ``guideline_stamp``;
* no guideline ⇒ the event carries no stamp at all (byte-identical payloads
  to the pre-step-4 shape);
* resolver failure, missing resolver, empty workspace id, or a guideline bound
  to another workspace all degrade to "no stamp" so stamping never becomes a
  hard dependency and never crosses a workspace ACL boundary;
* the stamp is descriptive provenance only: it never changes a promotion
  decision outcome (``should_promote``/``reason`` are untouched) and never
  participates in validation or authorization (never-validate rule).

Stamp sites frozen by this batch:

* cross-link group apply outcome metadata
  (``MaintenanceExecutionWorkerMixin._persist_crosslink_group_apply_outcome``);
* observation audit lane-message payload
  (``MaintenanceObservationWorkerMixin._persist_observation_audit``);
* LLM promotion decision metadata stamped only when the critic actually ran
  (``IngestRunMixin._stamp_promotion_decision_guideline``, gated on the
  ``promotion_verdict`` key that exists exactly when the reviewer returned).

Frozen selectors (denominator 13):

1. tests/unit/test_guideline_provenance_stamp.py::test_resolve_guidance_stamp_returns_digest_and_version_when_guideline_present
2. tests/unit/test_guideline_provenance_stamp.py::test_resolve_guidance_stamp_absent_when_guideline_missing
3. tests/unit/test_guideline_provenance_stamp.py::test_resolve_guidance_stamp_degrades_when_resolver_fails
4. tests/unit/test_guideline_provenance_stamp.py::test_resolve_guidance_stamp_absent_without_resolver_or_workspace_id
5. tests/unit/test_guideline_provenance_stamp.py::test_resolve_guidance_stamp_never_crosses_workspace_boundary
6. tests/unit/test_guideline_provenance_stamp.py::test_crosslink_group_outcome_metadata_carries_stamp_when_guideline_in_effect
7. tests/unit/test_guideline_provenance_stamp.py::test_crosslink_group_outcome_metadata_omits_stamp_without_guideline
8. tests/unit/test_guideline_provenance_stamp.py::test_observation_audit_payload_carries_stamp_when_guideline_in_effect
9. tests/unit/test_guideline_provenance_stamp.py::test_observation_audit_payload_omits_stamp_without_guideline
10. tests/unit/test_guideline_provenance_stamp.py::test_promotion_decision_metadata_carries_stamp_when_llm_critic_ran_with_guideline
11. tests/unit/test_guideline_provenance_stamp.py::test_promotion_decision_metadata_omits_stamp_when_critic_did_not_run
12. tests/unit/test_guideline_provenance_stamp.py::test_promotion_decision_metadata_omits_stamp_without_guideline
13. tests/unit/test_guideline_provenance_stamp.py::test_stamp_never_changes_promotion_decision_outcome
"""

from __future__ import annotations

import contextlib
from types import SimpleNamespace

import pytest

import kogwistar_llm_wiki.maintenance.worker_execution as worker_execution_module
import kogwistar_llm_wiki.maintenance.worker_observation as worker_observation_module
from kogwistar.policy import PromotionDecision
from kogwistar_llm_wiki.curation_guideline import (
    CurationGuidelineStore,
    build_curation_guideline,
    resolve_guidance_stamp,
)
from kogwistar_llm_wiki.ingest.pipeline_run import IngestRunMixin
from kogwistar_llm_wiki.maintenance.maintenance_observation import (
    ObservationSubject,
    assess_observation_frame,
    build_observation_frame,
)
from kogwistar_llm_wiki.maintenance.maintenance_patches import (
    MaintenanceIntent,
    MaintenanceOperationKind,
    MaintenancePatch,
    MaintenancePatchOperation,
    MaintenanceScope,
)
from kogwistar_llm_wiki.maintenance.maintenance_strategies import (
    MaintenanceJobExecutionContext,
)
from kogwistar_llm_wiki.maintenance.worker_execution import (
    MaintenanceExecutionWorkerMixin,
)
from kogwistar_llm_wiki.maintenance.worker_observation import (
    MaintenanceObservationWorkerMixin,
)

WORKSPACE_ID = "ws-stamp"


class _RecordingGuidance:
    """PromptGuidance tripwire: records every resolution attempt."""

    def __init__(self, guideline=None, error: Exception | None = None) -> None:
        self.calls: list[str] = []
        self._guideline = guideline
        self._error = error

    def curation_guideline(self, workspace_id: str):
        self.calls.append(workspace_id)
        if self._error is not None:
            raise self._error
        return self._guideline


def _guideline_for(workspace_id: str, text: str, *, version: int = 1):
    return build_curation_guideline(
        workspace_id=workspace_id, guideline=text, version=version
    )


def _store_with(tmp_path, workspace_id: str, text: str, *, version: int = 1):
    store = CurationGuidelineStore(tmp_path)
    store.write(_guideline_for(workspace_id, text, version=version))
    return store


def _expected_stamp(guideline) -> dict[str, object]:
    return {
        "guideline_digest": guideline.guideline_digest,
        "version": guideline.version,
    }


def _crosslink_ctx(workspace_id: str = WORKSPACE_ID) -> MaintenanceJobExecutionContext:
    return MaintenanceJobExecutionContext(
        workspace_id=workspace_id,
        job=None,
        job_id=f"job-{workspace_id}",
        payload={
            "workspace_id": workspace_id,
            "crosslink_candidate_group_id": "group-stamp",
        },
        request_node=None,
        request_node_id=f"req-{workspace_id}",
        lane_message_id="",
        maintenance_kind="document_propose_crosslinks",
    )


def _crosslink_patch(workspace_id: str = WORKSPACE_ID) -> MaintenancePatch:
    return MaintenancePatch(
        patch_id="patch-stamp",
        intent=MaintenanceIntent.ADD_CROSSLINK,
        scope=MaintenanceScope(workspace_id=workspace_id),
        operations=[
            MaintenancePatchOperation(
                operation_id="op-stamp",
                kind=MaintenanceOperationKind.ADD_EDGE,
                edge_id="edge-stamp",
                from_node_id="node-stamp-a",
                to_node_id="node-stamp-b",
                relation="related_to",
            )
        ],
    )


def _execution_worker(
    monkeypatch: pytest.MonkeyPatch,
) -> tuple[MaintenanceExecutionWorkerMixin, list]:
    """Lightweight outcome-persistence harness with a capturing graph writer."""

    captured_nodes: list = []
    worker = object.__new__(MaintenanceExecutionWorkerMixin)
    worker.engines = SimpleNamespace(
        conversation=SimpleNamespace(
            write=SimpleNamespace(add_node=captured_nodes.append)
        )
    )
    monkeypatch.setattr(
        worker_execution_module,
        "_background_namespace",
        lambda engine, namespace: contextlib.nullcontext(),
    )
    return worker, captured_nodes


def _persist_outcome(worker, captured_nodes: list):
    worker._persist_crosslink_group_apply_outcome(
        _crosslink_ctx(),
        _crosslink_patch(),
        status="applied",
        applied_count=1,
        failed_count=0,
        skipped_count=0,
    )
    assert len(captured_nodes) == 1
    return captured_nodes[0]


def _observation_worker(
    monkeypatch: pytest.MonkeyPatch,
) -> tuple[MaintenanceObservationWorkerMixin, list]:
    """Lightweight audit-persistence harness with a capturing lane-message sink."""

    captured_messages: list = []
    worker = object.__new__(MaintenanceObservationWorkerMixin)

    def _send(**kwargs):
        captured_messages.append(kwargs)

    worker.engines = SimpleNamespace(
        conversation=SimpleNamespace(send_lane_message=_send)
    )
    monkeypatch.setattr(
        worker_observation_module,
        "_background_namespace",
        lambda engine, namespace: contextlib.nullcontext(),
    )
    return worker, captured_messages


def _persist_audit(worker):
    subject = ObservationSubject(
        kind="node",
        subject_id="node-stamp",
        workspace_id=WORKSPACE_ID,
        namespace=f"ws:{WORKSPACE_ID}:g:curated_kg",
    )
    frame = build_observation_frame(subject)
    assessment = assess_observation_frame(frame)
    ctx = SimpleNamespace(
        workspace_id=WORKSPACE_ID,
        job_id="job-stamp",
        request_node_id="req-stamp",
    )
    worker._persist_observation_audit(ctx, frame, assessment)


def _run_mixin() -> IngestRunMixin:
    return object.__new__(IngestRunMixin)


def _llm_decision(**metadata) -> PromotionDecision:
    return PromotionDecision(
        True,
        "llm critic approved promotion",
        metadata={
            "auto_accept_mode": "llm",
            "promotion_verdict": "approve",
            **metadata,
        },
    )


# --- resolve_guidance_stamp helper ------------------------------------------


def test_resolve_guidance_stamp_returns_digest_and_version_when_guideline_present(
    tmp_path,
) -> None:
    guideline = _guideline_for(WORKSPACE_ID, "Prefer concept nodes.", version=2)
    store = _store_with(tmp_path, WORKSPACE_ID, "Prefer concept nodes.", version=2)

    stamp = resolve_guidance_stamp(store, WORKSPACE_ID)

    assert stamp == _expected_stamp(guideline)
    assert stamp == {"guideline_digest": guideline.guideline_digest, "version": 2}


def test_resolve_guidance_stamp_absent_when_guideline_missing(tmp_path) -> None:
    store = CurationGuidelineStore(tmp_path)

    assert resolve_guidance_stamp(store, WORKSPACE_ID) is None


def test_resolve_guidance_stamp_degrades_when_resolver_fails() -> None:
    resolver = _RecordingGuidance(error=RuntimeError("store offline"))

    assert resolve_guidance_stamp(resolver, WORKSPACE_ID) is None
    assert resolver.calls == [WORKSPACE_ID]


def test_resolve_guidance_stamp_absent_without_resolver_or_workspace_id() -> None:
    resolver = _RecordingGuidance(guideline=_guideline_for(WORKSPACE_ID, "text"))

    assert resolve_guidance_stamp(None, WORKSPACE_ID) is None
    assert resolve_guidance_stamp(resolver, "") is None
    # An absent resolver is never consulted for an empty workspace id.
    assert resolver.calls == []


def test_resolve_guidance_stamp_never_crosses_workspace_boundary(tmp_path) -> None:
    store = _store_with(tmp_path, "ws-A", "Workspace A preference.")

    assert resolve_guidance_stamp(store, "ws-A") is not None
    assert resolve_guidance_stamp(store, "ws-B") is None


# --- Cross-link group apply outcome -----------------------------------------


def test_crosslink_group_outcome_metadata_carries_stamp_when_guideline_in_effect(
    monkeypatch: pytest.MonkeyPatch, tmp_path
) -> None:
    guideline = _guideline_for(WORKSPACE_ID, "Prefer concept nodes.")
    store = _store_with(tmp_path, WORKSPACE_ID, "Prefer concept nodes.")
    worker, captured_nodes = _execution_worker(monkeypatch)
    worker.prompt_guidance = store

    node = _persist_outcome(worker, captured_nodes)

    assert node.metadata["artifact_kind"] == "crosslink_group_outcome"
    assert node.metadata["guideline_stamp"] == _expected_stamp(guideline)


def test_crosslink_group_outcome_metadata_omits_stamp_without_guideline(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    worker, captured_nodes = _execution_worker(monkeypatch)
    # No prompt_guidance attribute at all: the getattr default must degrade.

    node = _persist_outcome(worker, captured_nodes)

    assert node.metadata["artifact_kind"] == "crosslink_group_outcome"
    assert "guideline_stamp" not in node.metadata


# --- Observation audit payload ------------------------------------------------


def test_observation_audit_payload_carries_stamp_when_guideline_in_effect(
    monkeypatch: pytest.MonkeyPatch, tmp_path
) -> None:
    guideline = _guideline_for(WORKSPACE_ID, "Demote transient events.")
    store = _store_with(tmp_path, WORKSPACE_ID, "Demote transient events.")
    worker, captured_messages = _observation_worker(monkeypatch)
    worker.prompt_guidance = store

    _persist_audit(worker)

    assert len(captured_messages) == 1
    payload = captured_messages[0]["payload"]
    assert payload["workspace_id"] == WORKSPACE_ID
    assert payload["guideline_stamp"] == _expected_stamp(guideline)


def test_observation_audit_payload_omits_stamp_without_guideline(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    worker, captured_messages = _observation_worker(monkeypatch)

    _persist_audit(worker)

    assert len(captured_messages) == 1
    payload = captured_messages[0]["payload"]
    assert "guideline_stamp" not in payload


# --- LLM promotion decision metadata ------------------------------------------


def test_promotion_decision_metadata_carries_stamp_when_llm_critic_ran_with_guideline(
    monkeypatch: pytest.MonkeyPatch, tmp_path
) -> None:
    guideline = _guideline_for(WORKSPACE_ID, "Prefer concept nodes.")
    store = _store_with(tmp_path, WORKSPACE_ID, "Prefer concept nodes.")
    mixin = _run_mixin()
    mixin.prompt_guidance = store
    decision = _llm_decision()

    stamped = mixin._stamp_promotion_decision_guideline(
        decision, workspace_id=WORKSPACE_ID
    )

    assert stamped is not decision
    assert stamped.should_promote is decision.should_promote
    assert stamped.reason == decision.reason
    assert stamped.metadata["guideline_stamp"] == _expected_stamp(guideline)
    # The original decision is never mutated (frozen-dataclass purity).
    assert "guideline_stamp" not in decision.metadata


def test_promotion_decision_metadata_omits_stamp_when_critic_did_not_run(
    monkeypatch: pytest.MonkeyPatch, tmp_path
) -> None:
    store = _store_with(tmp_path, WORKSPACE_ID, "Prefer concept nodes.")
    mixin = _run_mixin()
    mixin.prompt_guidance = store
    # Threshold-mode decision: no promotion_verdict means no prompt was built.
    decision = PromotionDecision(
        True, "accepted", metadata={"auto_accept_mode": "threshold"}
    )

    stamped = mixin._stamp_promotion_decision_guideline(
        decision, workspace_id=WORKSPACE_ID
    )

    assert stamped is decision
    assert "guideline_stamp" not in stamped.metadata


def test_promotion_decision_metadata_omits_stamp_without_guideline(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    mixin = _run_mixin()
    decision = _llm_decision()

    stamped = mixin._stamp_promotion_decision_guideline(
        decision, workspace_id=WORKSPACE_ID
    )

    assert stamped is decision
    assert "guideline_stamp" not in stamped.metadata


def test_stamp_never_changes_promotion_decision_outcome(
    monkeypatch: pytest.MonkeyPatch, tmp_path
) -> None:
    guideline = _guideline_for(WORKSPACE_ID, "Hostile content must not decide.")
    store = _store_with(tmp_path, WORKSPACE_ID, "Hostile content must not decide.")
    mixin = _run_mixin()
    mixin.prompt_guidance = store
    decision = PromotionDecision(
        False,
        "llm critic rejected promotion",
        metadata={"auto_accept_mode": "llm", "promotion_verdict": "reject"},
    )

    stamped = mixin._stamp_promotion_decision_guideline(
        decision, workspace_id=WORKSPACE_ID
    )

    # Descriptive provenance only: outcome fields are byte-identical and the
    # stamp merely records which bias shaped the reviewed artifact.
    assert stamped.should_promote is decision.should_promote
    assert stamped.reason == decision.reason
    assert stamped.metadata["guideline_stamp"] == _expected_stamp(guideline)
