"""Frozen batch: background curation lane strategy (WIP-first, rotation, cooldown).

Contract under test (design agreed 2027-01-02):

1. Review-subject rotation across cycles with persisted turn history, so no
   single candidate can monopolise the review slot (downstream ISSUE: the
   ``document_group`` container won every cycle).
2. Container/structural nodes (``document_group`` artifacts, explicitly
   excluded stamps) are never review subjects.
3. WIP-first continuation: nodes stamped ``curation_state=in_progress`` lead
   the next cycle and are exempt from cooldown; turn-cap exhaustion stalls a
   topic into cooldown; ``complete``/``blocked`` stamps stop selection.
4. Persisted lanes: recent interest ranks by decaying recency with numeric
   ``updated_at_ms`` (not lexicographic), optional 1-hop neighbor extension,
   stratified probe modes (gaussian/centroid_jitter/local_perturbation/off),
   and a structure-only bootstrap lane for cold starts without embeddings.
5. Lane knobs are hot-reloadable through control.json with 0-allowed bounds
   and an at-least-one-lane guard, and are wired onto the maintenance-control
   CLI.
"""

from __future__ import annotations

import json
from contextlib import nullcontext
from types import SimpleNamespace

import pytest

import kogwistar_llm_wiki.daemons.maintenance_budget as budget_module
from kogwistar_llm_wiki.cli import server_commands
from kogwistar_llm_wiki.cli.argument_parser import build_argument_parser
from kogwistar_llm_wiki.daemon import MaintenanceDaemon
from kogwistar_llm_wiki.maintenance import maintenance_control as control_module
from kogwistar_llm_wiki.maintenance.maintenance_control import (
    MaintenanceControl,
    MaintenanceControlState,
)
from kogwistar_llm_wiki.maintenance.maintenance_selection import (
    select_embedding_exploration,
    select_neighbor_extension,
)


class FakeNode:
    def __init__(self, node_id: str, vector: list[float] | None, **metadata: object) -> None:
        self.id = node_id
        self.embedding = vector
        self.metadata = metadata

    def safe_get_id(self) -> str:
        return self.id


class FakeEdge:
    def __init__(self, source_ids: list[str], target_ids: list[str]) -> None:
        self.source_ids = source_ids
        self.target_ids = target_ids
        self.metadata: dict[str, object] = {}


class _CapturingJobs:
    def __init__(self, sink: list[dict[str, object]]) -> None:
        self._sink = sink

    def list(self, **_kwargs):
        return []

    def enqueue(self, **kwargs):
        self._sink.append(kwargs)
        return str(kwargs["job_id"])


def _make_daemon(tmp_path, nodes, edges=None):
    enqueued: list[dict[str, object]] = []
    read_kwargs: dict[str, object] = {"get_nodes": lambda **_: nodes}
    if edges is not None:
        read_kwargs["get_edges"] = lambda **_: edges
    graph = SimpleNamespace(read=SimpleNamespace(**read_kwargs))
    engines = SimpleNamespace(kg=graph, conversation=SimpleNamespace(jobs=_CapturingJobs(enqueued)))
    daemon = object.__new__(MaintenanceDaemon)
    daemon.engines = engines
    daemon.workspace_id = "demo"
    daemon.background_interval = 1.0
    daemon._background_state_path = tmp_path / "maintenance" / "background_state.json"
    daemon._background_state = daemon._load_background_state()
    daemon._last_background_cycle_at_ms = 0
    daemon._cycle_number = int(daemon._background_state.get("cycle_number") or 0)
    daemon._recent_background_ids = set(daemon._background_state.get("recent_candidate_ids") or [])
    daemon._worker = SimpleNamespace(_emit_trace=lambda *_args, **_kwargs: None)
    return daemon, enqueued


