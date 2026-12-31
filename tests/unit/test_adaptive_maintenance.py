from __future__ import annotations

import json
from contextlib import nullcontext
from types import SimpleNamespace

import kogwistar_llm_wiki.daemon as daemon_module
import kogwistar_llm_wiki.maintenance.worker_derived as worker_derived_module
import kogwistar_llm_wiki.worker as worker_module
from kogwistar_llm_wiki.daemon import MaintenanceDaemon
from kogwistar_llm_wiki.maintenance.worker_derived import DerivedMaintenanceWorkerMixin
from kogwistar_llm_wiki.maintenance.maintenance_control import MaintenanceControlState
from kogwistar_llm_wiki.maintenance.maintenance_strategies import (
    MaintenanceJobExecutionContext,
)
from kogwistar_llm_wiki.worker import MaintenanceWorker
from kogwistar_llm_wiki.daemons.maintenance_budget import _is_background_knowledge_candidate
from kogwistar_llm_wiki.configuration.workspace import GraphSpace


class FakeNode:
    def __init__(self, node_id: str, vector: list[float] | None, **metadata: object) -> None:
        self.id = node_id
        self.embedding = vector
        self.metadata = metadata

    def safe_get_id(self) -> str:
        return self.id


def test_request_payload_is_enriched_from_fake_graph(monkeypatch) -> None:
    seed = FakeNode("seed", [1.0, 0.0], workspace_id="demo")
    neighbor = FakeNode("neighbor", [0.0, 1.0], workspace_id="demo")
    semantic = FakeNode("semantic", [0.9, 0.1], workspace_id="demo")
    graph = SimpleNamespace(
        read=SimpleNamespace(
            get_nodes=lambda **_: [seed, neighbor, semantic],
            get_edges=lambda **_: [SimpleNamespace(
                source_ids=["seed"], target_ids=["neighbor"], metadata={"workspace_id": "demo"}
            )],
        )
    )
    worker = object.__new__(MaintenanceWorker)
    worker.engines = SimpleNamespace(kg=graph)
    worker._emit_trace = lambda *_args, **_kwargs: None
    monkeypatch.setattr(worker_module, "_temporary_namespace", lambda *_args: nullcontext())
    ctx = MaintenanceJobExecutionContext(
        workspace_id="demo",
        job=SimpleNamespace(job_id="job-1"),
        job_id="job-1",
        payload={"mode": "request", "seed_node_ids": ["seed"]},
        request_node=None,
        request_node_id="seed",
        lane_message_id="",
        maintenance_kind="document_propose_crosslinks",
    )

    worker._attach_request_selection(ctx)

    assert [item["candidate_id"] for item in ctx.payload["maintenance_candidates"]] == [
        "neighbor",
        "semantic",
    ]
    assert ctx.payload["selection_strategy"] == "connected_semantic_evidence_history"


def test_request_node_load_uses_explicit_id_column(monkeypatch) -> None:
    node = FakeNode("request-node", [1.0, 0.0], workspace_id="demo")
    foreign_node = FakeNode("request-node", [1.0, 0.0], workspace_id="other")
    calls: list[tuple[object, object]] = []

    class FakeRead:
        def get_nodes(self, ids=None, where=None):
            calls.append((ids, where))
            if ids == ["request-node"]:
                return [foreign_node, node]
            return []

    worker = object.__new__(DerivedMaintenanceWorkerMixin)
    worker.engines = SimpleNamespace(
        conversation=SimpleNamespace(read=SimpleNamespace(get_nodes=FakeRead().get_nodes))
    )
    monkeypatch.setattr(
        worker_derived_module,
        "_temporary_namespace",
        lambda *_args: nullcontext(),
    )

    assert worker._load_request_node("demo", "request-node") is node
    assert calls == [(["request-node"], None)]


