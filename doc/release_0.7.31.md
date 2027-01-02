# LLM-Wiki 0.7.31

## Release Status

- Release tag: `v0.7.31`
- Version: `0.7.31`
- Release type: patch
- Kogwistar floor: `0.8.15`
- KG Doc Parser range: `0.2.34` to `<0.3`
- Obsidian Sink range: `0.2.10` to `<0.3`

## Changes since 0.7.30

### Turn-driven background curation lane strategy

The maintenance daemon now schedules background curation through explicit
lanes instead of a single mixed queue. Recent-interest and exploration lanes
each get their own candidate selection, a work-in-progress lane continues
topics that did not finish in one turn, and probe randomization supports
`gaussian`, `centroid_jitter`, `local_perturbation`, and `off` modes.

New hot-reloadable control knobs (all updatable through `control.json` or
`MaintenanceControl.update()` without restart):

- `background_wip_count` (0-10, default 2)
- `background_topic_max_turns` (default 3)
- `background_neighbor_count` (default 4)
- `background_review_cooldown_hours` (default 24)
- `background_interest_half_life_hours` (default 24)
- `background_probe_mode` (`gaussian`, `centroid_jitter`,
  `local_perturbation`, or `off`)

The CLI `daemon maintenance-control` subcommand exposes all six knobs plus
`--poll-interval-seconds` and `--background-interval-seconds`. A zero-lane
payload is rejected so a misconfigured update cannot silently disable
background curation entirely.

See PR #116 (`feat/background-curation-lanes`) for the full design and the
frozen test batch evidence.

## Verification

- Frozen version batch passes locally:
  `tests/unit/test_packaging_dependencies.py` and
  `tests/unit/test_pypy_profile.py`.
- Lane-strategy evidence: 17/17 applicable frozen cases in
  `tests/unit/test_background_curation_lanes.py` plus the pre-approved
  compaction contract case; regression batches 46 passed/3 skipped, 27
  passed, 172 passed/2 skipped, 5 passed; full `tests/unit` 1525 passed /
  13 skipped with one pre-existing `ci_full`-marked failure unrelated to
  this release.
- GitHub CI green on PR #116 (CI, PyPy 3.11 container smoke, PyPy 3.12 CI,
  slot and runtime benchmarks).
