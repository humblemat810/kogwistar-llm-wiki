# Raw Page MCP Curation Tutorial

This tutorial shows the supported provider-free path for injecting a
multi-page source and curating its pending source pages through MCP. It uses
the heuristic `page_index` parser, so no parser LLM is required.

## 1. Ingest Raw Pages

Split the source with form-feed (`\f`) characters. This example has three
pages:

```json
{
  "workspace_id": "ws-raw-pages",
  "source_uri": "https://example.invalid/ws-raw-pages/raw-pages.md",
  "title": "Raw Maintenance Pages",
  "raw_text": "Page one...\fPage two...\fPage three...",
  "source_format": "text",
  "operation_mode": "maintenance_first",
  "parser_mode": "heuristic",
  "parser_lane": "page_index",
  "promotion_mode": "pending"
}
```

Call the `ingest` MCP tool with this payload. The result should include
`status: "ingested"`, `operation_mode: "maintenance_first"`, and
`graph_status: "seeded"`. Record `source_document_id`.

The policy is durable: `heuristic`, `page_index`, and `pending` are written to
the source-revision artifact. The maintenance worker reads those fields before
building its parse request and does not replace them with daemon LLM settings.

## 2. Wait For Maintenance Parsing

Call the `source` MCP tool:

```json
{
  "workspace_id": "ws-raw-pages",
  "source_document_id": "<source_document_id>"
}
```

Repeat after running the maintenance worker. When the pending revision has
been parsed, one row in `readiness` has:

```json
{
  "metadata": {
    "readiness_stage": "parsed_graph_persisted"
  }
}
```

The revision document ID is in `metadata.revision_document_id`. The page nodes
are in the workspace source graph and can be located by the revision document
ID and `graph_space: "source"`.

## 3. Group The Pages

Use the `document_edit` MCP tool. This creates a curated
`document_group` node and one true N-ary `member_of_document` hyperedge
pointing from all page nodes to the group:

```json
{
  "workspace_id": "ws-raw-pages",
  "operation": "group_pages",
  "document_id": "<revision_document_id>",
  "page_node_ids": ["<page-1-node-id>", "<page-2-node-id>", "<page-3-node-id>"],
  "source_cluster_id": "cluster:ws-raw-pages",
  "page_number_map": {
    "<page-1-node-id>": 1,
    "<page-2-node-id>": 2,
    "<page-3-node-id>": 3
  }
}
```

`group_pages` can apply directly, so no separate maintenance worker step is
required. Cross-namespace endpoint resolution lets the curated group reference
pending source pages.

## 4. Add Page Order

Call `document_edit` again:

```json
{
  "workspace_id": "ws-raw-pages",
  "operation": "link_next_page",
  "document_id": "<revision_document_id>",
  "page_node_ids": ["<page-1-node-id>", "<page-2-node-id>", "<page-3-node-id>"],
  "page_number_map": {
    "<page-1-node-id>": 1,
    "<page-2-node-id>": 2,
    "<page-3-node-id>": 3
  }
}
```

This appends `next_page` edges in page-number order:

```text
page-1 -> page-2 -> page-3
```

## Expected Graph Shape

- Page nodes remain in the source namespace.
- The `document_group` node is written through the curated maintenance write
  path.
- One `member_of_document` edge has every page in `source_ids` and the group in
  `target_ids`.
- `hypergraph_search` can surface the N-ary membership as a hyperedge.
- `next_page` edges are binary, ordered, and point from one page node to the
  next.
- The raw source pages are not rewritten; only grouping and ordering links are
  added.

The smoke test for this complete path is
`tests/smoke/test_ontology_document_edit_smoke.py::test_raw_maintenance_first_mcp_ingest_then_document_edit_curates`.

## Related Tutorial

For the pathway where raw pages are synced into curated knowledge and a
maintenance worker compacts duplicate page knowledge with fake prepared
payloads, ending in a curated summary node reachable through redirect
passthrough, see
[tutorial_raw_page_redirect_curation.md](tutorial_raw_page_redirect_curation.md).