def test_request_selection_does_not_truncate_global_projection(monkeypatch) -> None:
    global_nodes = [
        FakeNode(f"foreign-{index}", [1.0, 0.0], workspace_id="other")
        for index in range(250)
    ]
    seed = FakeNode("seed", [1.0, 0.0], workspace_id="demo")
    neighbor = FakeNode("neighbor", [0.0, 1.0], workspace_id="demo")
    workspace_nodes = [seed, neighbor]

    class FakeRead:
        def get_nodes(self, where=None, limit=None):
            rows = global_nodes + workspace_nodes
            if where:
                rows = [
                    node
                    for node in rows
                    if node.metadata.get("workspace_id") == where.get("workspace_id")
                ]
            return rows[: int(limit or 200)]

        def get_edges(self, where=None, limit=None):
            rows = [
                SimpleNamespace(
                    source_ids=["seed"],
                    target_ids=["neighbor"],
                    metadata={"workspace_id": "demo"},
                )
            ]
            if where:
                rows = [
                    edge
                    for edge in rows
                    if edge.metadata.get("workspace_id") == where.get("workspace_id")
                ]
            return rows[: int(limit or 400)]

    read = FakeRead()
    graph = SimpleNamespace(
        read=SimpleNamespace(
            get_nodes=read.get_nodes,
            get_edges=read.get_edges,
        )
    )
    worker = object.__new__(MaintenanceWorker)
    worker.engines = SimpleNamespace(kg=graph)
    worker._emit_trace = lambda *_args, **_kwargs: None
    monkeypatch.setattr(worker_module, "_temporary_namespace", lambda *_args: nullcontext())
    ctx = MaintenanceJobExecutionContext(
        workspace_id="demo",
        job=SimpleNamespace(job_id="job-1"),
        job_id="job-1",
        payload={"mode": "request", "seed_node_ids": ["seed"]},
        request_node=None,
        request_node_id="seed",
        lane_message_id="",
        maintenance_kind="document_propose_crosslinks",
    )

    worker._attach_request_selection(ctx)

    assert [item["candidate_id"] for item in ctx.payload["maintenance_candidates"]] == [
        "neighbor"
    ]


def test_request_selection_excludes_inaccessible_nodes_and_edges(monkeypatch) -> None:
    nodes = [
        FakeNode("seed", [1.0, 0.0], workspace_id="demo", security_scope="tenant-a"),
        FakeNode("allowed", [0.0, 1.0], workspace_id="demo", security_scope="tenant-a"),
        FakeNode("blocked", [0.0, 1.0], workspace_id="demo", security_scope="tenant-b"),
        FakeNode("foreign", [0.0, 1.0], workspace_id="other", security_scope="tenant-a"),
    ]
    graph = SimpleNamespace(
        read=SimpleNamespace(
            get_nodes=lambda **_: nodes,
            get_edges=lambda **_: [
                SimpleNamespace(source_ids=["seed"], target_ids=["allowed"], metadata={"workspace_id": "demo", "security_scope": "tenant-a"}),
                SimpleNamespace(source_ids=["seed"], target_ids=["blocked"], metadata={"workspace_id": "demo", "security_scope": "tenant-b"}),
            ],
        )
    )
    worker = object.__new__(MaintenanceWorker)
    worker.engines = SimpleNamespace(kg=graph)
    worker._emit_trace = lambda *_args, **_kwargs: None
    monkeypatch.setattr(worker_module, "_temporary_namespace", lambda *_args: nullcontext())
    monkeypatch.setattr("kogwistar.server.auth_middleware.get_security_scope", lambda: "tenant-a")
    ctx = MaintenanceJobExecutionContext(
        workspace_id="demo", job=SimpleNamespace(job_id="job-1"), job_id="job-1",
        payload={"mode": "request", "seed_node_ids": ["seed"]}, request_node=None,
        request_node_id="seed", lane_message_id="", maintenance_kind="document_propose_crosslinks",
    )

    worker._attach_request_selection(ctx)

    assert {item["candidate_id"] for item in ctx.payload["maintenance_candidates"]} == {"allowed"}


