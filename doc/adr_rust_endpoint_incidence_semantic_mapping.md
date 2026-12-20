# ADR: Python/Rust Semantic Mapping for graph_endpoint_incidence 
 
Analysis complete — semantic gaps identified between Python GraphQuery.endpoint_incidence() and Rust graph_endpoint_incidence_from_records() 
line2 
## Problem Statement 
The Gremlin/GraphQL semantic crosswalk requires Rust graph_endpoint_incidence_from_records() to be semantically equivalent to Python GraphQuery.endpoint_incidence() A prior implementation passed 8 unit tests against the golden fixture but a deeper semantic comparison reveals gaps in endpoint visibility Stage-1 row handling and data source modeling 
Python Implementation Behavior 
GraphQuery endpoint_incidence graph_query.py:908 builds where clauses from edge_id endpoint_type role doc_id calls _endpoint_rows(where) returns endpoint_id list 
_endpoint_rows graph_query.py:468 reads from backend edge_endpoints_get collection filters by where clauses adds Stage-1 rows returns _visible_endpoint_rows filters to visible edge_id only does not check endpoint visibility 
_visible_endpoint_rows graph_query.py:349 collects edge_ids from rows reads edges via _read_edges returns rows where edge_id is in visible non-tombstoned edge set does NOT check endpoint visibility only edge visibility matters 
_stage1_endpoint_rows graph_query.py:165 only active in two_stage persistence mode reads pending structural endpoint rows from Stage-1 projection adapter each row edge_id endpoint_id endpoint_type role doc_id relation 
Rust Implementation Behavior 
graph_endpoint_incidence_from_records graph_traversal.rs:314 builds visible_node_ids and visible_edge_ids from records excluding tombstoned finds edge by edge_id returns empty if not found or tombstoned parses edge document JSON extracts edge_doc_id filters by doc_id extracts source_ids target_ids source_edge_ids target_edge_ids filters by endpoint_type and role checks endpoint visibility returns deduplicated sorted string vector 
Semantic Gaps 
Gap 1 Endpoint visibility filtering Python only checks edge visibility tombstoned endpoint still returned if edge visible Rust checks both edge AND endpoint visibility tombstoned endpoint excluded Rust returns fewer results when endpoints are tombstoned but edge is not 
Gap 2 Stage-1 endpoint rows Python includes transient Stage-1 projection rows in two-stage mode Rust has no equivalent only reads from current edge document Rust misses endpoints that exist only in Stage-1 pending projections 
Gap 3 Data source model Python reads from pre-computed edge_endpoints backend collection endpoints may be added independently of edge document Rust computes endpoints from edge document source_ids target_ids source_edge_ids target_edge_ids divergence if edge_endpoints collection contains rows not in document 
Gap 4 relation field Python endpoint rows carry relation field endpoint_incidence does not filter by it Rust has no relation concept minor not a behavioral gap 
Recommendations 
1 Endpoint visibility decide if tombstoned endpoints should be filtered Python says no Rust says yes 
2 Stage-1 rows add Stage-1 row source to Rust if two-stage mode is used 
3 Data source consider pre-computed endpoint collection for Rust if edge_endpoints can diverge from document 
4 Parity test create Python test tests/unit/test_edge_endpoint_rows.py exercising GraphQuery.endpoint_incidence() against golden fixture matching Rust test coverage 
Files 
Python kogwistar/kogwistar/graph_query.py GraphQuery.endpoint_incidence() _endpoint_rows() _visible_endpoint_rows() _stage1_endpoint_rows() 
Rust kogwistar/rust/crates/kogwistar-store/src/sections/graph_traversal.rs graph_endpoint_incidence_from_records() 
Fixture kogwistar/contracts/golden/graph-directed-incidence-v1.json 