def _run_cycle(monkeypatch, tmp_path, nodes, *, state=None, daemon=None, edges=None):
    if daemon is None:
        daemon, enqueued = _make_daemon(tmp_path, nodes, edges)
    else:
        enqueued = []
        daemon.engines.conversation.jobs = _CapturingJobs(enqueued)
        if edges is not None:
            daemon.engines.kg.read.get_edges = lambda **_: edges
    monkeypatch.setattr(budget_module, "_temporary_namespace", lambda *_args: nullcontext())
    control_state = state or MaintenanceControlState(background_enabled=True)
    daemon._last_background_cycle_at_ms = 0
    daemon._schedule_background_cycle(control_state)
    return daemon, enqueued


def _subjects(enqueued: list[dict[str, object]]) -> list[str]:
    return [str(item["payload"]["subject_id"]) for item in enqueued]


# --- 1/2. neighbor extension ------------------------------------------------


def test_neighbor_extension_walks_one_hop_and_dedupes() -> None:
    nodes = [FakeNode(name, [1.0, 0.0]) for name in ("s1", "a", "b", "c")]
    edges = [
        FakeEdge(["s1"], ["a"]),
        FakeEdge(["s1"], ["b"]),
        FakeEdge(["b"], ["c"]),
        FakeEdge(["a"], ["s1"]),
    ]
    result = select_neighbor_extension(
        ["s1"], nodes, edges, max_candidates=10, excluded_ids=set()
    )
    assert [item.candidate_id for item in result] == ["a", "b"]
    assert all(item.reason == "neighbor_interest" for item in result)
    capped = select_neighbor_extension(["s1"], nodes, edges, max_candidates=1, excluded_ids=set())
    assert [item.candidate_id for item in capped] == ["a"]
    excluded = select_neighbor_extension(
        ["s1"], nodes, edges, max_candidates=10, excluded_ids={"a"}
    )
    assert [item.candidate_id for item in excluded] == ["b"]


def test_neighbor_extension_zero_count_returns_empty() -> None:
    nodes = [FakeNode("s1", [1.0, 0.0]), FakeNode("a", [0.0, 1.0])]
    edges = [FakeEdge(["s1"], ["a"])]
    assert select_neighbor_extension(["s1"], nodes, edges, max_candidates=0) == []


# --- 3/4/5. probe modes ------------------------------------------------------


def test_probe_mode_centroid_jitter_anchors_on_interest() -> None:
    nodes = [
        FakeNode("near", [0.9, 0.1]),
        FakeNode("far", [0.0, 1.0]),
        FakeNode("far2", [0.0, 0.95]),
    ]
    anchors = [[1.0, 0.0], [0.8, 0.2]]
    ranked, strategy = select_embedding_exploration(
        nodes,
        dimension=2,
        cycle_seed=11,
        max_candidates=3,
        probe_mode="centroid_jitter",
        anchor_vectors=anchors,
    )
    assert strategy == "embedding_probe"
    assert ranked[0].candidate_id == "near"
    repeat, _ = select_embedding_exploration(
        nodes,
        dimension=2,
        cycle_seed=11,
        max_candidates=3,
        probe_mode="centroid_jitter",
        anchor_vectors=anchors,
    )
    assert [item.as_dict() for item in ranked] == [item.as_dict() for item in repeat]


def test_probe_mode_local_perturbation_stays_near_anchor() -> None:
    nodes = [
        FakeNode("anchor", [1.0, 0.0]),
        FakeNode("close", [0.9, 0.1]),
        FakeNode("orthogonal", [0.0, 1.0]),
    ]
    for seed in (1, 2, 3, 4, 5):
        ranked, strategy = select_embedding_exploration(
            nodes,
            dimension=2,
            cycle_seed=seed,
            max_candidates=3,
            probe_mode="local_perturbation",
        )
        assert strategy == "embedding_probe"
        assert ranked[0].candidate_id in {"anchor", "close"}
        assert ranked[-1].candidate_id == "orthogonal"


def test_probe_mode_off_disables_exploration() -> None:
    nodes = [FakeNode("a", [1.0, 0.0])]
    ranked, strategy = select_embedding_exploration(
        nodes, dimension=1, cycle_seed=7, max_candidates=3, probe_mode="off"
    )
    assert ranked == []
    assert strategy == "embedding_probe_off"


# --- 6/7. control-state knobs ------------------------------------------------


