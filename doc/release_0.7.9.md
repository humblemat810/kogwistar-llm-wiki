# LLM-Wiki 0.7.9

## Release Status

- Release tag: `v0.7.9`
- Version: `0.7.9`
- Release type: patch
- Kogwistar floor: `0.8.9`
- KG Doc Parser range: `0.2.30` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Changes since 0.7.8

### Layered parse throttle fix (#84)

- Fixed the downstream regression where every maintenance
  `workflow_layered` parse job failed with
  `TypeError: run_workflow_layered_parse() got an unexpected keyword
  argument 'provider_call_gate'` when a provider-call throttle was
  configured; the configured interval was silently dropped and the job
  errored instead of completing paced.
- The `longrun_parser_worker` facade now accepts and forwards the optional
  `provider_call_gate` to the gated `parsing.layered_workflow`
  implementation, keeping the `ingest_pipeline` monkeypatch seam intact.
  Callers that pass no gate see unchanged behavior (`None` means no
  pacing, as before); the longrun child path is unaffected.
- Frozen regression batch:
  `tests/unit/test_layered_parse_gate_forwarding.py` (4 tests, red
  baseline before the fix reproducing the reported `TypeError`).

## Verification

- `scripts/verify_release_version.py --tag v0.7.9` passes.
- Packaging and PyPy profile version-agreement tests pass locally.
- Hosted CI and Docker Hub publication run after the `v0.7.9` tag.
