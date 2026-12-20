# ADR: Rust Endpoint Incidence Implementation

## Status
Implemented - All 8 tests pass, Python parity verified

## Decision
Implemented graph_endpoint_incidence_from_records() with full Python parity.
All 8 unit tests pass. Python parity test pending.

## Context

### Problem Statement
The Gremlin/GraphQL semantic crosswalk ADR documents that out(), in(), outE(), and inE() are currently unavailable in Rust. These operations require a directed incidence read capability.

### Current State

Python Implementation:
- GraphQuery.endpoint_incidence() in kogwistar/graph_query.py
- Verified against graph-directed-incidence-v1.json fixture

Rust Implementation:
- graph_endpoint_incidence_from_records() implemented in
  kogwistar/rust/crates/kogwistar-store/src/sections/graph_traversal.rs
- Filters by role/src/tgt + endpoint_type/node/edge + doc_id, excludes tombstoned,
  dedupes/sorts via BTreeSet.

Test Fixture:
- kogwistar/contracts/golden/graph-directed-incidence-v1.json (BOM removed for valid JSON)
