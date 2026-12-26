# ADR: Ontology-Driven Document Edit for Page-Group Semantics

- Status: Proposed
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
