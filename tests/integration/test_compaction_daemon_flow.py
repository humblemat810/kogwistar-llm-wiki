"""End-to-end compaction flow: daemon detection/enqueue plus worker execution.

Frozen integration selector for the ``knowledge_compaction`` goal item:
``test_background_cycle_enqueues_and_runs_compaction``.
"""
from __future__ import annotations

from types import SimpleNamespace

from kogwistar.engine_core.models import Grounding, Node, Span

from kogwistar_llm_wiki.configuration.workspace import WorkspaceNamespaces
from kogwistar_llm_wiki.daemons.maintenance_daemon import MaintenanceDaemonRuntime
from kogwistar_llm_wiki.utils import _temporary_namespace
from kogwistar_llm_wiki.worker import MaintenanceWorker


def _seed_curated_nodes(engines, workspace_id: str, node_ids: tuple[str, ...]) -> None:
    ns = WorkspaceNamespaces(workspace_id)
    with _temporary_namespace(engines.kg, ns.curated_kg_space):
        for node_id in node_ids:
            engines.kg.write.add_node(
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
                    metadata={"workspace_id": workspace_id, "entity_type": "knowledge_node"},
                )
            )


def test_background_cycle_enqueues_and_runs_compaction(namespace_engines, tmp_path) -> None:
    workspace_id = "ws-compaction-it"
    ns = WorkspaceNamespaces(workspace_id)
    source_ids = (f"{workspace_id}:node:alpha", f"{workspace_id}:node:beta")
    _seed_curated_nodes(namespace_engines, workspace_id, source_ids)

    daemon = MaintenanceDaemonRuntime(
        namespace_engines,
        workspace_id,
        data_dir=tmp_path,
        provider_resolver=lambda: SimpleNamespace(
            parser=SimpleNamespace(provider="fake", model="fake-model")
        ),
    )
    daemon.control.update(compaction_enabled=True, actor="test")
    state = daemon.control.get()

    job_id = daemon._maybe_enqueue_compaction_cycle(state)
    assert job_id, "compaction cycle must enqueue a job when clusters are detected"

    jobs = namespace_engines.conversation.jobs
    queued = jobs.list(namespace=ns.maintenance_jobs, status="PENDING", limit=50)
    job = next((item for item in queued if str(item.job_id) == job_id), None)
    assert job is not None
    payload = dict(job.payload)
    assert payload["maintenance_kind"] == "knowledge_compaction"
    assert payload["mode"] == "background"
    assert payload["supersede_mode"] == "supersede"
    clusters = payload["compaction_clusters"]
    assert clusters, "detected clusters must ride along in the job payload"
    assert set(clusters[0]["node_ids"]) <= set(source_ids)

    evidence_seen: list[dict] = []

    def proposer(evidence, ctx):
        evidence_seen.append(evidence)
        cluster = evidence["cluster"]
        return {
            "label": "MagicCube overview",
            "summary": "Condensed overview of duplicate MagicCube concept nodes.",
            "node_ids": list(cluster["node_ids"]),
            "confidence": 0.9,
            "rationale": "Near-duplicate concept nodes describe the same entity.",
        }

    def critic(proposal, ctx):
        return {"approved": True, "reason": "verified duplicate concepts"}

    worker = MaintenanceWorker(
        namespace_engines,
        provider_settings=SimpleNamespace(
            parser=SimpleNamespace(provider="fake", model="fake-model")
        ),
        compaction_proposer=proposer,
        compaction_critic=critic,
    )
    worker.process_pending_jobs(workspace_id)

    assert evidence_seen, "the compaction proposer must be invoked for the queued cluster"
    assert evidence_seen[0]["cluster"]["node_ids"]

    with _temporary_namespace(namespace_engines.kg, ns.curated_kg_space):
        active = namespace_engines.kg.read.get_nodes(limit=200)
        summaries = [
            node
            for node in active
            if bool((node.metadata or {}).get("compaction_summary"))
        ]
        assert len(summaries) == 1
        summary = summaries[0]
        assert sorted(summary.metadata.get("compacted_from_node_ids") or []) == sorted(source_ids)

        tombstoned = namespace_engines.kg.read.get_nodes(
            ids=list(source_ids), resolve_mode="include_tombstones"
        )
        by_id = {str(node.safe_get_id()): node for node in tombstoned}
        for node_id in source_ids:
            metadata = dict(by_id[node_id].metadata or {})
            assert metadata.get("lifecycle_status") == "tombstoned"
            assert metadata.get("redirect_to_id") == str(summary.safe_get_id())
