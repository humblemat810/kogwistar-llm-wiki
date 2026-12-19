# LLM-Wiki 0.7.3

## Release Status

- Release tag: `v0.7.3`
- Version: `0.7.3`
- Release type: patch
- Kogwistar floor: `0.8.6`
- KG Doc Parser range: `0.2.26` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Dependency Alignment

- Adopt the Kogwistar 0.8.6 ACL scope-matching fix for unset and exact
  workspace and graph-space values.

- Enforce workspace ACL for direct agent maintenance calls and the Rust MCP
  maintenance queue, including source-document ownership checks.
- Align downstream packages on the same published Core release:
  KG Doc Parser 0.2.26 and Obsidian Sink 0.2.7.
- Keep Python and Rust dependency surfaces explicit so resolvers cannot select
  an older Core pin from parser or sink metadata.

## Verification

- Kogwistar 0.8.6 is published to PyPI and its release workflow is green.
- Focused ACL coverage passed: 23 Python capability tests and 17 Rust
  maintenance/durable-store tests.
- Packaging dependency and release metadata tests pass.
- Parser and sink release metadata tests pass after their dependency bumps.

## Publication Artifacts

- PyPI source distribution and wheel for `kogwistar-llm-wiki==0.7.3`
- Docker Hub `kogwistar-llm-wiki:v0.7.3`, `v0.7`, and `latest`
- GitHub release `v0.7.3` with this document and the changelog entry
