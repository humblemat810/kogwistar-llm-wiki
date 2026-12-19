# LLM-Wiki 0.7.3

## Release Status

- Release tag: `v0.7.3`
- Version: `0.7.3`
- Release type: patch
- Kogwistar floor: `0.8.5`
- KG Doc Parser range: `0.2.25` to `<0.3`
- Obsidian Sink range: `0.2.6` to `<0.3`
- Daily full workflow: `.github/workflows/ci-full.yml`
- Real-provider policy: excluded through `llm_real`; fake-provider tests remain
  included

## Security fix: workspace ACL enforcement for maintenance worker

- `maintain` now enforces workspace membership at queue time in both the
  Python application layer and the Rust llm-wiki-port layer, matching the
  ACL checks already applied at the MCP dispatch layer.
- Direct gateway `maintain()` calls are now guarded by `authorize()` against
  `LLM_WIKI_WORKSPACE_ACL_JSON`, so a worker cannot queue maintenance jobs
  for workspaces the authenticated principal is not a member of.
- Rust `configured_workspace_acl()` is now public and read from
  `LLM_WIKI_WORKSPACE_ACL_JSON` instead of an empty ACL object, so workspace
  membership is actually enforced in the Rust MCP path.
- Rust `queue_maintenance()` accepts `identity` and `acl` parameters and
  returns `CliRuntimeError::Forbidden` when the principal lacks workspace
  write permission.
- Fail-open when no authenticated principal is present in the claims context.

## Source ownership guard (previously shipped)

- `_load_source_request_by_id` and `_source_documents` reject out-of-workspace
  source document IDs unconditionally, including when `workspace_id` is nested
  inside a JSON `metadata` field.
- Rust `belongs_to_workspace` (in `durable_stores` and `maintenance_state`)
  now rejects empty/absent workspace declarations instead of allowing them.

## Verification

- Python: 23/23 tests pass in `tests/unit/test_agent_capabilities.py`
  (including `test_maintain_rejects_source_document_id_owned_by_another_workspace`).
- Rust: `cargo check -p kogwistar-llm-wiki-port` clean with no warnings.

## Publication Artifacts

- PyPI source distribution and wheel for `kogwistar-llm-wiki==0.7.3`
- Docker Hub `kogwistar-llm-wiki:v0.7.3`, `v0.7`, and `latest`
- Docker Hub `kogwistar-llm-wiki:all-v0.7.3`, `all-v0.7`, and `all`
- GitHub release `v0.7.3` with this document and the changelog entry

The scheduled daily full workflow must be green before the `v0.7.3` tag is
published.
