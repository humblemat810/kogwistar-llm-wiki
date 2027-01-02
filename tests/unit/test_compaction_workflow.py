"""Frozen test batch for the self-compaction maintenance capability.

Each selector below is part of the frozen batch for the
``knowledge_compaction`` goal item. Do not add selectors to this file to
defer closure; add new tests only for reproduced regressions or approved
contract changes.
"""
from __future__ import annotations

from dataclasses import dataclass, field

import pytest

from kogwistar.cdc.change_event import ChangeEvent
from kogwistar.cdc.oplog import OplogWriter
from kogwistar.engine_core.models import Grounding, Node, Span

from kogwistar_llm_wiki.configuration.workspace import WorkspaceNamespaces
from kogwistar_llm_wiki.curation_guideline import (
    CurationGuidelineStore,
    build_curation_guideline,
    resolve_guidance_block,
    resolve_guidance_stamp,
)
from kogwistar_llm_wiki.maintenance.compaction import (
    CompactionCritique,
    CompactionProposal,
    apply_compaction,
    compaction_settings_from_control,
    compaction_trigger_decision,
    context_pressure,
    context_pressure_exceeded,
    detect_compaction_clusters,
    read_recent_change_events,
    run_compaction_cycle,
)
from kogwistar_llm_wiki.maintenance.maintenance_control import (
    MaintenanceControl,
    MaintenanceControlState,
)
from kogwistar_llm_wiki.maintenance.maintenance_designs import build_compaction_design
from kogwistar_llm_wiki.maintenance.maintenance_job_lowering import (
    maintenance_intent_for_job_kind,
)
from kogwistar_llm_wiki.maintenance.maintenance_patches import MaintenanceIntent
from kogwistar_llm_wiki.maintenance.maintenance_policy import (
    COMPACTION_MAINTENANCE_KINDS,
    COMPACTION_WORKFLOW_ID,
    workflow_id_for_maintenance_kind,
)
from kogwistar_llm_wiki.utils import _temporary_namespace


@dataclass
class _FakeNode:
    node_id: str
    embedding: list[float] = field(default_factory=list)

    def safe_get_id(self) -> str:
        return self.node_id


def _proposal(node_ids: tuple[str, ...] = ("n1", "n2")) -> CompactionProposal:
    return CompactionProposal(
        label="MagicCube overview",
        summary="Condensed overview of duplicate MagicCube concept nodes.",
        node_ids=node_ids,
        confidence=0.9,
        rationale="Near-duplicate concept nodes describe the same entity.",
    )


def _approved_critic(proposal: CompactionProposal) -> CompactionCritique:
    return CompactionCritique(approved=True, reason="verified duplicate concepts")


def _rejected_critic(proposal: CompactionProposal) -> CompactionCritique:
    return CompactionCritique(approved=False, reason="summary loses provenance detail")


def _seed_kg_nodes(engine, namespace: str, node_ids: tuple[str, ...]) -> None:
    with _temporary_namespace(engine, namespace):
        for node_id in node_ids:
            engine.write.add_node(
                Node(
                    id=node_id,
                    label=f"Concept {node_id}",
                    type="entity",
                    summary=f"MagicCube concept {node_id} duplicate content",
                    doc_id=f"_compaction_seed:{node_id}",
                    embedding=[1.0, 0.0],
                    mentions=[
                        Grounding(
                            spans=[
                                Span.from_dummy_for_workflow(f"seed:{node_id}")
                            ]
                        )
                    ],
                    metadata={"workspace_id": "compaction-it", "entity_type": "knowledge_node"},
                )
            )


def _read_nodes(engine, namespace: str, ids: list[str], *, resolve_mode: str):
    with _temporary_namespace(engine, namespace):
        return engine.read.get_nodes(ids=ids, resolve_mode=resolve_mode)  # type: ignore[arg-type]


