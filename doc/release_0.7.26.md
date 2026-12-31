# LLM-Wiki 0.7.26

## Release Status

- Release tag: `v0.7.26`
- Version: `0.7.26`
- Release type: patch
- Kogwistar floor: `0.8.12`
- KG Doc Parser range: `0.2.31` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Changes since 0.7.25

### Namespace isolation audit and fix (recurring bug class)

Downstream reported that background maintenance selection returned rows from
outside the intended namespace. The root cause was two-fold, and the fix
lands in core `0.8.12` plus the endpoint-resolution follow-up (pinned
revision `2ccf48ba`, PR #108 head):

- **Core: Python-backend reads were not namespace-scoped.** The PostgreSQL
  and in-memory backends filter only by `ids`/`where`; the Rust path isolates
  via `graph_scope_pairs`, but `meta_store_implementation_mode()` defaults to
  `"python"`, so the live fallback returned workspace-global rows for a bare
  `get_nodes(limit=...)` under `scoped_namespace()`. `ReadSubsystem` now
  composes the namespace equality into every Python-backend fallback read.
- **Core: lane messaging resolved the wrong namespace.** `scoped_namespace()`
  rebinds subsystems to a proxy instead of mutating the engine, so
  `messaging/service.py` wrote `namespace="default"` while scoped readers
  looked for the real namespace. All seven resolution sites now go through
  `_lane_namespace()` (durable `storage_ns` claim → ambient scope via the new
  `effective_namespace()` → engine base).
- **Rust parity:** no Rust-side change is needed — the Rust path already
  isolates reads by namespace; this release fixes the Python fallback and the
  messaging resolution. `effective_namespace()` is a Python-side convenience
  with no Rust counterpart.
- **Core: cross-namespace endpoint resolution.** Strict namespace-scoped
  reads also hid endpoint ids that legitimately live in another declared
  graph space (curated grouping edges referencing source-space pages).
  `adjudicate.classify_endpoint_id` and `persist.assert_endpoints_exist`
  now confirm those ids at the unscoped id-keyed backend primitives
  (identical on Python and native backends); projection reads stay strictly
  isolated and unknown ids still fail closed. On the llm-wiki side,
  `apply_maintenance_patch` gained an `endpoint_namespaces` proof-only
  widening (workspace-scoped patches default to source/base_kg/curated),
  and `apply_document_edit` forwards the resolver's resolved namespaces.

### Scan qualification in llm-wiki reads

With the core fix, namespace isolation is guaranteed by the read path. The
remaining defect class was limit truncation: a bounded `limit` scan consumes
its budget on rows the caller's post-filter would discard, and the wanted
rows are never returned. Audited every `get_nodes`/`get_edges` scan that runs
under `_temporary_namespace` with a bounded limit:

- `WorkspaceNamespaces.scan_filter()` (new) returns the metadata filter that
  pins a scan to one graph space, reusing `GraphSpaceNamespace.metadata()` —
  the same builder the writers use, so filter and stamped metadata cannot
  drift apart.
- `daemons/maintenance_budget.py::_schedule_background_cycle` now passes
  `where=ns.scan_filter(GraphSpace.CURATED_KG)`. Behaviour-preserving: the
  admission rule already requires `workspace_id` and `graph_space`.
- `memory/service.py::_read_records` names `workspace_id` and `artifact_kind`
  in the read; the post-filter stays as a second gate.
- `maintenance/worker_orchestrator.py` names `workspace_id` in both the
  curated and source scans; the triage admission rule already required it.
- Deliberately left unqualified, with comments recording why: compaction
  detection (`maintenance_daemon.py`), endpoint-intersection edge scan
  (`worker_execution.py`), seeding import/export (`seeding/operations.py`),
  and workbench inspection sampling. Not every curated row carries
  `graph_space` (older writers stamped only `workspace_id`/`entity_type`), so
  narrowing those reads would silently drop rows they are meant to see;
  namespace isolation and limit truncation within a namespace are now the
  core read path's job.

## Regression tests

- `tests/unit/test_adaptive_maintenance.py`:
  `test_background_cycle_scan_is_qualified_before_limit_truncation` — 600
  filler rows precede the 3 curated rows, so an unqualified scan truncates
  before reaching them.
- Core `0.8.12` carries the matching regressions:
  `tests/core/test_namespace_scoped_reads.py` (12 tests) and two
  `tests/core/test_lane_messaging.py` tests (ambient-scope write, durable
  `storage_ns` override).

## Verification

- `python scripts/verify_release_version.py --tag v0.7.26` — tag matches the
  `pyproject.toml` version.
- Full CI batch (`-m "ci and not ci_full and not slow and not manual and not
  llm_real and not longrun and not requires_ollama and not requires_chroma"`):
  1491 passed, 7 skipped; the single failure (`test_report_cli_can_dump_raw_
  kogwistar_payload`) was a stale `namespaces=` argument left in
  `workbench/inspection.py` during the audit and was removed — the file
  re-runs 19/19 green.
- Targeted batch (adaptive maintenance, compaction daemon flow, orchestrator,
  seed bundle, codex memory, workbench, namespaces): 50 passed.
- Core gate for the pinned revision: 36 passed on the new/changed core test
  files; full core batch shows zero regressions against the pre-existing
  baseline (see `kogwistar/docs/release_0.8.12.md`).
- `ruff check src tests scripts --select E4,E7,E9,F` — clean.

## Pin

- `KOGWISTAR_REVISION` updated to `2ccf48ba64e8a938953297ac16b1411dbe0bda4a`
  (core `0.8.12` + cross-namespace endpoint resolution, PR #108 head) in all
  nine workflows that carry it, plus
  `CORE_REVISION` in `tests/integration/test_rmp_ci_contract.py` and
  `doc/pypy_3_12_compatibility_matrix.md`.