def test_lane_knob_defaults_bounds_and_all_zero_guard() -> None:
    state = MaintenanceControlState.from_mapping({})
    assert state.background_recent_interest_count == 6
    assert state.background_exploration_count == 6
    assert state.background_wip_count == 2
    assert state.background_topic_max_turns == 3
    assert state.background_neighbor_count == 4
    assert state.background_review_cooldown_hours == 24
    assert state.background_interest_half_life_hours == 24
    assert state.background_probe_mode == "gaussian"

    assert MaintenanceControlState.from_mapping(
        {"background_recent_interest_count": 0}
    ).background_recent_interest_count == 0
    assert MaintenanceControlState.from_mapping(
        {"background_exploration_count": 0}
    ).background_exploration_count == 0

    with pytest.raises(ValueError):
        MaintenanceControlState.from_mapping(
            {
                "background_recent_interest_count": 0,
                "background_exploration_count": 0,
                "background_wip_count": 0,
            }
        )
    with pytest.raises(ValueError):
        MaintenanceControlState.from_mapping({"background_recent_interest_count": 51})
    with pytest.raises(ValueError):
        MaintenanceControlState.from_mapping({"background_exploration_count": -1})
    with pytest.raises(ValueError):
        MaintenanceControlState.from_mapping({"background_wip_count": 11})
    with pytest.raises(ValueError):
        MaintenanceControlState.from_mapping({"background_topic_max_turns": 0})
    with pytest.raises(ValueError):
        MaintenanceControlState.from_mapping({"background_neighbor_count": 21})
    with pytest.raises(ValueError):
        MaintenanceControlState.from_mapping({"background_review_cooldown_hours": 721})
    with pytest.raises(ValueError):
        MaintenanceControlState.from_mapping({"background_interest_half_life_hours": 0})
    with pytest.raises(ValueError):
        MaintenanceControlState.from_mapping({"background_probe_mode": "turbo"})


def test_lane_knobs_hot_reload_through_control_json(tmp_path) -> None:
    control = MaintenanceControl(tmp_path)
    control.update(
        background_wip_count=5,
        background_probe_mode="centroid_jitter",
        background_review_cooldown_hours=12,
        actor="test",
    )
    reloaded = MaintenanceControl(tmp_path).get()
    assert reloaded.background_wip_count == 5
    assert reloaded.background_probe_mode == "centroid_jitter"
    assert reloaded.background_review_cooldown_hours == 12

    raw = json.loads((tmp_path / "maintenance" / "control.json").read_text(encoding="utf-8"))
    raw["background_recent_interest_count"] = 1
    (tmp_path / "maintenance" / "control.json").write_text(json.dumps(raw), encoding="utf-8")
    assert MaintenanceControl(tmp_path).get().background_recent_interest_count == 1

    with pytest.raises(ValueError):
        control.update(
            background_recent_interest_count=0,
            background_exploration_count=0,
            actor="test",
        )


# --- 8. container exclusion (downstream regression selector) -----------------


def test_container_nodes_excluded_from_background_review(monkeypatch, tmp_path) -> None:
    nodes = [
        FakeNode(
            "ws:demo:node:topic:page:abc",
            [1.0, 0.0],
            workspace_id="demo",
            graph_space="curated_kg",
            entity_type="topic",
            source_document_id="doc-1",
            updated_at_ms=50,
        ),
        FakeNode(
            "group-1",
            [1.0, 0.0],
            workspace_id="demo",
            graph_space="curated_kg",
            artifact_kind="document_group",
            entity_type="document_group",
            updated_at_ms=999,
        ),
        FakeNode(
            "explicit-out",
            [0.0, 1.0],
            workspace_id="demo",
            graph_space="curated_kg",
            entity_type="concept",
            background_review_excluded=True,
            updated_at_ms=998,
        ),
    ]
    _daemon, enqueued = _run_cycle(monkeypatch, tmp_path, nodes)
    assert len(enqueued) == 1
    payload = enqueued[0]["payload"]
    assert payload["subject_id"] == "ws:demo:node:topic:page:abc"
    assert "group-1" not in {item["candidate_id"] for item in payload["candidates"]}
    assert "explicit-out" not in {item["candidate_id"] for item in payload["candidates"]}