def _read_lineage_edges(engine, namespace: str, edge_ids: list[str]):
    with _temporary_namespace(engine, namespace):
        return engine.read.get_edges(ids=edge_ids, resolve_mode="include_tombstones")


def test_compaction_workflow_design_names_all_lifecycle_stages() -> None:
    design = build_compaction_design()
    labels = {node.label for node in design.nodes}
    assert design.workflow_id == COMPACTION_WORKFLOW_ID
    assert {
        "Detect Compaction Candidates",
        "Select Bounded Clusters",
        "Assemble Source Evidence",
        "Propose Compaction",
        "Critic Review",
        "Apply Compaction",
        "Record Outcome",
        "Continue Exploration",
    } <= labels
    assert len(design.edges) >= len(design.nodes)
    group_nodes = [
        node
        for node in design.nodes
        if bool((node.metadata or {}).get("hyperedge_group"))
    ]
    assert group_nodes, "compaction design must model the cluster hyperedge group"
    start = next(node for node in design.nodes if (node.metadata or {}).get("wf_start"))
    assert start.label == "Detect Compaction Candidates"


def test_kind_maps_to_compaction_workflow_id() -> None:
    assert "knowledge_compaction" in COMPACTION_MAINTENANCE_KINDS
    assert workflow_id_for_maintenance_kind("knowledge_compaction") == COMPACTION_WORKFLOW_ID


def test_compaction_intent_lowering() -> None:
    assert maintenance_intent_for_job_kind("knowledge_compaction") == MaintenanceIntent.DERIVE_SUMMARY


