"""Knowledge-level self-compaction for the maintenance daemon.

Detection shortlists similar-node clusters (optionally informed by recent
CDC activity and context-window pressure), an LLM proposer drafts one
condensed summary per cluster, and a critic gates application. Application
is append-only: a new summary node is written and every source node is
superseded (redirected) or tombstoned with ``compacted_into`` lineage edges.
Nothing is ever deleted.
"""
from __future__ import annotations

import json
import math
from collections.abc import Callable, Iterable, Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Literal

from pydantic import BaseModel, Field

from kogwistar.cdc.change_event import ChangeEvent
from kogwistar.cdc.oplog import OplogReader
from kogwistar.engine_core import GraphKnowledgeEngine
from kogwistar.engine_core.models import Edge, Grounding, Node, Span
from kogwistar.id_provider import stable_id

from ..utils import _temporary_namespace
from .maintenance_control import (
    COMPACTION_SUPERSEDE_MODES,
    MaintenanceControlState,
)

# Oplog operations that count as "recent knowledge activity" for compaction
# detection. Tombstoning is an upsert/remove in the CDC taxonomy, so both are
# included; checkpoint/snapshot ops carry no entity activity.
COMPACTION_ACTIVITY_OPS: frozenset[str] = frozenset(
    {
        "node.upsert",
        "node.remove",
        "edge.upsert",
        "edge.remove",
        "doc.upsert",
        "doc.remove",
    }
)


@dataclass(frozen=True, slots=True)
class CompactionSettings:
    """Resolved compaction knobs for one background cycle."""

    enabled: bool
    context_threshold_pct: int
    similarity_threshold: float
    max_clusters_per_cycle: int
    supersede_mode: str
    recent_interest_count: int
    exploration_count: int


def compaction_settings_from_control(state: MaintenanceControlState) -> CompactionSettings:
    """Project the durable control state onto :class:`CompactionSettings`."""

    return CompactionSettings(
        enabled=bool(state.compaction_enabled),
        context_threshold_pct=int(state.compaction_context_threshold_pct),
        similarity_threshold=float(state.compaction_similarity_threshold),
        max_clusters_per_cycle=int(state.compaction_max_clusters_per_cycle),
        supersede_mode=str(state.compaction_supersede_mode),
        recent_interest_count=int(state.background_recent_interest_count),
        exploration_count=int(state.background_exploration_count),
    )


def context_pressure(*, used_tokens: float, budget_tokens: float) -> float:
    """Return used/budget context pressure as a ratio (0.0 when budget is 0)."""

    if budget_tokens <= 0:
        return 0.0
    return max(0.0, float(used_tokens) / float(budget_tokens))


def context_pressure_exceeded(
    *, used_tokens: float, budget_tokens: float, threshold_pct: int
) -> bool:
    """Return whether context usage reached the configured percentage."""

    if budget_tokens <= 0:
        return False
    return (
        context_pressure(used_tokens=used_tokens, budget_tokens=budget_tokens)
        * 100.0
        >= float(threshold_pct)
    )


def compaction_trigger_decision(
    *,
    used_tokens: float,
    budget_tokens: float,
    threshold_pct: int,
    cluster_count: int,
) -> tuple[bool, str]:
    """Decide whether a compaction cycle should run and why.

    Clusters are the work itself; context pressure only escalates the reason
    so the proposer prompt can bias toward aggressive condensation. Without
    candidates there is nothing to compact, so the cycle is skipped even at
    full pressure.
    """

    if cluster_count <= 0:
        return False, "no_candidates"
    if context_pressure_exceeded(
        used_tokens=used_tokens,
        budget_tokens=budget_tokens,
        threshold_pct=threshold_pct,
    ):
        return True, "context_pressure"
    return True, "cluster_similarity"


def cosine_similarity(left: Sequence[float], right: Sequence[float]) -> float:
    """Return cosine similarity, or 0.0 for missing/mismatched vectors."""

    if not left or not right or len(left) != len(right):
        return 0.0
    dot = sum(float(a) * float(b) for a, b in zip(left, right))
    norm_left = math.sqrt(sum(float(a) * float(a) for a in left))
    norm_right = math.sqrt(sum(float(b) * float(b) for b in right))
    if norm_left == 0.0 or norm_right == 0.0:
        return 0.0
    return dot / (norm_left * norm_right)


@dataclass(frozen=True, slots=True)
class CompactionCluster:
    """One shortlist of near-duplicate source nodes."""

    node_ids: tuple[str, ...]
    score: float
    reason: str


def _node_identity(node: object) -> str:
    getter = getattr(node, "safe_get_id", None)
    if callable(getter):
        return str(getter())
    return str(getattr(node, "id", "") or "")