# --- 9/10. rotation + persisted history --------------------------------------


def test_review_subject_rotates_across_cycles(monkeypatch, tmp_path) -> None:
    nodes = [
        FakeNode("n1", [1.0, 0.0], workspace_id="demo", graph_space="curated_kg", updated_at_ms=30),
        FakeNode("n2", [0.0, 1.0], workspace_id="demo", graph_space="curated_kg", updated_at_ms=20),
        FakeNode("n3", [1.0, 1.0], workspace_id="demo", graph_space="curated_kg", updated_at_ms=10),
    ]
    daemon, enqueued = _make_daemon(tmp_path, nodes)
    state = MaintenanceControlState(background_enabled=True)
    for _ in range(3):
        _daemon, batch = _run_cycle(monkeypatch, tmp_path, nodes, state=state, daemon=daemon)
        enqueued.extend(batch)
    assert _subjects(enqueued) == ["n1", "n2", "n3"]


def test_review_history_persists_across_restart(monkeypatch, tmp_path) -> None:
    nodes = [
        FakeNode("n1", [1.0, 0.0], workspace_id="demo", graph_space="curated_kg", updated_at_ms=30),
        FakeNode("n2", [0.0, 1.0], workspace_id="demo", graph_space="curated_kg", updated_at_ms=20),
    ]
    state = MaintenanceControlState(background_enabled=True)
    daemon, enqueued = _run_cycle(monkeypatch, tmp_path, nodes, state=state)
    assert _subjects(enqueued) == ["n1"]

    second, second_enqueued = _make_daemon(tmp_path, nodes)
    monkeypatch.setattr(budget_module, "_temporary_namespace", lambda *_args: nullcontext())
    second._schedule_background_cycle(state)
    assert _subjects(second_enqueued) == ["n2"]

    raw = json.loads(
        (tmp_path / "maintenance" / "background_state.json").read_text(encoding="utf-8")
    )
    history = raw["review_history"]
    assert history["n1"]["turns"] == 1
    assert history["n2"]["turns"] == 1


# --- 11. turn cap + cooldown --------------------------------------------------


def test_turn_cap_stalls_topic_and_cooldown_excludes_it(monkeypatch, tmp_path) -> None:
    nodes = [
        FakeNode("n1", [1.0, 0.0], workspace_id="demo", graph_space="curated_kg", updated_at_ms=30),
        FakeNode("n2", [0.0, 1.0], workspace_id="demo", graph_space="curated_kg", updated_at_ms=20),
    ]
    state = MaintenanceControlState(
        background_enabled=True, background_topic_max_turns=2, background_review_cooldown_hours=24
    )
    daemon, enqueued = _make_daemon(tmp_path, nodes)
    for _ in range(5):
        _daemon, batch = _run_cycle(monkeypatch, tmp_path, nodes, state=state, daemon=daemon)
        enqueued.extend(batch)
    assert _subjects(enqueued) == ["n1", "n2", "n1", "n2"]

    raw = json.loads(
        (tmp_path / "maintenance" / "background_state.json").read_text(encoding="utf-8")
    )
    assert raw["review_history"]["n1"]["turns"] == 2
    assert raw["review_history"]["n1"]["state"] == "stalled"


# --- 12. WIP-first lane --------------------------------------------------------


def test_wip_in_progress_topic_prioritized_and_cooldown_exempt(monkeypatch, tmp_path) -> None:
    nodes = [
        FakeNode(
            "wip-1",
            [1.0, 0.0],
            workspace_id="demo",
            graph_space="curated_kg",
            curation_state="in_progress",
            updated_at_ms=10,
        ),
        FakeNode(
            "fresh",
            [0.0, 1.0],
            workspace_id="demo",
            graph_space="curated_kg",
            updated_at_ms=99,
        ),
        FakeNode(
            "done-1",
            [1.0, 1.0],
            workspace_id="demo",
            graph_space="curated_kg",
            curation_state="blocked",
            updated_at_ms=100,
        ),
    ]
    _daemon, enqueued = _run_cycle(monkeypatch, tmp_path, nodes)
    assert len(enqueued) == 1
    payload = enqueued[0]["payload"]
    assert payload["subject_id"] == "wip-1"
    assert any(
        item["candidate_id"] == "wip-1" and item["reason"] == "wip_continuation"
        for item in payload["candidates"]
    )
    assert "done-1" not in {item["candidate_id"] for item in payload["candidates"]}