def test_compaction_disabled_by_default_and_knob_enables(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    for name in (
        "LLM_WIKI_MAINTENANCE_COMPACTION_ENABLED",
        "LLM_WIKI_MAINTENANCE_COMPACTION_CONTEXT_THRESHOLD_PCT",
        "LLM_WIKI_MAINTENANCE_COMPACTION_SIMILARITY_THRESHOLD",
        "LLM_WIKI_MAINTENANCE_COMPACTION_MAX_CLUSTERS_PER_CYCLE",
        "LLM_WIKI_MAINTENANCE_COMPACTION_SUPERSEDE_MODE",
    ):
        monkeypatch.delenv(name, raising=False)
    state = MaintenanceControlState.from_mapping({})
    assert state.compaction_enabled is False
    assert state.compaction_context_threshold_pct == 85
    assert state.compaction_similarity_threshold == pytest.approx(0.82)
    assert state.compaction_max_clusters_per_cycle == 3
    assert state.compaction_supersede_mode == "supersede"

    state = MaintenanceControlState.from_mapping(
        {
            "compaction_enabled": True,
            "compaction_supersede_mode": "tombstone",
            "compaction_context_threshold_pct": 70,
            "compaction_similarity_threshold": 0.9,
            "compaction_max_clusters_per_cycle": 5,
        }
    )
    assert state.compaction_enabled is True
    assert state.compaction_supersede_mode == "tombstone"
    assert state.compaction_context_threshold_pct == 70
    assert state.compaction_similarity_threshold == pytest.approx(0.9)
    assert state.compaction_max_clusters_per_cycle == 5

    monkeypatch.setenv("LLM_WIKI_MAINTENANCE_COMPACTION_ENABLED", "true")
    monkeypatch.setenv("LLM_WIKI_MAINTENANCE_COMPACTION_SUPERSEDE_MODE", "tombstone")
    state = MaintenanceControlState.from_mapping({})
    assert state.compaction_enabled is True
    assert state.compaction_supersede_mode == "tombstone"

    with pytest.raises(ValueError):
        MaintenanceControlState.from_mapping({"compaction_supersede_mode": "delete"})
    with pytest.raises(ValueError):
        MaintenanceControlState.from_mapping({"compaction_context_threshold_pct": 120})
    with pytest.raises(ValueError):
        MaintenanceControlState.from_mapping({"compaction_similarity_threshold": 1.5})


def test_compaction_knobs_hot_reload_from_control_state(tmp_path) -> None:
    control = MaintenanceControl(tmp_path)
    control.update(
        compaction_enabled=True,
        compaction_context_threshold_pct=70,
        actor="test",
    )
    assert control.get().compaction_enabled is True
    assert control.get().compaction_context_threshold_pct == 70

    reloaded = MaintenanceControl(tmp_path).get()
    assert reloaded.compaction_enabled is True
    assert reloaded.compaction_context_threshold_pct == 70

    control.update(compaction_enabled=False, actor="test")
    assert control.get().compaction_enabled is False


def test_ratio_knobs_preserve_default_recent_vs_exploration_split() -> None:
    state = MaintenanceControlState.from_mapping({})
    assert state.background_recent_interest_count == 6
    assert state.background_exploration_count == 6

    state = MaintenanceControlState.from_mapping(
        {"background_recent_interest_count": 2, "background_exploration_count": 4}
    )
    assert state.background_recent_interest_count == 2
    assert state.background_exploration_count == 4

    settings = compaction_settings_from_control(state)
    assert settings.recent_interest_count == 2
    assert settings.exploration_count == 4
    assert settings.enabled is False

    # Contract change (lane-strategy batch, 2027-01-02): 0 is a legal
    # "lane off" value for the split knobs; the all-lanes-zero guard lives in
    # tests/unit/test_background_curation_lanes.py.
    assert (
        MaintenanceControlState.from_mapping({"background_recent_interest_count": 0}).background_recent_interest_count
        == 0
    )
    with pytest.raises(ValueError):
        MaintenanceControlState.from_mapping({"background_exploration_count": 99})


def test_context_pressure_trigger_decision() -> None:
    assert context_pressure(used_tokens=500.0, budget_tokens=1000.0) == pytest.approx(0.5)
    assert context_pressure(used_tokens=0.0, budget_tokens=0.0) == 0.0
    assert context_pressure_exceeded(
        used_tokens=860.0, budget_tokens=1000.0, threshold_pct=85
    ) is True
    assert context_pressure_exceeded(
        used_tokens=840.0, budget_tokens=1000.0, threshold_pct=85
    ) is False
    assert context_pressure_exceeded(
        used_tokens=10.0, budget_tokens=0.0, threshold_pct=85
    ) is False

    triggered, reason = compaction_trigger_decision(
        used_tokens=900.0, budget_tokens=1000.0, threshold_pct=85, cluster_count=2
    )
    assert triggered is True
    assert reason == "context_pressure"

    triggered, reason = compaction_trigger_decision(
        used_tokens=100.0, budget_tokens=1000.0, threshold_pct=85, cluster_count=1
    )
    assert triggered is True
    assert reason == "cluster_similarity"

    triggered, reason = compaction_trigger_decision(
        used_tokens=900.0, budget_tokens=1000.0, threshold_pct=85, cluster_count=0
    )
    assert triggered is False
    assert reason == "no_candidates"


def test_cdc_detector_reads_oplog_since_watermark(tmp_path) -> None:
    path = tmp_path / "changes.jsonl"
    writer = OplogWriter(path)
    for index in range(3):
        writer.append(
            ChangeEvent(
                seq=index + 1,
                op="node.upsert",
                ts_unix_ms=1_000 + index,
                entity={
                    "kind": "node",
                    "id": f"node-{index}",
                    "kg_graph_type": "knowledge",
                    "url": "",
                },
                payload=None,
                run_id="run-1",
                step_id="step-1",
            )
        )
    events = read_recent_change_events(path, since_seq=1)
    assert [event.seq for event in events] == [2, 3]
    assert read_recent_change_events(tmp_path / "missing.jsonl", since_seq=0) == []
    limited = read_recent_change_events(path, since_seq=0, limit=1)
    assert [event.seq for event in limited] == [1]


def test_similar_cluster_shortlist_and_threshold() -> None:
    nodes = [
        _FakeNode("n1", embedding=[1.0, 0.0]),
        # Near-duplicate, not identical: cosine ~0.98 so the 0.9 threshold
        # clusters and the 0.99 threshold rejects (fixture repair; the
        # original identical vector made score 1.0 contradict the 0.99 case).
        _FakeNode("n2", embedding=[1.0, 0.2]),
        _FakeNode("n3", embedding=[0.0, 1.0]),
    ]
    clusters = detect_compaction_clusters(
        nodes, similarity_threshold=0.9, max_clusters=3
    )
    assert len(clusters) == 1
    assert set(clusters[0].node_ids) == {"n1", "n2"}
    assert clusters[0].score >= 0.9
    assert detect_compaction_clusters(
        nodes, similarity_threshold=0.99, max_clusters=3
    ) == []
    capped = detect_compaction_clusters(
        [
            _FakeNode("a1", embedding=[1.0, 0.0]),
            _FakeNode("a2", embedding=[1.0, 0.0]),
            _FakeNode("b1", embedding=[0.0, 1.0]),
            _FakeNode("b2", embedding=[0.0, 1.0]),
        ],
        similarity_threshold=0.9,
        max_clusters=1,
    )
    assert len(capped) == 1


def test_apply_creates_summary_supersedes_sources_with_lineage(namespace_engines) -> None:
    workspace_id = "compaction-apply"
    ns = WorkspaceNamespaces(workspace_id)
    engine = namespace_engines.kg
    source_ids = ("ws-compaction-apply:node:alpha", "ws-compaction-apply:node:beta")
    _seed_kg_nodes(engine, ns.curated_kg_space, source_ids)

    result = apply_compaction(
        engine=engine,
        namespace=ns.curated_kg_space,
        workspace_id=workspace_id,
        proposal=_proposal(source_ids),
        supersede_mode="supersede",
        guidance_stamp={"guideline_digest": "sha256:abc", "version": 1},
    )
    assert result.summary_node_id
    assert set(result.superseded_ids) == set(source_ids)
    assert len(result.lineage_edge_ids) == len(source_ids)

    summary_nodes = _read_nodes(
        engine, ns.curated_kg_space, [result.summary_node_id], resolve_mode="active_only"
    )
    assert len(summary_nodes) == 1
    summary = summary_nodes[0]
    assert summary.metadata.get("compaction_summary") is True
    assert sorted(summary.metadata.get("compacted_from_node_ids") or []) == sorted(source_ids)
    assert summary.metadata.get("guideline_digest") == "sha256:abc"

    sources = _read_nodes(engine, ns.curated_kg_space, list(source_ids), resolve_mode="include_tombstones")
    by_id = {str(node.safe_get_id()): node for node in sources}
    for node_id in source_ids:
        metadata = dict(by_id[node_id].metadata or {})
        assert metadata.get("lifecycle_status") == "tombstoned"
        assert metadata.get("redirect_to_id") == result.summary_node_id

    edges = _read_lineage_edges(engine, ns.curated_kg_space, result.lineage_edge_ids)
    assert len(edges) == len(source_ids)
    for edge in edges:
        assert edge.relation == "compacted_into"
        assert edge.target_ids == [result.summary_node_id]


def test_tombstone_mode_marks_sources(namespace_engines) -> None:
    workspace_id = "compaction-tombstone"
    ns = WorkspaceNamespaces(workspace_id)
    engine = namespace_engines.kg
    source_ids = ("ws-compaction-tombstone:node:alpha", "ws-compaction-tombstone:node:beta")
    _seed_kg_nodes(engine, ns.curated_kg_space, source_ids)

    result = apply_compaction(
        engine=engine,
        namespace=ns.curated_kg_space,
        workspace_id=workspace_id,
        proposal=_proposal(source_ids),
        supersede_mode="tombstone",
    )
    assert result.summary_node_id
    sources = _read_nodes(engine, ns.curated_kg_space, list(source_ids), resolve_mode="include_tombstones")
    by_id = {str(node.safe_get_id()): node for node in sources}
    for node_id in source_ids:
        metadata = dict(by_id[node_id].metadata or {})
        assert metadata.get("lifecycle_status") == "tombstoned"
        assert not metadata.get("redirect_to_id")
    # Lineage edges are still recorded so provenance survives tombstoning.
    assert len(result.lineage_edge_ids) == len(source_ids)


def test_no_mutation_when_critic_rejects(namespace_engines) -> None:
    workspace_id = "compaction-reject"
    ns = WorkspaceNamespaces(workspace_id)
    engine = namespace_engines.kg
    source_ids = ("ws-compaction-reject:node:alpha", "ws-compaction-reject:node:beta")
    _seed_kg_nodes(engine, ns.curated_kg_space, source_ids)

    outcome = run_compaction_cycle(
        engine=engine,
        namespace=ns.curated_kg_space,
        workspace_id=workspace_id,
        proposal=_proposal(source_ids),
        critic=_rejected_critic,
        supersede_mode="supersede",
    )
    assert outcome.status == "rejected"
    assert outcome.summary_node_id is None
    assert outcome.superseded_ids == ()

    nodes = _read_nodes(engine, ns.curated_kg_space, list(source_ids), resolve_mode="active_only")
    assert len(nodes) == 2
    for node in nodes:
        metadata = dict(node.metadata or {})
        assert metadata.get("lifecycle_status") != "tombstoned"


def test_run_compaction_cycle_applies_and_paces_provider_calls(namespace_engines) -> None:
    workspace_id = "compaction-pace"
    ns = WorkspaceNamespaces(workspace_id)
    engine = namespace_engines.kg
    source_ids = ("ws-compaction-pace:node:alpha", "ws-compaction-pace:node:beta")
    _seed_kg_nodes(engine, ns.curated_kg_space, source_ids)

    calls: list[str] = []
    outcome = run_compaction_cycle(
        engine=engine,
        namespace=ns.curated_kg_space,
        workspace_id=workspace_id,
        proposal=_proposal(source_ids),
        critic=_approved_critic,
        supersede_mode="supersede",
        on_provider_call=lambda reason: calls.append(f"reserve:{reason}"),
        enforce_interval=lambda: calls.append("interval"),
    )
    assert outcome.status == "applied"
    assert outcome.summary_node_id
    assert calls == ["reserve:compaction_critic", "interval"]

    nodes = _read_nodes(engine, ns.curated_kg_space, list(source_ids), resolve_mode="include_tombstones")
    by_id = {str(node.safe_get_id()): node for node in nodes}
    for node_id in source_ids:
        metadata = dict(by_id[node_id].metadata or {})
        assert metadata.get("lifecycle_status") == "tombstoned"
        assert metadata.get("redirect_to_id") == outcome.summary_node_id


def test_guideline_stamp_appended_and_baseline_unchanged(tmp_path) -> None:
    store = CurationGuidelineStore(tmp_path)
    workspace_id = "ws-compaction-guideline"
    # Baseline: no guideline means no block and no stamp (byte-identical prompts).
    assert resolve_guidance_block(store, workspace_id, scope="curation") is None
    assert resolve_guidance_stamp(store, workspace_id) is None

    guideline = build_curation_guideline(
        workspace_id=workspace_id,
        guideline="shared curation guidance",
        curation_guideline="prefer merging duplicate concept nodes",
    )
    store.write(guideline)
    block = resolve_guidance_block(store, workspace_id, scope="curation")
    assert block is not None
    assert "prefer merging duplicate concept nodes" in block
    stamp = resolve_guidance_stamp(store, workspace_id)
    assert stamp is not None
    assert stamp["guideline_digest"] == guideline.guideline_digest