def detect_compaction_clusters(
    nodes: Iterable[object],
    *,
    similarity_threshold: float,
    max_clusters: int,
) -> list[CompactionCluster]:
    """Greedily group embedded nodes whose similarity meets the threshold.

    Nodes without embeddings are skipped. Cluster score is the mean pairwise
    cosine similarity of its members. Deterministic: input order decides
    grouping, so a fixed batch is reproducible.
    """

    items: list[tuple[str, list[float]]] = []
    seen: set[str] = set()
    for node in nodes:
        node_id = _node_identity(node)
        if not node_id or node_id in seen:
            continue
        embedding = list(getattr(node, "embedding", None) or [])
        if len(embedding) < 2:
            continue
        seen.add(node_id)
        items.append((node_id, embedding))
    clusters: list[CompactionCluster] = []
    consumed: set[str] = set()
    for index, (node_id, embedding) in enumerate(items):
        if node_id in consumed:
            continue
        group = [node_id]
        consumed.add(node_id)
        for other_id, other_embedding in items[index + 1 :]:
            if other_id in consumed:
                continue
            if cosine_similarity(embedding, other_embedding) >= similarity_threshold:
                group.append(other_id)
                consumed.add(other_id)
        if len(group) < 2:
            continue
        group_set = set(group)
        embeddings = [vector for candidate, vector in items if candidate in group_set]
        scores = [
            cosine_similarity(embeddings[a], embeddings[b])
            for a in range(len(embeddings))
            for b in range(a + 1, len(embeddings))
        ]
        score = sum(scores) / len(scores) if scores else 0.0
        clusters.append(
            CompactionCluster(node_ids=tuple(group), score=score, reason="similarity")
        )
        if len(clusters) >= max_clusters:
            break
    return clusters


def read_recent_change_events(
    oplog_path: Path | str,
    *,
    since_seq: int,
    limit: int | None = None,
) -> list[ChangeEvent]:
    """Return CDC events after ``since_seq``; a missing/corrupt oplog is empty."""

    path = Path(oplog_path)
    if not path.exists():
        return []
    try:
        reader = OplogReader(path)
        return list(reader.iter_since(since_seq=int(since_seq), limit=limit))
    except (OSError, ValueError, TypeError, KeyError, json.JSONDecodeError):
        return []


class CompactionProposal(BaseModel):
    """One drafted condensation of a cluster of source nodes."""

    label: str = Field(min_length=1, max_length=512)
    summary: str = Field(min_length=1, max_length=8_000)
    node_ids: tuple[str, ...] = Field(min_length=2)
    confidence: float = Field(ge=0.0, le=1.0)
    rationale: str = Field(min_length=1, max_length=2_000)


class CompactionCritique(BaseModel):
    """Critic verdict for one proposal; rejection never mutates the graph."""

    approved: bool
    reason: str = Field(default="", max_length=2_000)


@dataclass(frozen=True, slots=True)
class CompactionApplyResult:
    """Durable result of one applied compaction."""

    summary_node_id: str
    superseded_ids: tuple[str, ...]
    lineage_edge_ids: tuple[str, ...]


@dataclass(frozen=True, slots=True)
class CompactionCycleOutcome:
    """Outcome of one propose/critic/apply cycle."""

    status: Literal["applied", "rejected", "skipped"]
    summary_node_id: str | None
    superseded_ids: tuple[str, ...]
    lineage_edge_ids: tuple[str, ...]
    reason: str


