# Release 0.7.4

## Maintenance Worker Rate Limiting

Add optional rate limiting knobs for the maintenance distillation daemon to prevent provider call bursts when processing large corpuses.

### New CLI arguments

- --maintenance-call-interval-ms — Minimum gap between provider calls (ms); 0 disables (default)
- --maintenance-job-cooldown-ms — Delay between jobs in a claim batch (ms); 0 disables (default)

### Changes

- worker.py: Added maintenance_call_interval_ms and maintenance_job_cooldown_ms parameters to MaintenanceWorker.__init__ with instance variable tracking for timing
- worker_execution.py: Added _enforce_provider_call_interval() helper and rate limiting enforcement after crosslink proposer and critic provider calls
- rgument_parser.py: Added CLI arguments for both rate limiting knobs

### Defaults

Both defaults are 0 (disabled), preserving existing behavior. Operators can enable pacing on large corpuses without changing defaults.
