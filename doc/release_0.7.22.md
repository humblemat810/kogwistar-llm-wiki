# LLM-Wiki 0.7.22

## Release Status

- Release tag: `v0.7.22`
- Version: `0.7.22`
- Release type: patch
- Kogwistar floor: `0.8.11`
- KG Doc Parser range: `0.2.31` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Changes since 0.7.21

### Maintenance orchestrator triage: fixed re-enqueue collision

- Fix `UniqueViolation` (`index_jobs_pkey`) in `maintenance_orchestrator_triage`
  when a deterministic child job id collides with an existing terminal
  (`DONE`/`FAILED`) row on repeated triage cycles.
- Before enqueueing a child task, the orchestrator now detects whether the same
  deterministic `job_id` already exists in a terminal state; if so it skips it
  as `already_persisted` instead of re-enqueueing and hitting the primary key.
- The `job_id` computation moved before the `already_queued` check so it can be
  compared against terminal job ids first.
- Change is scoped to llm-wiki (`worker_orchestrator.py`); no change to the
  core Postgres metastore.
- Regression tests added in `tests/unit/test_maintenance_orchestrator.py`.

## Verification

- `pytest tests/unit/test_maintenance_orchestrator.py -p no:cacheprovider -q` → 11 passed
- `pytest tests/unit/test_packaging_dependencies.py -p no:cacheprovider -q` → version alignment test passes
- `python scripts/verify_release_version.py --tag v0.7.22` → tag matches `pyproject.toml` version
