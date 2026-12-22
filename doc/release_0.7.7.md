# LLM-Wiki 0.7.7

## Release Status

- Release tag: `v0.7.7`
- Version: `0.7.7`
- Release type: patch
- Kogwistar floor: `0.8.9`
- KG Doc Parser range: `0.2.29` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Upstream Alignment

Adopt the tested upstream releases without changing LLM-Wiki product behavior.

### Changes since 0.7.6

- Raise the Kogwistar floor to `0.8.9`, which isolates persistent Chroma
  collection counts in a disposable subprocess so a corrupt vector segment
  can no longer abort engine startup with a native SIGSEGV; degraded
  collections are reported via `unavailable_collections` and an unknown
  `vector_count` instead of killing the process.
- Raise the KG Doc Parser floor to `0.2.29`, which pins `kogwistar==0.8.9`
  and carries the multi-page (form-feed) `page_index` offset-rebasing fixes.
- Update the workflow `KOGWISTAR_REVISION` and `KG_DOC_PARSER_REVISION`
  source pins used by CI and container publication to the released upstream
  revisions.
- Retain PyPy 3.11 and CPython 3.12-3.14 support.

## Verification

- `scripts/verify_release_version.py --tag v0.7.7` passes.
- Packaging and PyPy profile version-agreement tests pass locally.
- Hosted CI and Docker Hub publication run after the `v0.7.7` tag.
