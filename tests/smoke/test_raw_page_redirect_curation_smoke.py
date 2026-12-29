"""Smoke test for the raw-page redirect-curation tutorial pathway.

Each test doubles as a downstream reference call: it shows the minimal,
provider-free invocation sequence for one capability end to end. This smoke
mirrors ``doc/tutorial_raw_page_redirect_curation.md`` step for step:

1. Ingest a few pages, each page as its own raw source document, with
   ``promotion_mode="sync"`` so every raw page yields a curated
   ``promoted_knowledge`` node.
2. Enqueue one prepared ``knowledge_compaction`` job — the exact payload
   shape the maintenance daemon's detection pass produces — scoped to the
   two duplicate page captures.
3. Run the maintenance worker with fake prepared proposer/critic payloads
   (no LLM), so the compaction cycle is fully deterministic.
4. Assert the ending state: one curated summary knowledge node, the compacted
   page nodes tombstoned with ``redirect_to_id``, and the redirect passthrough
   (``resolve_mode="redirect"``) resolving the old page ids to the summary
   while ``active_only`` hides the tombstoned rows.
"""

from __future__ import annotations

import uuid

from kogwistar_llm_wiki.configuration.workspace import WorkspaceNamespaces
from kogwistar_llm_wiki.models import IngestPipelineRequest
from kogwistar_llm_wiki.utils import _temporary_namespace
from kogwistar_llm_wiki.worker import MaintenanceWorker

# Three raw pages: pages 1 and 2 are duplicate captures of the same content
# (two mirrors of one page), page 3 is unique. The duplicate pair is the
# compaction cluster; the unique page must survive curation untouched.
_RAW_PAGES: tuple[tuple[str, str], ...] = (
    (
        "MagicCube overview",
        "MagicCube overview\nMagicCube is the flagship solver module.",
    ),
    (
        "MagicCube overview",
        "MagicCube overview\nMagicCube is the flagship solver module.",
    ),
    ("Safety checklist", "Review the safety checklist first."),
)


def _ingest_raw_page(pipeline, workspace_id: str, index: int, raw_text: str) -> str:
    """Ingest one raw page as its own source document and return its curated node id."""
    request = IngestPipelineRequest(
        workspace_id=workspace_id,
        source_uri=f"file:///smoke/{workspace_id}/raw-page-{index + 1}.txt",
        title=f"Raw Page {index + 1}",
        raw_text=raw_text,
        source_format="text",
        parser_mode="heuristic",
        parser_lane="page_index",
        promotion_mode="sync",
    )
    artifacts = pipeline.run(request)
    assert artifacts.promoted_entity_id, "sync promotion must yield a curated node"
    return artifacts.promoted_entity_id


def test_raw_pages_promote_maintenance_worker_compacts_with_redirect_passthrough(
    pipeline,
) -> None:
    """Raw pages promote to curated knowledge; worker compaction redirects passthrough."""
    workspace_id = "smoke-redirect-curation"
    namespaces = WorkspaceNamespaces(workspace_id)

    # 1. Ingest a few pages, each page as its own raw document (sync promotion).
    promoted_ids = tuple(
        _ingest_raw_page(pipeline, workspace_id, index, raw_text)
        for index, (_title, raw_text) in enumerate(_RAW_PAGES)
    )
    assert len(set(promoted_ids)) == 3

    with _temporary_namespace(pipeline.engines.kg, namespaces.curated_kg_space):
        promoted_nodes = pipeline.engines.kg.read.get_nodes(ids=list(promoted_ids))
    assert {str(node.id) for node in promoted_nodes} == set(promoted_ids)
    assert all(
        (node.metadata or {}).get("artifact_kind") == "promoted_knowledge"
        for node in promoted_nodes
    )

    # 2. Enqueue one prepared compaction job — the daemon payload shape — over
    #    the duplicate page captures only.
    duplicate_pair = [promoted_ids[0], promoted_ids[1]]
    job_id = str(uuid.uuid4())
    payload: dict[str, object] = {
        "workspace_id": workspace_id,
        "maintenance_kind": "knowledge_compaction",
        "mode": "background",
        "maintenance_origin": "background",
        "supersede_mode": "supersede",
        "compaction_clusters": [
            {
                "node_ids": duplicate_pair,
                "score": 1.0,
                "reason": "prepared tutorial payload: duplicate page captures",
            }
        ],
        "budgets": {"max_llm_calls": 2},
    }
    pipeline.engines.conversation.jobs.enqueue(
        job_id=job_id,
        namespace=namespaces.maintenance_jobs,
        entity_kind="maintenance_job",
        entity_id=job_id,
        job_kind="maintenance_job:knowledge_compaction",
        payload=payload,
        max_retries=1,
    )

    # 3. Run the maintenance worker with fake prepared proposer/critic payloads.
    evidence_seen: list[dict] = []

    def proposer(evidence: dict, ctx: object) -> dict:
        evidence_seen.append(dict(evidence))
        cluster = evidence["cluster"]
        return {
            "label": "MagicCube overview",
            "summary": "Condensed overview of the duplicate MagicCube page captures.",
            "node_ids": list(cluster["node_ids"]),
            "confidence": 0.9,
            "rationale": "Both captures carry identical page content.",
        }

    def critic(proposal: dict, ctx: object) -> dict:
        return {"approved": True, "reason": "verified duplicate page captures"}

    worker = MaintenanceWorker(
        pipeline.engines,
        compaction_proposer=proposer,
        compaction_critic=critic,
    )
    worker.process_pending_jobs(workspace_id)

    # The prepared cluster drove exactly one proposer invocation.
    assert len(evidence_seen) == 1
    assert sorted(evidence_seen[0]["cluster"]["node_ids"]) == sorted(duplicate_pair)

    # 4. Ending state: one curated summary knowledge node; the compacted page
    #    nodes are tombstoned and passthrough via redirect; the unique page
    #    survives untouched.
    with _temporary_namespace(pipeline.engines.kg, namespaces.curated_kg_space):
        active = pipeline.engines.kg.read.get_nodes(limit=500)
        summaries = [
            node
            for node in active
            if bool((node.metadata or {}).get("compaction_summary"))
        ]
        assert len(summaries) == 1
        summary = summaries[0]
        summary_id = str(summary.safe_get_id())
        assert sorted(summary.metadata.get("compacted_from_node_ids") or []) == sorted(
            duplicate_pair
        )
        assert summary.summary

        historical = pipeline.engines.kg.read.get_nodes(
            ids=duplicate_pair, resolve_mode="include_tombstones"
        )
        by_id = {str(node.safe_get_id()): node for node in historical}
        for node_id in duplicate_pair:
            metadata = dict(by_id[node_id].metadata or {})
            assert metadata.get("lifecycle_status") == "tombstoned"
            assert metadata.get("redirect_to_id") == summary_id

        # Passthrough: the old page ids resolve to the curated summary under
        # resolve_mode="redirect", and active_only hides the tombstoned rows.
        resolved = pipeline.engines.kg.read.get_nodes(
            ids=[duplicate_pair[0]], resolve_mode="redirect"
        )
        assert [str(node.safe_get_id()) for node in resolved] == [summary_id]
        hidden = pipeline.engines.kg.read.get_nodes(ids=[duplicate_pair[0]])
        assert hidden == []

        # The unique page is untouched by curation.
        survivor = pipeline.engines.kg.read.get_nodes(ids=[promoted_ids[2]])
        assert len(survivor) == 1
        survivor_metadata = dict(survivor[0].metadata or {})
        assert survivor_metadata.get("lifecycle_status") != "tombstoned"
        assert not survivor_metadata.get("redirect_to_id")