# --- 13. numeric recency sort --------------------------------------------------


def test_numeric_updated_at_sort_beats_lexicographic(monkeypatch, tmp_path) -> None:
    nodes = [
        FakeNode("big", [1.0, 0.0], workspace_id="demo", graph_space="curated_kg", updated_at_ms=1000),
        FakeNode("small", [0.0, 1.0], workspace_id="demo", graph_space="curated_kg", updated_at_ms="999"),
    ]
    _daemon, enqueued = _run_cycle(monkeypatch, tmp_path, nodes)
    assert enqueued[0]["payload"]["subject_id"] == "big"


# --- 14. bootstrap lane ---------------------------------------------------------


def test_bootstrap_lane_when_no_embeddings(monkeypatch, tmp_path) -> None:
    nodes = [
        FakeNode("older", None, workspace_id="demo", graph_space="curated_kg", updated_at_ms=50),
        FakeNode("newer", None, workspace_id="demo", graph_space="curated_kg", updated_at_ms=80),
    ]
    state = MaintenanceControlState(
        background_enabled=True,
        background_recent_interest_count=0,
        background_exploration_count=0,
        background_wip_count=0,
    )
    _daemon, enqueued = _run_cycle(monkeypatch, tmp_path, nodes, state=state)
    assert len(enqueued) == 1
    payload = enqueued[0]["payload"]
    assert payload["subject_id"] == "newer"
    assert any(item["reason"] == "bootstrap" for item in payload["candidates"])


# --- 15. grounded tiebreak ------------------------------------------------------


def test_grounded_tiebreak_prefers_grounded_subject(monkeypatch, tmp_path) -> None:
    nodes = [
        FakeNode(
            "grounded",
            [1.0, 0.0],
            workspace_id="demo",
            graph_space="curated_kg",
            source_document_id="doc-1",
            updated_at_ms=20,
        ),
        FakeNode(
            "ungrounded",
            [0.0, 1.0],
            workspace_id="demo",
            graph_space="curated_kg",
            updated_at_ms=30,
        ),
    ]
    _daemon, enqueued = _run_cycle(monkeypatch, tmp_path, nodes)
    assert enqueued[0]["payload"]["subject_id"] == "grounded"


# --- 16. CLI wiring ---------------------------------------------------------------


def test_maintenance_control_cli_forwards_lane_knobs(monkeypatch) -> None:
    captured: dict[str, object] = {}

    def fake_send(data_dir, **command):
        captured.clear()
        captured.update(command)
        return {"ok": True}

    monkeypatch.setattr(control_module, "send_control_command", fake_send)
    parser = build_argument_parser({})
    args = parser.parse_args(
        [
            "daemon",
            "maintenance-control",
            "--background-recent-interest-count",
            "3",
            "--background-exploration-count",
            "0",
            "--background-wip-count",
            "2",
            "--background-topic-max-turns",
            "4",
            "--background-neighbor-count",
            "5",
            "--background-review-cooldown-hours",
            "12",
            "--background-interest-half-life-hours",
            "48",
            "--background-probe-mode",
            "centroid_jitter",
        ]
    )
    server_commands.maintenance_control(args)
    assert captured["background_recent_interest_count"] == 3
    assert captured["background_exploration_count"] == 0
    assert captured["background_wip_count"] == 2
    assert captured["background_topic_max_turns"] == 4
    assert captured["background_neighbor_count"] == 5
    assert captured["background_review_cooldown_hours"] == 12
    assert captured["background_interest_half_life_hours"] == 48
    assert captured["background_probe_mode"] == "centroid_jitter"
