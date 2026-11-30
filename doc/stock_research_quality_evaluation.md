# Stock Research LLM-Wiki Evaluation

## Scope

This evaluation covers the `stock-research` workspace only. The deployment uses
the combined REST, Streamable MCP, and maintenance service with PostgreSQL/
pgvector and Grafana. No source-specific messaging service is part of this deployment.

The ingested topic is NVIDIA, AMD, AI infrastructure, machine learning,
accelerators, chips, and public-company finance. Source material is stored in
`data/stock_research_2026/` and is bound to immutable source revisions.

## Sources

- NVIDIA Q2 fiscal 2027 results:
  https://investor.nvidia.com/news/press-release-details/2026/NVIDIA-Announces-Financial-Results-for-Second-Quarter-Fiscal-2027/
- AMD Q2 2026 results:
  https://ir.amd.com/news-events/press-releases/detail/1295/amd-reports-second-quarter-2026-financial-results
- The source documents also record the related issuer SEC filing URLs.

## Runtime Evidence

- Codex bridge health: healthy, provider `codex`.
- Codex maintenance model: `gpt-5.6-luna`.
- The one-hour observation is recorded in
  `test-results/stock-research-codex-1h-observation.txt`.
- Observation window: 2026-09-27 12:31:19 through 13:31:46.
- Observed cycles: 40 background maintenance cycles, all completed with zero
  retries during the observation window.
- Graph growth during the observation: 565 to 1,055 nodes and 490 to 945
  edges.
- Subsequent live stock cycles 67 through 72 completed with zero retries.
- PostgreSQL usage events record 144 Codex/Luna events and 78 distinct Codex
  maintenance jobs in the stock workspace at evaluation time.

## Retrieval Checks

The REST lens returned HTTP 200 for the following queries:

- `NVIDIA AI chips`
- `NVIDIA revenue`
- `AMD Data Center`

Retrieved facts included NVIDIA Q2 revenue of $96.221 billion and Data Center
revenue of $89.0 billion, plus AMD Q2 revenue of $11.536 billion and Data
Center revenue of $6.7 billion. These values agree with the cited issuer
releases.

## Quality Assessment

### Passes

- Source revisions and local source digests are retained.
- PostgreSQL persistence survives service recreation through named volumes.
- Maintenance jobs are namespace-scoped and auditable.
- Codex provider attribution is present in usage events.
- Historical maintenance failures caused by the old suspended-runtime resume
  argument are no longer reproduced by the latest cycles.

### Limitations

- The extracted semantic nodes remain marked `machine_extracted` and
  `unverified`; this run must not be treated as a fully verified financial
  database or investment advice.
- The minimal stack intentionally omits vLLM. Its background embedding probe
  therefore uses the existing two-dimensional test embeddings, not a production
  semantic model. Maintenance execution is validated, but embedding-based
  exploration quality is provisional.
- The source bundle is a static issuer-results snapshot. It does not provide
  live prices, market candles, filings polling, or independent market-data
  corroboration.
- Twelve older failed jobs remain in the persisted history. They predate the
  runtime-resume fix; the latest cycles are successful and have zero retries.
- Grafana is close to its configured memory limit in the minimal local profile;
  a longer-running deployment should raise that limit or disable Grafana when
  it is not needed.

## Conclusion

The production-shaped PostgreSQL stack, Codex-backed maintenance path, durable
source storage, and basic topic retrieval are operationally successful. The
knowledge quality is suitable for a traceable research prototype, but not for
high-confidence financial decision support until semantic embeddings,
independent corroboration, freshness updates, and explicit verification
workflow are added.

## Latest Real-Memory Re-run

The stack was rechecked with the combined REST, MCP, maintenance, PostgreSQL,
and pgvector deployment while the host Codex bridge was listening. A real
structured request reached `gpt-5.6-luna` and reviewed the complete NVIDIA,
AMD, AI-chip, finance-rubric, and ARM corpus. The provider returned
`review_required`, preserving issuer facts while identifying missing market,
valuation, normalized-comparison, relationship, and freshness evidence.

That result was captured through the `memory_capture` MCP path as two durable
`finding` records, not merely as execution history:

- ARM watchlist review: memory ID
  `9082081c-01dc-5b13-b709-de7f1ad39db3`.
- Full-corpus review: memory ID
  `49f82090-4349-5640-a79a-b4d965dfcf8f`.

Both records have source-span evidence and persisted support edges. The live
workspace currently contains two `codex_memory` nodes, six evidence nodes, six
source revisions, one derived-knowledge node, and one promoted-knowledge node.

The background worker continued through at least 113 workflow runs and 655
persisted workflow-step records. This is meaningful durable execution history:
the records include repeated `distill`, `check_done`, sandbox-resume, and
checkpoint steps, with successful completion after bounded suspensions. The
current background profile deliberately has `call_budget=0` and
`call_used=0`, so these cycles are deterministic maintenance and must not be
described as autonomous Codex analysis. The real Codex analysis in this rerun
came through the host bridge, then was explicitly persisted as memory.

The `memory_review` REST verification call timed out repeatedly at 20 to 30
seconds even though direct PostgreSQL inspection confirmed the records. This
is a read-path performance or availability defect to investigate separately;
it does not invalidate the direct persistence evidence, but it means the
memory-review API is not currently a reliable operator verification surface.
