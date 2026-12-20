# LLM-Wiki 0.7.5

## Release Status

- Release tag: `v0.7.5`
- Version: `0.7.5`
- Release type: patch
- Kogwistar floor: `0.8.6`
- KG Doc Parser range: `0.2.26` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Maintenance Throttle Runtime Control (Complete End-to-End)

Complete the end-to-end wiring of maintenance rate-limiting knobs so they can
be changed without restarting the container. The `serve` combined server
(REST + MCP + maintenance in one process) now exposes both throttle settings
and passes them through to the live worker.

### Changes since 0.7.4

- `cli/argument_parser.py`: add `--maintenance-call-interval-ms` and
  `--maintenance-job-cooldown-ms` flags to the `serve` command.
- `cli/server_commands.py`: pass throttle parameters from `serve` CLI through
  to `MaintenanceDaemon` in `serve_combined()`.
- `daemons/maintenance_daemon.py`: call `_apply_control_to_worker()` each poll
  cycle so runtime control updates (socket or `control.json`) are pushed onto
  the live worker immediately.
- `maintenance/maintenance_control.py`: env-var defaults for
  `LLM_WIKI_MAINTENANCE_CALL_INTERVAL_MS` and
  `LLM_WIKI_MAINTENANCE_JOB_COOLDOWN_MS`; `send_control_command()` accepts
  both throttle values for durable or socket-based runtime updates.
- `tests/unit/test_maintenance_rate_limit_control.py`: new unit tests covering
  throttle state transitions and runtime-control application.

### Runtime control (no container restart)

Both knobs can be changed while the daemon runs via the existing
`daemon maintenance-control` channel (Unix-socket when the daemon is up,
durable `control.json` fallback otherwise):

```bash
python -m kogwistar_llm_wifi daemon maintenance-control \
  --maintenance-call-interval-ms 250 \
  --maintenance-job-cooldown-ms 50
```

Or set at daemon startup:

```bash
python -m kogwistar_llm_wifi serve --workspace demo \
  --maintenance-call-interval-ms 250 \
  --maintenance-job-cooldown-ms 50
```

Environment defaults:

- `LLM_WIKI_MAINTENANCE_CALL_INTERVAL_MS`
- `LLM_WIKI_MAINTENANCE_JOB_COOLDOWN_MS`

Defaults are `0` (disabled) for backward compatibility.
