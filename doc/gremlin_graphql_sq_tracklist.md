# Gremlin/GraphQL Facade SQ Tracklist

Repo: C:\Users\chanh\Documents\kogwistar-llm-wiki
Branch: feat/gremlin-graphql-facade
Authority: Gremlin and GraphQL are query facades over the existing core delegation core (`GraphQuery` / `kogwistar-store`). No second graph store, no alternate identity model, no mutation protocol. ACL, provenance, lifecycle, and vector-search invariants are preserved.

Related ADRs:
- doc/adr_gremlin_graphql_query_facades.md
- doc/adr_gremlin_graphql_semantic_crosswalk.md
- doc/adr_rust_endpoint_incidence_implementation.md
- doc/adr_rust_endpoint_incidence_semantic_mapping.md

Golden fixture:
- kogwistar/contracts/golden/graph-directed-incidence-v1.json (sq01)

## Coarse worklist

| Slice | Scope | Status | Evidence |
|-------|-------|--------|----------|
| SQ-01 | Directed-incidence golden fixture | done | kogwistar/contracts/golden/graph-directed-incidence-v1.json |
| SQ-02 | Python `endpoint_incidence()` | done | tests/unit/test_edge_endpoint_rows.py (6/6) |
| SQ-03 | Rust `graph_endpoint_incidence_from_records()` | done | kogwistar/rust/crates/kogwistar-store/src/tests/graph_traversal.rs (8/8, vendored repo) |
| SQ-04 | Store adapters role filtering | done | client-side `matches()` in graph_query.py:_endpoint_rows_async |
| SQ-05 | ScopeAdapter (auth scope) | done | src/scope_adapter.py + tests/unit/test_scope_adapter.py (4/4) |
| SQ-06 | GraphQL schema adapter | done | src/graphql_schema.py + tests/unit/test_graphql_schema.py (3/3) |
| SQ-07 | Gremlin bounded subset parser/translator | done | src/gremlin_parser.py + tests/unit/test_gremlin_parser.py (20/20) |
| SQ-08 | Parity hardening | done | cross-facade golden tests, MCP/HTTP adapters planned, docs |

## Fine working tracklist

Each tasklet: ID | description | file(s) | test gate | status

### SQ-07 — Gremlin bounded subset (done)

- T07.1 | parse_gremlin() for g.V().out/in/both/outE/inE/bothE | src/gremlin_parser.py | tests/unit/test_gremlin_parser.py parsing selectors | done
- T07.2 | Fail-closed on repeat/until/times/drop/unknown | src/gremlin_parser.py | tests/unit/test_gremlin_parser.py | done
- T07.3 | GremlinExecutor against GraphQuery endpoint_incidence | src/gremlin_parser.py | tests/unit/test_gremlin_parser.py execution selectors | done
- T07.4 | Golden-fixture alignment (outE/inE/bothE/out/in/both) | tests/unit/test_gremlin_parser.py | 20/20 pass against graph-directed-incidence-v1.json | done

### SQ-08 — Parity hardening (in-progress)

- T08.1 | Cross-facade golden test: Gremlin vs GraphQL vs core on same fixture | tests/unit/test_gremlin_graphql_parity.py | new file; all three facades return equivalent results | done
- T08.2 | MCP/HTTP adapter exposing Gremlin bounded endpoint | src/mcp_gremlin_adapter.py (proposed) | adapter unit tests | planned
- T08.3 | Documentation with exact test selectors for SQ-07/SQ-08 | doc/gremlin_graphql_sq_tracklist.md | this file | done
- T08.4 | Commit SQ-08 slice; fmt/lint/test green | git | pytest SQ batch + existing batch green | planned

## Test commands

```powershell
# SQ-07 Gremlin parser
.venv-win\Scripts\python.exe -m pytest tests/unit/test_gremlin_parser.py -p no:cacheprovider -v
# SQ-02 endpoint incidence
.venv-win\Scripts\python.exe -m pytest tests/unit/test_edge_endpoint_rows.py -p no:cacheprovider -v
# SQ-05 ScopeAdapter
.venv-win\Scripts\python.exe -m pytest tests/unit/test_scope_adapter.py -p no:cacheprovider -v
# SQ-06 GraphQL schema
.venv-win\Scripts\python.exe -m pytest tests/unit/test_graphql_schema.py -p no:cacheprovider -v
# Rust (vendored kogwistar repo)
cd kogwistar\rust\crates\kogwistar-store
cargo test graph_endpoint_incidence
```

## Open questions

- Should SQ-08 MCP/HTTP adapter live in llm-wiki (product/workbench API) or core server?
- Should SQ-08 cross-facade parity include the Rust facade once it exists in vendored kogwistar?
