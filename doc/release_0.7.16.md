# LLM-Wiki 0.7.16

## Release Status

- Release tag: `v0.7.16`
- Version: `0.7.16`
- Release type: minor
- Kogwistar floor: `0.8.11`
- KG Doc Parser range: `0.2.31` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Changes since 0.7.15

### Configurable and composable ontology package selection

- New `ontology/config.py` with `load_ontology_resolver` selection priority:
  explicit path, per-workspace `<data_dir>/ontology/<workspace>.json`,
  `LLM_WIKI_ONTOLOGY_PATHS` environment variable, then the bundled
  `page_document_assembler.json`.
- `compose_ontology_packages` performs a deterministic merge of multiple
  ontology packages with identical-duplicate dedupe, typed composition
  conflicts, per-member digest verification, and a fresh composed digest.
- Both MCP server constructors (`serve_combined`, `mcp`) wire
  `load_ontology_resolver(...)`; new `--ontology` flag on `mcp`/`serve`.
- Full Rust parity in `document_edit.rs` (`compose_packages`,
  `load_with_selection`) with byte-identical digest rendering; file/env
  sources are gated off for the wasm32 browser build.
- Defaults are fully backward compatible: with no configuration both
  languages load the bundled package exactly as before.

### End-user RBAC over workspace ACL namespaces

- The identity layer recognizes the `curator` role alongside `ro`, `rw`,
  `admin`, and `end_user`; write scope is granted to `rw`, `admin`, and
  `curator` in both the Python and Rust identity modules.
- Tool policy restricts `end_user` principals to the curated-read tool
  set, pins lens tools to `curated_kg`, and allows `personal_write` only
  into the personal namespace.
- New `security/namespace_acl.py` stamps workspace ACL group metadata on
  curated and source writes (fail closed for unknown namespaces); personal
  namespace writes stay private with an explicit owner.
- Durable authority claims preserve `groups` and `storage_ns` through
  maintenance patch application.
- The Rust port mirrors the Python tool policy (`tool_policy.rs`) and
  namespace ACL helper (`namespace_acl.rs`); MCP dispatch enforces the
  same gating order as Python: tool policy, lens pinning, then scope
  authorization.

## Verification

- `tests/unit/test_rbac_acl_layering.py` passes 26 cases;
  `tests/unit/test_identity_authorization.py` passes 12 cases;
  `tests/unit/test_ontology_config.py` passes 15 cases.
- Rust `rbac_acl_layering` integration tests pass 8 cases; `tool_policy`
  module tests pass 4 cases; `mcp_tool_contract_parity` passes 5 cases.
- `cargo clippy --workspace --all-targets --locked -- -D warnings` and
  `cargo fmt --all -- --check` are clean.
- GitHub CI is green on the release commit: Python lint, provider-free
  suites on CPython 3.12/3.13/3.14 and PyPy 3.11, MCP container smokes,
  PGlite browser proof, and the pinned PyPy 3.11 image build.
- `scripts/verify_release_version.py --tag v0.7.16` passes.