def apply_compaction(
    *,
    engine: GraphKnowledgeEngine,
    namespace: str,
    workspace_id: str,
    proposal: CompactionProposal,
    supersede_mode: str,
    guidance_stamp: Mapping[str, object] | None = None,
) -> CompactionApplyResult:
    """Write the summary node, supersede/tombstone sources, record lineage.

    Append-only contract: source nodes are never deleted. ``supersede`` mode
    redirects each source to the summary (tombstone + ``redirect_to_id``);
    ``tombstone`` mode tombstones without a redirect. ``compacted_into``
    lineage edges are written before the lifecycle transitions so provenance
    survives either mode.
    """

    if supersede_mode not in COMPACTION_SUPERSEDE_MODES:
        raise ValueError(f"invalid compaction supersede mode: {supersede_mode!r}")
    source_ids = tuple(
        dict.fromkeys(str(value) for value in proposal.node_ids if str(value).strip())
    )
    if len(source_ids) < 2:
        raise ValueError("compaction requires at least two source nodes")
    summary_node_id = str(stable_id("compaction_summary", workspace_id, *source_ids))
    summary_doc_id = f"_compaction:{summary_node_id}"
    metadata: dict[str, object] = {
        "workspace_id": workspace_id,
        "entity_type": "knowledge_node",
        "compaction_summary": True,
        "compacted_from_node_ids": list(source_ids),
        "compaction_supersede_mode": supersede_mode,
    }
    if guidance_stamp:
        digest = guidance_stamp.get("guideline_digest")
        version = guidance_stamp.get("version")
        if digest:
            metadata["guideline_digest"] = str(digest)
        if version is not None:
            metadata["guideline_version"] = version
    lineage_edge_ids: list[str] = []
    with _temporary_namespace(engine, namespace):
        engine.write.add_node(
            Node(
                id=summary_node_id,
                label=proposal.label,
                type="entity",
                summary=proposal.summary,
                doc_id=summary_doc_id,
                mentions=[
                    Grounding(
                        spans=[
                            Span.from_dummy_for_workflow(
                                f"compaction_summary:{summary_node_id}"
                            )
                        ]
                    )
                ],
                metadata=metadata,
            ),
            doc_id=summary_doc_id,
        )
        for source_id in source_ids:
            edge_id = str(
                stable_id("compaction_lineage", workspace_id, source_id, summary_node_id)
            )
            engine.write.add_edge(
                Edge(
                    id=edge_id,
                    label=f"compacted into {proposal.label}",
                    type="relationship",
                    summary=f"{source_id} compacted_into {summary_node_id}",
                    domain_id=workspace_id,
                    canonical_entity_id=edge_id,
                    properties={},
                    embedding=None,
                    doc_id=summary_doc_id,
                    source_ids=[source_id],
                    target_ids=[summary_node_id],
                    relation="compacted_into",
                    source_edge_ids=[],
                    target_edge_ids=[],
                    mentions=[
                        Grounding(
                            spans=[
                                Span.from_dummy_for_workflow(f"compaction_lineage:{edge_id}")
                            ]
                        )
                    ],
                    metadata={
                        "workspace_id": workspace_id,
                        "edge_kind": "compaction_lineage",
                        "compaction_summary_node_id": summary_node_id,
                        "source_node_id": source_id,
                    },
                )
            )
            lineage_edge_ids.append(edge_id)
            if supersede_mode == "supersede":
                engine.lifecycle.redirect_node(
                    source_id,
                    summary_node_id,
                    reason="compacted_into_summary",
                    deleted_by="knowledge_compaction",
                )
            else:
                engine.lifecycle.tombstone_node(
                    source_id,
                    reason="compacted_into_summary",
                    deleted_by="knowledge_compaction",
                )
    return CompactionApplyResult(
        summary_node_id=summary_node_id,
        superseded_ids=source_ids,
        lineage_edge_ids=tuple(lineage_edge_ids),
    )


def run_compaction_cycle(
    *,
    engine: GraphKnowledgeEngine,
    namespace: str,
    workspace_id: str,
    proposal: CompactionProposal,
    critic: Callable[[CompactionProposal], object],
    supersede_mode: str,
    guidance_stamp: Mapping[str, object] | None = None,
    on_provider_call: Callable[[str], object] | None = None,
    enforce_interval: Callable[[], object] | None = None,
) -> CompactionCycleOutcome:
    """Run one paced propose/critic/apply cycle for a single proposal.

    ``on_provider_call`` reserves pacing before the critic invocation and
    ``enforce_interval`` spaces it afterwards, mirroring the crosslink
    provider-call ledger. A rejected critic produces no graph mutation.
    """

    if on_provider_call is not None:
        on_provider_call("compaction_critic")
    critique = critic(proposal)
    if isinstance(critique, Mapping):
        critique = CompactionCritique.model_validate(dict(critique))
    if enforce_interval is not None:
        enforce_interval()
    if not getattr(critique, "approved", False):
        return CompactionCycleOutcome(
            status="rejected",
            summary_node_id=None,
            superseded_ids=(),
            lineage_edge_ids=(),
            reason=str(getattr(critique, "reason", "") or "critic_rejected"),
        )
    result = apply_compaction(
        engine=engine,
        namespace=namespace,
        workspace_id=workspace_id,
        proposal=proposal,
        supersede_mode=supersede_mode,
        guidance_stamp=guidance_stamp,
    )
    return CompactionCycleOutcome(
        status="applied",
        summary_node_id=result.summary_node_id,
        superseded_ids=result.superseded_ids,
        lineage_edge_ids=result.lineage_edge_ids,
        reason="critic_approved",
    )


__all__ = [
    "COMPACTION_ACTIVITY_OPS",
    "CompactionApplyResult",
    "CompactionCluster",
    "CompactionCritique",
    "CompactionCycleOutcome",
    "CompactionProposal",
    "CompactionSettings",
    "apply_compaction",
    "compaction_settings_from_control",
    "compaction_trigger_decision",
    "context_pressure",
    "context_pressure_exceeded",
    "cosine_similarity",
    "detect_compaction_clusters",
    "read_recent_change_events",
    "run_compaction_cycle",
]