def test_background_cycle_enqueues_fake_payload_with_recent_and_probe_halves(monkeypatch) -> None:
    monkeypatch.setenv("LLM_WIKI_MAINTENANCE_BACKGROUND_OBSERVATION_TOKEN_BUDGET", "1800")
    monkeypatch.setenv("LLM_WIKI_MAINTENANCE_BACKGROUND_OBSERVATION_NEIGHBORHOOD_COUNT", "24")
    nodes = [
        FakeNode("recent", [1.0, 0.0], workspace_id="demo", graph_space="curated_kg", updated_at_ms=20),
        *[
            FakeNode(f"explore-{index}", [0.0, 1.0], workspace_id="demo", graph_space="curated_kg", updated_at_ms=10 - index)
            for index in range(7)
        ],
    ]
    enqueued: list[dict[str, object]] = []

    class FakeJobs:
        def list(self, **_kwargs):
            return []

        def enqueue(self, **kwargs):
            enqueued.append(kwargs)
            return str(kwargs["job_id"])

    graph = SimpleNamespace(read=SimpleNamespace(get_nodes=lambda **_: nodes))
    engines = SimpleNamespace(
        kg=graph,
        conversation=SimpleNamespace(jobs=FakeJobs()),
    )
    daemon = object.__new__(MaintenanceDaemon)
    daemon.engines = engines
    daemon.workspace_id = "demo"
    daemon.background_interval = 1.0
    daemon._last_background_cycle = 0.0
    daemon._cycle_number = 0
    daemon.control_state = MaintenanceControlState(background_enabled=True)
    daemon._worker = SimpleNamespace(_emit_trace=lambda *_args, **_kwargs: None)
    monkeypatch.setattr(daemon_module, "_temporary_namespace", lambda *_args: nullcontext())

    daemon._schedule_background_cycle(daemon.control_state)

    payload = enqueued[0]["payload"]
    assert payload["mode"] == "background"
    assert payload["maintenance_kind"] == "review_maintenance_subject"
    assert payload["observation_subject"]["subject_id"] == payload["subject_id"]
    assert payload["observation_token_budget"] == 1800
    assert payload["observation_neighborhood_count"] == 24
    assert enqueued[0]["job_kind"] == "maintenance_job:review"
    assert payload["budgets"] == {"max_steps": 2, "max_llm_calls": 2}
    assert payload["embedding_exploration"]["strategy"] == "embedding_probe"
    assert payload["embedding_exploration"]["probe_seed"]
    assert any(item["reason"] == "recent_interest" for item in payload["candidates"])
    assert any(item["reason"] == "semantic_similar" for item in payload["candidates"])


def test_background_cycle_excludes_unscoped_and_operational_entities(monkeypatch) -> None:
    nodes = [
        FakeNode("knowledge", [1.0, 0.0], workspace_id="demo", graph_space="curated_kg", entity_type="concept"),
        FakeNode("unscoped", [0.0, 1.0], entity_type="concept"),
        FakeNode("foreign", [0.0, 1.0], workspace_id="other", entity_type="concept"),
        FakeNode(
            "service_health_evt:daemon:1",
            [0.0, 1.0],
            workspace_id="demo",
            graph_space="curated_kg",
            entity_type="service_health_event",
        ),
        FakeNode(
            "wf_run|run|abc",
            [0.0, 1.0],
            workspace_id="demo",
            graph_space="curated_kg",
            entity_type="workflow_run",
        ),
        FakeNode(
            "step-exec",
            [0.0, 1.0],
            workspace_id="demo",
            graph_space="curated_kg",
            entity_type="workflow_step_exec",
        ),
    ]
    enqueued: list[dict[str, object]] = []

    class FakeJobs:
        def list(self, **_kwargs):
            return []

        def enqueue(self, **kwargs):
            enqueued.append(kwargs)
            return str(kwargs["job_id"])

    daemon = object.__new__(MaintenanceDaemon)
    daemon.engines = SimpleNamespace(
        kg=SimpleNamespace(read=SimpleNamespace(get_nodes=lambda **_: nodes)),
        conversation=SimpleNamespace(jobs=FakeJobs()),
    )
    daemon.workspace_id = "demo"
    daemon.background_interval = 1.0
    daemon._last_background_cycle_at_ms = 0
    daemon._cycle_number = 0
    daemon._recent_background_ids = set()
    daemon._worker = SimpleNamespace(_emit_trace=lambda *_args, **_kwargs: None)
    monkeypatch.setattr(daemon_module, "_temporary_namespace", lambda *_args: nullcontext())

    daemon._schedule_background_cycle(MaintenanceControlState(background_enabled=True))

    assert len(enqueued) == 1
    payload = enqueued[0]["payload"]
    assert payload["subject_id"] == "knowledge"
    assert [item["candidate_id"] for item in payload["candidates"]] == ["knowledge"]


def _metadata_filter_matches(metadata: dict[str, object], where: object) -> bool:
    """Evaluate the flat/$and metadata grammar the graph reads accept."""
    if not where:
        return True
    clauses = where.get("$and") if isinstance(where, dict) else None
    if isinstance(clauses, list):
        return all(_metadata_filter_matches(metadata, clause) for clause in clauses)
    if not isinstance(where, dict):
        return False
    return all(metadata.get(key) == value for key, value in where.items())


