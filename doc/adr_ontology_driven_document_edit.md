# ADR: Ontology-Driven Document Edit for Page-Group Semantics and Curated Topology

- Status: Accepted (Revision 1 implemented)
- Date: 2026-12-26
- Scope: kogwistar-llm-wiki product layer (llm-wiki app layer + ontology package)
- Related: doc/adr_curation_guideline_soft_prompt_layer.md, doc/adr_provenance_url_resolution.md, kogwistar/kogwistar/ontology/models.py
- Package: src/kogwistar_llm_wiki/ontology/ (vendorable; may be split into a separate repo later)

## Problem

Multi-page source documents ingested into kogwistar-llm-wiki today cannot be
semantically grouped as one versioned document via MCP. Each page becomes an
isolated source_document_id node with no relationship to its siblings in the
same document. Operators and agents cannot:

1. Annotate that page-groups belong to the same versioned document
2. Link pages sequentially (next-page relationship between source document nodes)
3. Query across all pages of a single logical document
4. Edit document-page membership without dropping into raw graph mutations

The root gaps:

| Gap | Symptom |
|-----|---------|
| `seed_source_map()` only supports a single span | Multi-page sources collapse into one span |
| `source_cluster_id` defaults to `None` | No way to cluster pages into one document |
| `page_number` hardcoded to `1` | All pages appear as page 1 |

Today, MCP offers only arbitrary graph editing (via `propose`/`confirm` on
raw nodes/edges). There is no scoped `document_edit` surface with ontology
validation, so any external agent could corrupt graph structure.

## Decision

Introduce an ontology-driven `document_edit` MCP tool that:

1. Resolves a workspace-specific ontology for document-page assembly
2. Validates proposed edits against the page-document-assembler ontology
3. Supports page-group operations: mark same-document, link next-page, split,
   and re-cluster page nodes
4. Preserves provenance, lifecycle, ACL, and transaction semantics

### Ontology package (vendorable)

`src/kogwistar_llm_wiki/ontology/page_document_assembler.json` defines the
page-document-assembler ontology: the allowed node shapes, edge shapes, and
validation rules for grouping source-document pages into one logical document.

The ontology lives inside llm-wiki today but is structured so it can be
vendored into a separate package in the future (no API breakage).

### Resolver

`src/kogwistar_llm_wiki/ontology/resolver.py` resolves the workspace ontology
and validates edit proposals before they reach the mutation path.

### MCP tool

`document_edit` is added to the MCP catalog behind `AgentToolCatalogMixin`.
It accepts `operation`, `workspace_id`, and ontology-scoped arguments
(document_id, page_node_ids, etc.) and returns validation results plus
proposed graph mutations ready for `propose`/`confirm`.

### Constraints

- No arbitrary graph editing — every edit must pass ontology validation
- Must pass provenance/lifecycle policy checks (span match, ACL, transaction)
- Backward compatible with existing ingest/maintain tools
- Page-group ontology is vendorable for future repo separation
- No changes to kogwistar core ontology contracts

## Data Model

### page_document_assembler.json

The ontology package declares:

- `OntologyClassDescriptor` for source_document nodes and document_group nodes
- `OntologyRelationDescriptor` for `next_page`, `member_of_document`, `derived_from` edges
- `OntologyEdgeShapeDescriptor` for valid endpoint role combinations
- Validation rules: same-document clustering requires shared `doc_id` and
  consistent `source_cluster_id`; next-page requires ordered page_number

### Resolver input/output

Input: workspace_id, operation, document_id, page_node_ids, source_cluster_id,
page_number mapping, target spans for provenance validation.

Output: validated edit proposal (graph mutations ready for propose/confirm)
or a validation error (ambiguous_exact, source_span_invalid, etc.).

## Rollout

1. Write ADR `doc/adr_ontology_driven_document_edit.md` (this document)
2. Create `src/kogwistar_llm_wiki/ontology/resolver.py` — workspace ontology
   resolution and edit validation
3. Create `src/kogwistar_llm_wiki/ontology/page_document_assembler.json` —
   page assembly ontology package
4. Add `document_edit` tool to MCP catalog in `tool_catalog.py`
5. Implement validation and execution in `AgentToolCatalogMixin`
6. Add tests (frozen batch)

Each step ships with its frozen test batch; steps are independently releasable.

## Test plan (frozen batch shape)

- No guideline/ontology present → `document_edit` rejects with
  `no_workspace_ontology` error
- Valid page-group proposal → returns validated mutations with
  `source_cluster_id` populated and `page_number` rebased
- Ambiguous span (short repeated excerpt across pages) →
  `ambiguous_exact` error, no mutation
- Next-page edge requires exact span match on both endpoints
- Backward compatibility: existing `ingest`/`maintain`/`propose`/`confirm`
  tools unaffected
- Ontology package self-verifies (content digest matches declared digest)

## What this is not

- Not a replacement for ingestion — ingest still creates source nodes; this
  edits the page-group relationship between existing nodes
- Not a validation authority over ingestion output — ingestion is unchanged
- Not an arbitrary graph editor — every edit is ontology-scoped
- Not a kogwistar core change — all changes are in llm-wiki app layer

## Revision 1 (2026-12-26): Curated Topology Extension with Grounded Spans

### Scope added

Revision 1 extends the page-group ontology so agents can add *analytic*
knowledge through the same scoped `document_edit` MCP surface:

