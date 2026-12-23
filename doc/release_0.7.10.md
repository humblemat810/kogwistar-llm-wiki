# LLM-Wiki 0.7.10

## Release Status

- Release tag: `v0.7.10`
- Version: `0.7.10`
- Release type: patch
- Kogwistar floor: `0.8.9`
- KG Doc Parser range: `0.2.30` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Changes since 0.7.9

### Maintenance provider-call pacing enforcement (#86)

- Fixed the downstream regression where `--maintenance-call-interval-ms`
  still allowed sub-interval provider-call gaps (reported samples: 4.8s,
  12.3s, 14.7s against a 20s floor). The root cause was not concurrent
  in-flight calls bypassing the gate, but four compounding defects:
  - the cross-link gate call in `worker_execution.py` sat after a
    `raise TypeError` and never executed on the default `structured.invoke`
    paths;
  - the pacer timestamp was recorded only on success-adjacent branches, so
    failures skipped pacing entirely;
  - the maintenance job cooldown fired once per claim batch instead of
    between jobs in the batch;
  - the daemon CLI ignored `LLM_WIKI_MAINTENANCE_CALL_INTERVAL_MS` and
    `LLM_WIKI_MAINTENANCE_JOB_COOLDOWN_MS`, defaulting both flags to `0`
    for env-only daemon starts.
- The proposer and critic now wrap both the callback and the default
  `structured.invoke` paths in `try/finally`, so pacing fires on success
  and failure alike; duplicate pacing calls in the critic success branches
  were removed.
- `worker.py` enforces the job cooldown at the top of each job iteration
  (no sleep before the first job in a batch).
- `--maintenance-call-interval-ms` and `--maintenance-job-cooldown-ms`
  now default from the corresponding `LLM_WIKI_MAINTENANCE_*` environment
  variables, matching the existing `LLM_WIKI_INGEST_CALL_INTERVAL_MS`
  pattern. An explicit flag or a persisted non-zero control value still
  wins.
- Frozen regression batch:
  `tests/unit/test_provider_call_pacing.py` (7 new tests; red baseline
  before the fix reproduced the unpaced paths).

### Documented limitations (deliberate)

- Pacing is a completion-based minimum gap, not a strict start-to-start
  floor: two fast calls can still start less than the interval apart.
- The first provider call after worker start is exempt by design.
- A persisted `maintenance_call_interval_ms: 0` in
  `<data_dir>/maintenance/control.json` still overrides the environment
  default; operators restarting with a stale zeroed control file must
  remove or override it.

## Verification

- `scripts/verify_release_version.py --tag v0.7.10` passes.
- Packaging and PyPy profile version-agreement tests pass locally.
- Hosted CI and Docker Hub publication run after the `v0.7.10` tag.
