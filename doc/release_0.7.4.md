# LLM-Wiki 0.7.4

## Release Status

- Release tag: `v0.7.4`
- Version: `0.7.4`
- Release type: patch
- Kogwistar floor: `0.8.6`
- KG Doc Parser range: `0.2.26` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Maintenance Worker Rate Limiting

Add optional rate limiting knobs for the maintenance distillation daemon to
prevent provider call bursts when processing large corpuses.

### New CLI arguments

- `--maintenance-call-interval-ms` - minimum gap between provider calls (ms);
  `0` disables (default)
- `--maintenance-job-cooldown-ms` - delay between jobs in a claim batch (ms);
  `0` disables (default)

### Changes

- `worker.py`: add `maintenance_call_interval_ms` and
  `maintenance_job_cooldown_ms` parameters to `MaintenanceWorker.__init__` with
  monotonic timing trackers.
- `worker_execution.py`: add `_enforce_provider_call_interval()` and enforce
  the gap after crosslink proposer and critic provider calls.
- `argument_parser.py`: expose both knobs on the maintenance daemon command.
- `policies/rules.py`: align `LlmWikiLifecyclePolicy` with the core
  `KnowledgeLifecyclePolicy` protocol (`requires_provenance` artifact stages
  and `replacement_ids`).
