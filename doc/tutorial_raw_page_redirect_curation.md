# Raw Page Redirect-Curation Tutorial

This tutorial is the self-contained, provider-free walkthrough for the full
pathway downstream users asked about:

1. Ingest a few pages, **each page as its own raw source document**.
2. Promote them into curated knowledge (`promotion_mode="sync"`).
3. Let a **maintenance worker** curate near-duplicate page knowledge using
   **fake prepared payloads** (no LLM required).
4. End with a **curated summary knowledge node**, where the compacted page
   nodes are tombstoned and remain reachable through **redirect passthrough**
   (`redirect_to_id`).

The executable reference for every step is the smoke test
`tests/smoke/test_raw_page_redirect_curation_smoke.py::test_raw_pages_promote_maintenance_worker_compacts_with_redirect_passthrough`,
which mirrors this document step for step. For the MCP-facing variant that
groups raw pages with `document_edit` instead, see
[tutorial_raw_page_mcp_curation.md](tutorial_raw_page_mcp_curation.md). For
tombstone/redirect read semantics, see
[update_delete_semantics.md](update_delete_semantics.md).

## 1. Ingest A Few Pages, Each Page As A Raw Document

Each page is ingested as its own source document on the heuristic `page_index`
lane. No parser LLM is involved. `promotion_mode="sync"` promotes each raw
page into the curated knowledge space during the same ingest transaction.

```python
from kogwistar_llm_wiki.models import IngestPipelineRequest

request = IngestPipelineRequest(
    workspace_id="ws-redirect-curation",
    source_uri="file:///pilot/raw-page-1.txt",
    title="Raw Page 1",
    raw_text="MagicCube overview\nMagicCube is the flagship solver module.",
    source_format="text",
    parser_mode="heuristic",
    parser_lane="page_index",
    promotion_mode="sync",
)
artifacts = pipeline.run(request)
promoted_id = artifacts.promoted_entity_id
```

Repeat for every page (this tutorial uses three: two duplicate captures of
one page from different mirrors, plus one unique page). Each run returns a
distinct `promoted_entity_id`; the curated node carries
`artifact_kind="promoted_knowledge"` under the workspace `curated_kg`
namespace:

```python
from kogwistar_llm_wiki.configuration.workspace import WorkspaceNamespaces
from kogwistar_llm_wiki.utils import _temporary_namespace

namespaces = WorkspaceNamespaces("ws-redirect-curation")
with _temporary_namespace(pipeline.engines.kg, namespaces.curated_kg_space):
    promoted = pipeline.engines.kg.read.get_nodes(ids=[promoted_id])
assert promoted[0].metadata["artifact_kind"] == "promoted_knowledge"
```

Ingest also enqueues the usual `distill` maintenance jobs; the worker run in
step 3 drains those alongside the compaction job.

## 2. Enqueue One Prepared Compaction Job

In production, the maintenance daemon detects near-duplicate curated clusters
and enqueues a `knowledge_compaction` job by itself (detection and enqueue are
covered by `tests/integration/test_compaction_daemon_flow.py`). For a
deterministic tutorial, enqueue the job directly with the exact payload shape
the daemon produces, scoped to the duplicate page captures:

```python
import uuid

job_id = str(uuid.uuid4())
payload = {
    "workspace_id": "ws-redirect-curation",
    "maintenance_kind": "knowledge_compaction",
    "mode": "background",
    "maintenance_origin": "background",
    "supersede_mode": "supersede",
    "compaction_clusters": [
        {
            "node_ids": [promoted_id_page_1, promoted_id_page_2],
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
```

The worker handler reads `compaction_clusters` and `supersede_mode` from the
payload; a cluster needs at least two node ids.

## 3. Run The Maintenance Worker With Fake Prepared Payloads

The proposer and critic are injected callbacks — the "fake prepared payload"
seam. In production these are structured LLM calls through the same handler;
here they are deterministic functions, so the cycle needs no provider and no
network:

```python
from kogwistar_llm_wiki.worker import MaintenanceWorker

def proposer(evidence, ctx):
    cluster = evidence["cluster"]
    return {
        "label": "MagicCube overview",
        "summary": "Condensed overview of the duplicate MagicCube page captures.",
        "node_ids": list(cluster["node_ids"]),
        "confidence": 0.9,
        "rationale": "Both captures carry identical page content.",
    }

def critic(proposal, ctx):
    return {"approved": True, "reason": "verified duplicate page captures"}

worker = MaintenanceWorker(
    pipeline.engines,
    compaction_proposer=proposer,
    compaction_critic=critic,
)
worker.process_pending_jobs("ws-redirect-curation")
```

A rejected critic never mutates the graph: the cycle reports `rejected` and
the source nodes stay active.

## 4. The Ending State: Curated Summary Plus Redirect Passthrough

After the worker run, read the curated namespace back:

```python
with _temporary_namespace(pipeline.engines.kg, namespaces.curated_kg_space):
    active = pipeline.engines.kg.read.get_nodes(limit=500)
    summary = next(
        node for node in active
        if (node.metadata or {}).get("compaction_summary")
    )
    summary_id = str(summary.safe_get_id())

    # The compacted page nodes are tombstoned and redirect to the summary.
    historical = pipeline.engines.kg.read.get_nodes(
        ids=[promoted_id_page_1, promoted_id_page_2],
        resolve_mode="include_tombstones",
    )
    for node in historical:
        assert node.metadata["lifecycle_status"] == "tombstoned"
        assert node.metadata["redirect_to_id"] == summary_id

    # Passthrough: the old page ids resolve to the curated summary.
    resolved = pipeline.engines.kg.read.get_nodes(
        ids=[promoted_id_page_1], resolve_mode="redirect"
    )
    assert [str(node.safe_get_id()) for node in resolved] == [summary_id]

    # Default active_only reads hide the tombstoned rows.
    assert pipeline.engines.kg.read.get_nodes(ids=[promoted_id_page_1]) == []
```

The summary node carries `compaction_summary=True`,
`compacted_from_node_ids` for lineage, and `compacted_into` lineage edges are
written before the tombstones. The unique page (outside the cluster) is not
touched by curation and stays active.

### Redirect Read Semantics

| `resolve_mode` | Tombstoned page id | Behavior |
|---|---|---|
| `active_only` (default) | hidden | Normal reads never surface superseded rows. |
| `redirect` | follows `redirect_to_id` | Passthrough: old ids resolve to the curated summary. |
| `include_tombstones` | returned as history | Audit/recovery reads see the tombstone and its redirect target. |

## Production Notes

- **Real LLM path**: drop the injected callbacks and the same handler builds
  the structured provider calls (`compaction_proposer`/`compaction_critic`
  are the only seam that changes). Provider pacing knobs
  (`maintenance_call_interval_ms`, `maintenance_job_cooldown_ms`) apply to
  these calls like every other maintenance provider invocation.
- **Detection-based enqueue**: the daemon's `compaction_enabled` control flag
  plus similarity detection replaces step 2's prepared payload; the worker
  side is identical.
- **Supersede modes**: `supersede` (default) tombstones sources with a
  redirect; `tombstone` tombstones without one. Both are append-only with
  lineage edges.

## Smoke Test

```text
tests/smoke/test_raw_page_redirect_curation_smoke.py::test_raw_pages_promote_maintenance_worker_compacts_with_redirect_passthrough
```