def test_background_cycle_scan_is_qualified_before_limit_truncation(
    monkeypatch,
) -> None:
    """A global first-500 scan must not hide the curated candidates.

    The reported failure was a bare ``get_nodes(limit=500)`` inside a scoped
    namespace returning workspace-global rows, so every curated node sat past
    the truncation point and background curation selected nothing.
    """
    filler = [
        FakeNode(
            f"filler::{index}",
            [0.0, 1.0],
            workspace_id="demo",
            graph_space="source" if index % 2 else "base_kg",
            entity_type="concept",
        )
        for index in range(600)
    ]
    curated = [
        FakeNode(
            f"knowledge::{index}",
            [1.0, 0.0],
            workspace_id="demo",
            graph_space="curated_kg",
            entity_type="concept",
        )
        for index in range(3)
    ]
    global_rows = filler + curated
    observed_filters: list[object] = []

    def fake_get_nodes(**kwargs):
        observed_filters.append(kwargs.get("where"))
        where = kwargs.get("where")
        limit = kwargs.get("limit")
        rows = [
            row
            for row in global_rows
            if _metadata_filter_matches(dict(row.metadata), where)
        ]
        return rows[:limit] if limit is not None else rows

    enqueued: list[dict[str, object]] = []

    class FakeJobs:
        def list(self, **_kwargs):
            return []

        def enqueue(self, **kwargs):
            enqueued.append(kwargs)
            return str(kwargs["job_id"])

    daemon = object.__new__(MaintenanceDaemon)
    daemon.engines = SimpleNamespace(
        kg=SimpleNamespace(read=SimpleNamespace(get_nodes=fake_get_nodes)),
        conversation=SimpleNamespace(jobs=FakeJobs()),
    )
    daemon.workspace_id = "demo"
    daemon.background_interval = 1.0
    daemon._last_background_cycle_at_ms = 0
    daemon._cycle_number = 0
    daemon._recent_background_ids = set()
    daemon._worker = SimpleNamespace(_emit_trace=lambda *_args, **_kwargs: None)
    monkeypatch.setattr(daemon_module, "_temporary_namespace", lambda *_args: nullcontext())

    daemon._schedule_background_cycle(MaintenanceControlState(background_enabled=True))

    assert observed_filters, "the candidate read must carry an explicit scope filter"
    assert all(
        _metadata_filter_matches({"workspace_id": "demo", "graph_space": "curated_kg"}, clause)
        for clause in (observed_filters[0].get("$and") or [observed_filters[0]])
    ), observed_filters
    assert len(enqueued) == 1
    payload = enqueued[0]["payload"]
    assert {item["candidate_id"] for item in payload["candidates"]} == {
        "knowledge::0",
        "knowledge::1",
        "knowledge::2",
    }


def test_background_cycle_identity_and_exclusions_survive_restart(tmp_path, monkeypatch) -> None:
    nodes = [
        FakeNode("recent", [1.0, 0.0], workspace_id="demo", graph_space="curated_kg", updated_at_ms=20),
        *[
            FakeNode(f"explore-{index}", [0.0, 1.0], workspace_id="demo", graph_space="curated_kg", updated_at_ms=10 - index)
            for index in range(7)
        ],
    ]
    enqueued: list[dict[str, object]] = []

    class FakeJobs:
        def list(self, **_kwargs):
            return []

        def enqueue(self, **kwargs):
            enqueued.append(kwargs)
            return str(kwargs["job_id"])

    graph = SimpleNamespace(read=SimpleNamespace(get_nodes=lambda **_: nodes))
    engines = SimpleNamespace(
        kg=graph,
        conversation=SimpleNamespace(jobs=FakeJobs()),
    )
    monkeypatch.setattr(daemon_module, "_temporary_namespace", lambda *_args: nullcontext())

    def make_daemon() -> MaintenanceDaemon:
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
        return daemon

    first = make_daemon()
    first._schedule_background_cycle(MaintenanceControlState(background_enabled=True))
    second = make_daemon()
    second._last_background_cycle_at_ms = 0
    second._schedule_background_cycle(MaintenanceControlState(background_enabled=True))

    assert len(enqueued) == 2
    assert enqueued[0]["job_id"] != enqueued[1]["job_id"]
    assert enqueued[0]["payload"]["embedding_exploration"]["probe_seed"] != enqueued[1]["payload"]["embedding_exploration"]["probe_seed"]
    assert second._cycle_number == 2
    assert (tmp_path / "maintenance" / "background_state.json").exists()


