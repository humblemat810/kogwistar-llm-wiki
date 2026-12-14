# LLM-Wiki 0.7.2

## Release Status

- Release tag: `v0.7.2`
- Version: `0.7.2`
- Release type: patch
- Kogwistar floor: `0.8.5`
- KG Doc Parser range: `0.2.25` to `<0.3`
- Obsidian Sink range: `0.2.6` to `<0.3`
- Daily full workflow: `.github/workflows/ci-full.yml`
- Real-provider policy: excluded through `llm_real`; fake-provider tests remain
  included

## Container-backed CI

- Provision `pgvector/pgvector:pg17` as a real GitHub Actions service
  container.
- Enable the `vector` extension and execute a real vector-distance probe before
  the integration gates.
- Run the four Docker-marked MCP/container files as an explicit gate.
- Run the live PostgreSQL ACL/profile pgvector tests as a separate gate.
- Run the remaining deterministic suite while excluding only cases already
  executed explicitly, so each selected test runs exactly once.

## Regression corrections

- Keep opt-in long-run probes out of the daily deterministic full suite with the
  correct `longrun` marker.
- Use the durable `ws:<workspace>:conv:bg` lane-message namespace in daemon
  and recovery tests.
- Claim maintenance jobs through the production `jobs.claim` API so the worker
  receives the queued workspace payload.
- Give each PostgreSQL lane-message test a unique schema to prevent state from
  a previous test or local run from contaminating the result.
- Require Kogwistar 0.8.5 for the restored Python SQLite/PostgreSQL
  lane-message projection primitives.

## Verification

- Docker-backed integration gate: 24 passed.
- Live PostgreSQL/pgvector gate: 3 passed.
- PostgreSQL probe: extension `0.8.7`, vector distance `0.0`.
- Daemon, knowledge-derivation, and lane-message regression set: 11 passed.
- Core Python lane-message contract: 3/3 passed; broader Core lane-message
  suite: 42/42 passed.
- Core PostgreSQL Python/Rust lane-message oracle selectors passed in the Core
  release CI parity job.
- The published dependency chain resolves Kogwistar 0.8.5, KG Doc Parser
  0.2.25, and Obsidian Sink 0.2.6 without conflicting Core pins.

The scheduled daily full workflow must be green before the `v0.7.2` tag is
published.

## Publication Artifacts

- PyPI source distribution and wheel for `kogwistar-llm-wiki==0.7.2`
- Docker Hub `kogwistar-llm-wiki:v0.7.2`, `v0.7`, and `latest`
- Docker Hub `kogwistar-llm-wiki:all-v0.7.2`, `all-v0.7`, and `all`
- GitHub release `v0.7.2` with this document and the changelog entry
