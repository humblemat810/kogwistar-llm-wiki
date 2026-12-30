# LLM-Wiki 0.7.24

## Release Status

- Release tag: `v0.7.24`
- Version: `0.7.24`
- Release type: patch
- Kogwistar floor: `0.8.11`
- KG Doc Parser range: `0.2.31` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Changes since 0.7.23

### Maintenance-control socket hardening

- `MaintenanceControl.serve()` now binds the control socket under a short path
  (`tempfile.gettempdir()`) instead of `<data_dir>/maintenance/maintenance.sock`,
  avoiding `OSError: AF_UNIX path too long` (`sockaddr_un.sun_path` limit) on
  deep temp dirs that previously prevented the socket from ever appearing.
- `MaintenanceControl` no longer hangs when a rogue client connects and never
  sends/recv; the receive loop recovers and the server stays available for
  subsequent clients.
- Added regression coverage for the rogue-client and multi-rogue cases in
  `tests/unit/test_live_runtime_knobs.py`.

## Verification

- `python scripts/verify_release_version.py --tag v0.7.24` → tag matches `pyproject.toml` version
- `pytest tests/unit/test_packaging_dependencies.py::test_release_metadata_matches_current_wiki_version -p no:cacheprovider -q` → passes
- `pytest tests/unit/test_live_runtime_knobs.py -p no:cacheprovider -q` → passes