def test_profile_usage_is_idempotent_after_daemon_restart(tmp_path) -> None:
    def make_daemon() -> MaintenanceDaemon:
        daemon = object.__new__(MaintenanceDaemon)
        daemon._budget_state_path = tmp_path / "maintenance" / "budget_state.json"
        daemon._budget_state = daemon._load_budget_state()
        daemon._recorded_usage_attempts = {
            str(item)
            for item in (daemon._budget_state.get("usage_attempt_ids") or [])
            if str(item).strip()
        }
        daemon.control = None
        daemon.control_state = MaintenanceControlState()
        return daemon

    first = make_daemon()
    first._record_profile_usage("attempt-1", {"tokens": 12, "input_tokens": 10, "output_tokens": 2})
    second = make_daemon()
    second._record_profile_usage("attempt-1", {"tokens": 12, "input_tokens": 10, "output_tokens": 2})

    state = json.loads((tmp_path / "maintenance" / "budget_state.json").read_text(encoding="utf-8"))
    assert state["spend"]["daily"]["tokens"] == 12
    assert state["usage_attempt_ids"] == ["attempt-1"]


def test_daemon_applies_selected_ladder_provider_without_global_chain(monkeypatch) -> None:
    calls: list[dict[str, object]] = []

    def fake_resolve(**kwargs):
        calls.append(kwargs)
        return SimpleNamespace(parser=SimpleNamespace(provider=kwargs["provider"]))

    daemon = object.__new__(MaintenanceDaemon)
    daemon._budget_state = {"ladder_spend": {"primary": {"daily": {"tokens": 100}}}}
    daemon._worker = SimpleNamespace(provider_settings=None)
    daemon.control_state = MaintenanceControlState(
        enabled=True,
        profile="high",
        profile_ladder=[
            {"name": "primary", "provider": "codex", "profile": "high", "budget": {"daily": {"tokens": 100}}},
            {"name": "fallback", "provider": "ollama", "profile": "balanced", "budget": {"daily": {"tokens": 2000}}},
        ],
        profile_ladder_configured=True,
    )
    monkeypatch.setattr(daemon_module, "resolve_maintenance_provider_settings", fake_resolve)

    decision = daemon._select_profile_level(daemon.control_state)

    assert decision.level is not None and decision.level.name == "fallback"
    assert calls == [{"provider": "ollama", "model": None, "include_provider_chain": False}]
    assert daemon._worker.provider_settings.parser.provider == "ollama"


def test_is_background_knowledge_candidate_filters_to_curated_kg_only() -> None:
    """Only curated_kg knowledge nodes pass; source fence nodes are excluded."""
    workspace_id = "demo"
    target = GraphSpace.CURATED_KG.value

    def make_node(node_id: str, **metadata: object) -> FakeNode:
        return FakeNode(node_id, [1.0, 0.0], workspace_id=workspace_id, **metadata)

    # Curated knowledge node - eligible
    curated = make_node("curated-topic", graph_space="curated_kg")
    assert _is_background_knowledge_candidate(curated, workspace_id, target) is True

    # Source-namespace fence node - excluded by graph_space
    source_node = make_node("source-readiness", graph_space="source", artifact_kind="source_readiness")
    assert _is_background_knowledge_candidate(source_node, workspace_id, target) is False

    # Curated_kg space but source fence artifact kind - excluded by artifact_kind
    fence_in_curated = make_node(
        "fence-in-curated", graph_space="curated_kg", artifact_kind="source_map_seed"
    )
    assert _is_background_knowledge_candidate(fence_in_curated, workspace_id, target) is False

    # Foreign workspace - excluded by workspace_id
    foreign = FakeNode("foreign-node", [1.0, 0.0], workspace_id="other", graph_space="curated_kg")
    assert _is_background_knowledge_candidate(foreign, workspace_id, target) is False

    # Missing graph_space metadata - excluded
    no_space = make_node("no-space")
    assert _is_background_knowledge_candidate(no_space, workspace_id, target) is False