- `assert_topic_link` — attach a `topic_node` to a source page via a
  grounded span citation (`cites_span`).
- `assert_contradiction` — an `analytic_claim` node asserting that two or
  more targets contradict each other (relation `contradicts`).
- `assert_supports` — an `analytic_claim` node asserting that one or more
  targets support a claim (relation `supports`).

New ontology classes: `topic_node`, `analytic_claim`. New relations:
`cites_span`, `contradicts`, `supports`, each with a corrected edge shape:

| Relation | Source role | Target roles |
|----------|-------------|--------------|
| `cites_span` | `topic_node` | `source_document` |
| `contradicts` | `analytic_claim` | `source_document`, `topic_node`, `analytic_claim` (≥2) |
| `supports` | `analytic_claim` | `source_document`, `topic_node`, `analytic_claim` (≥1) |

The ontology remains closed on metadata (fixed class/relation vocabulary)
but open on source/target node ids and description text, which is what makes
agent-authored analytic semantics (e.g. "node A contradicts node B")
expressible without opening arbitrary graph editing.

### Grounded span mechanism (borrowed design)

Citations are resolved with the same ladder the doc-parser uses for pointer
repair (borrowed from `kg-doc-parser` `resolve_pointer`), grounded in core's
`Span` semantics (`kogwistar/kogwistar/engine_core/span_models.py`:
`start_char >= 0`, `end_char >= 1` **exclusive**, excerpt must equal
`content[start_char:end_char]`):

1. **Authoritative** — offsets in bounds and slice matches the excerpt.
2. **Exact** — in-bounds offsets mismatch (stale offsets), but the excerpt
   occurs exactly once in the source content: offsets are repaired.
3. **Fuzzy** — no unique exact occurrence; core's
   `kogwistar.fuzzy_offsets.find_best_fuzzy_span` proposes a candidate with a
   whole-content candidate filter, threshold ladder
   `offset_repair_threshold` (≤8→95, ≤20→92, ≤60→88, ≤120→85, else 82).
   The repaired window is trimmed to the non-whitespace extent.

Fail-closed codes: `span_excerpt_required`, `span_doc_id_required`,
`span_ambiguous` (multiple exact occurrences — the short-repeated-excerpt
failure mode from the ingest bug report), `span_offsets_out_of_bounds`,
`span_not_resolvable`, `span_excerpt_mismatch:<node>`,
`span_source_text_missing:<node>`.

Resolved citations carry `pointer_scope="aggregate"` and a `repair_method`
of `authoritative` / `exact` / `fuzzy`. The aggregate/total split is borrowed
from kg-doc-parser `SemanticNode`: curated citations always reference the
aggregate (combined) document view, never a page-local total, so page-local
offsets are never re-exported (the original `ambiguous_exact` bug class).

### Deterministic validation

`validate_edit` (`src/kogwistar_llm_wiki/ontology/resolver.py`) gained
`cited_spans`, `source_texts`, `origin_starts`, `topic_node_id`,
`topic`, `claim_node_id`, `claim_type`, `description`, `confidence`, and
`evidence_node_ids` parameters. Topology validation is fail-closed with
deterministic codes, including
`topic_node_id_required_for_topic_link`,
`source_cluster_id_required_for_topic_link`,
`contradiction_requires_at_least_two_targets`,
`supports_requires_at_least_one_target`, and
`edge_shape_violation:<relation>:<side>` / `edge_shape_missing:<relation>`.

Legacy behavior is byte-stable: `topic_node_id` / `claim_node_id` only enter
the digest payload when set, so existing proposal digests are unchanged
(frozen by a cross-language constant test in both suites).

### Rust parity

`rust/crates/kogwistar-llm-wiki-port/src/document_edit.rs` mirrors the
Python resolver item-for-item (docstrings name the Python function/class
each Rust item follows): `CitedSpan`, `ResolvedSpan`,
`DocumentEditResolver`, `resolve_cited_span`, `compute_document_edit_digest`,
`DocumentEditProposal`, `DocumentEditStore`, and MCP dispatch in
`mcp_runtime.rs` (fail-closed `workspace_id_required` /
`no_workspace_ontology`; store written only on valid edits). The embedded
ontology JSON digest verification reproduces Python's
`json.dumps(payload, sort_keys=True)` byte-for-byte.

**Documented divergence:** the Rust fuzzy fallback scores candidates with a
Levenshtein-similarity scorer instead of rapidfuzz `partial_ratio`
(no Rust rapidfuzz dependency). The scan band, candidate filter, threshold
ladder, sort order, and dedupe mirror core's
`fuzzy_offsets.find_best_fuzzy_span`; only the similarity metric differs, so
fuzzy repair can accept/reject at the margin where scores sit exactly at a
threshold. Exact and authoritative ladders are identical across languages.

### Evidence (frozen batches)

- Python: `tests/unit/test_document_edit.py` (21) +
  `tests/unit/test_agent_capabilities.py` (24) — 45/45 pass.
- Rust: `cargo test -p kogwistar-llm-wiki-port --lib document_edit` — 14/14
  pass; full crate `--lib` — 293/293 pass.
- Cross-language digest constant frozen in both suites:
  `sha256:c4f8bdcbf83c74173190e566da08d0e2ae4f737d56ae58aff0a4e799262ec36f`.
