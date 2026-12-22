# LLM-Wiki 0.7.8

## Release Status

- Release tag: `v0.7.8`
- Version: `0.7.8`
- Release type: patch
- Kogwistar floor: `0.8.9`
- KG Doc Parser range: `0.2.30` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Changes since 0.7.7

### Provider-call pacing (#81)

- The durable `workflow_layered` parse path now honours
  `maintenance_call_interval_ms`; previously the throttle only applied to the
  cross-link/review branches, so parse-heavy maintenance could burst provider
  calls back-to-back.
- New `--ingest-call-interval-ms` knob (and
  `LLM_WIKI_INGEST_CALL_INTERVAL_MS` environment default) for `ingest`,
  `mcp`, `serve`, and `workbench`, spacing provider calls during ingest.
- Raised the KG Doc Parser floor to `0.2.30`, which carries the fail-closed
  pointer span repair (`ambiguous_exact` no longer silently mis-locates
  spans on multi-page documents).

### Live-adjustable knobs (#82)

- Fixed the maintenance control socket server silently dropping
  `maintenance_call_interval_ms` and `maintenance_job_cooldown_ms` from
  `llm-wiki daemon maintenance-control` requests; the durable file fallback
  already forwarded them, so Docker/Linux deployments could not change the
  call interval without restarting the container.
- New `poll_interval_seconds` and `background_interval_seconds` control
  fields (CLI: `--poll-interval-seconds`, `--background-interval-seconds`)
  applied by the daemon between polls, so the daemon cadence is also
  changeable without restart. Unset keeps the constructor values;
  non-positive values are rejected.
- New `IngestPipeline.set_ingest_call_interval_ms()` lets long-lived
  processes raise, lower, or disable ingest pacing without rebuilding the
  pipeline. An explicitly injected `provider_call_gate` keeps precedence.
  Server processes have no external control channel yet, so changing the
  ingest interval inside a running `mcp`/`serve` process still requires a
  restart until such a channel exists.
- Frozen batch: `tests/unit/test_live_runtime_knobs.py` (15 tests, red
  baseline before implementation).

## Verification

- `scripts/verify_release_version.py --tag v0.7.8` passes.
- Packaging and PyPy profile version-agreement tests pass locally.
- Hosted CI and Docker Hub publication run after the `v0.7.8` tag.
