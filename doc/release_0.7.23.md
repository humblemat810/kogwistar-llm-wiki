# LLM-Wiki 0.7.23

## Release Status

- Release tag: `v0.7.23`
- Version: `0.7.23`
- Release type: patch
- Kogwistar floor: `0.8.11`
- KG Doc Parser range: `0.2.31` to `<0.3`
- Obsidian Sink range: `0.2.7` to `<0.3`

## Changes since 0.7.22

### Docker compose: provider-call pacing knobs and maintenance daemon exposure

- Expose `LLM_WIKI_INGEST_CALL_INTERVAL_MS`, `LLM_WIKI_MAINTENANCE_CALL_INTERVAL_MS`,
  `LLM_WIKI_MAINTENANCE_JOB_COOLDOWN_MS`, and `LLM_WIKI_MAINTENANCE_ORCHESTRATOR_ENABLED`
  across all compose files that run an app or maintenance service
  (`compose.yml`, `compose.combined.yml`, `compose.standard.yml`,
  `compose.memory-agent.generated.yml`, `compose.memory-agent.yml`,
  `compose.codex-memory.yml`) plus `.env.example`.
- Add a dedicated `maintenance` daemon service to `compose.yml` running
  `llm-wiki daemon maintenance` (restart `unless-stopped`).
- All knobs default to `0`/`false` (off), so existing deployments are unaffected.
- Every `compose*.yml` validated with `yaml.safe_load`.

## Verification

- `python scripts/verify_release_version.py --tag v0.7.23` → tag matches `pyproject.toml` version
- `pytest tests/unit/test_packaging_dependencies.py::test_release_metadata_matches_current_wiki_version -p no:cacheprovider -q` → passes
- All edited compose files parse cleanly
