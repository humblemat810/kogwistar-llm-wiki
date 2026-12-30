# Kogwistar LLM-Wiki

A **continuously-learning knowledge system** built on [Kogwistar](https://github.com/humblemat810/kogwistar).

Feed it documents. It extracts entities, promotes knowledge, distills wisdom, and projects an interlinked Obsidian vault — automatically, in the background.

Runtime is dual-language: the product layer is Python, with selected query, projection, memory, and WASM surfaces mirrored in Rust under `rust/crates/`. Graph reads are served through Python, Gremlin, and GraphQL facades; agent access is available via MCP, A2A, and OpenAI-compatible HTTP; the same core substrate also runs in-browser via WASM + PGlite.

```
raw sources → kg-doc-parser → conversation graph → promote → knowledge graph → Obsidian vault
                                                                               → wisdom engine
```

---

```mermaid
flowchart LR
    RAW[Raw source] --> PARSER[kg-doc-parser]
    PARSER --> CONV[Conversation graph]
    CONV --> REVIEW[Maintenance and review]
    REVIEW --> KG[Knowledge graph]
    KG --> WISDOM[Wisdom graph]
    KG --> OBS[Obsidian projection]
    KG -.-> QUERY[Query facades: Python / Gremlin / GraphQL]
    KG -.-> AGENT[Agent surfaces: MCP / A2A / HTTP]
    KG -.-> RUST[Rust port: query / projection / memory / WASM]
```

## What it is

Maintenance currently has two distinct outputs:
- `derived_knowledge` for cross-document label-merge synthesis, stored under a separate derived-KG namespace
- `execution_wisdom` for reusable lessons derived from workflow failures and repeated maintenance outcomes

### Maintenance modes

The optional `maintenance` service in `compose.memory-agent.yml` drains the
same durable queue as user-triggered maintenance. Request jobs retain their
original time, call, token, cost, step, and round budgets. They select direct
neighbors first, then embedding-similar and shared-evidence/history candidates;
selection reasons are recorded in job metadata and traces. Background cycles
are independent, disabled by default, and use a 50/50 recent-interest and
embedding-probe split. If embeddings are unavailable, only the exploration
half is degraded.

Start the service with the base file and memory overlay, then control the two
switches from inside the maintenance container. The command persists the
desired state and updates a running daemon immediately:

```powershell
docker exec llm-wiki-memory-maintenance-1 llm-wiki --data-dir /var/lib/llm-wiki daemon maintenance-control --request-enabled true --background-enabled false
```

### Optional Codex maintenance provider

The maintenance daemon keeps Ollama as its default. To use the host's already
signed-in Codex CLI with an availability-only fallback, start the bridge under
the signed-in user and set `KOGWISTAR_MAINTENANCE_PROVIDER_CHAIN=codex,ollama`:

```powershell
$env:LLM_WIKI_CODEX_BRIDGE_TOKEN = "choose-a-long-random-local-token"
python -m kogwistar_llm_wiki codex-bridge
```

In Docker, set the same token and the provider-chain variable in `.env`, then
restart only the maintenance service. Codex credentials stay on the host; the
bridge is not a REST or MCP login endpoint, and it rejects tools, filesystem
access, network access, recursive jobs, oversized context, and invalid output.

Run the host bridge from a normal host terminal or user service. If it is
launched by a restricted Codex sandbox, its child Codex CLI inherits that
sandbox's network policy and may be unable to reach the Codex service even
though the bridge `/healthz` endpoint is healthy. The bridge reports this as a
provider connectivity error instead of waiting for the full turn timeout; see
the troubleshooting steps in `doc/cli_reference.md`.

For a Compose-managed Codex worker, use the opt-in `compose.codex.yml` service
instead of the host bridge. It can run by itself, or be wired into the memory
stack with `compose.codex-memory.yml`. Set `KOGWISTAR_MAINTENANCE_PROVIDER_CHAIN=codex` (or
`codex,ollama`) and a local bearer token in `.env`, then build, authenticate,
and start it:

```powershell
.\scripts\start_codex_compose.ps1 -Mode standalone -Build -Login
```

For the full memory stack, use the guided launcher instead of assembling the
files manually:

```powershell
.\scripts\start_codex_compose.ps1 -Mode memory
```

Use `-Build` when the Codex image is not built locally. The standalone form is
`.\scripts\start_codex_compose.ps1 -Mode standalone`.
Add `-Login` for first-time device authentication. The launcher keeps the
generated CA path available to the login command.

Complete device-code login only once. The `codex_auth` volume persists the
session across normal `down`/`up` cycles; `down -v` removes it and requires
login again. The container has no host filesystem or Docker-socket access.
This mode is separate from the host bridge and is not needed for Ollama.

If the request fails with `UnknownIssuer`, Docker Desktop or a corporate proxy
is re-signing HTTPS traffic. Export a PEM CA bundle containing the normal Linux
roots plus that proxy root, set `LLM_WIKI_CODEX_CA_BUNDLE_FILE` to its host
path, and add `compose.codex-ca.yml` to the Compose files. Do not disable TLS
verification or put the certificate bundle in Git.

The bundle can be prepared automatically from the host trust store with
`scripts/setup_codex_ca.ps1 -StartCompose` on Windows or
`scripts/setup_codex_ca.sh --start-compose` on Linux. The helpers export public
root certificates only and fail if no usable host trust store is available.

For a guided terminal menu that explains and previews the final command before
execution, run `llm-wiki codex-compose`. Use `--execute` to run a selected mode
without an additional confirmation prompt.

The TUI can also configure the deployment without handling secrets. For an
interactive configuration of stack layout, embedding backend, maintenance
switches/profile, resource caps, and vLLM context limits, use:

```bash
llm-wiki codex-compose --configure --write-env --dry-run
```

Review the preview, then repeat with `--execute` to update only the allowlisted
non-secret settings in `.env` and start the selected stack. Existing passwords,
tokens, and unrelated variables are preserved. The equivalent non-interactive
form is `llm-wiki codex-compose --mode host-memory --stack combined
--embedding vllm --write-env --execute`.

On Linux, an optional LXC deployment uses the normal Docker Engine inside an
already-created LXC. Run `bash scripts/setup_lxc_docker.sh --check` first; use
`sudo bash scripts/setup_lxc_docker.sh --apply` only after enabling nesting and
cgroup support in the LXC host. The script does not create or reconfigure an
LXC and does not configure NVIDIA passthrough. The TUI can run the same
preflight with `--lxc`; `--lxc-apply` is an explicit Docker installation step.

The menu also includes the host-bridge mode. It starts only the host bridge and
does not start Docker; complete `codex login` on the host and start the normal
memory Compose stack separately with the host-bridge provider settings.
It also offers a combined host-bridge plus memory-stack mode, which starts the
bridge in the background and then starts Compose with the host-bridge settings.

Use `--runtime-only` for a temporary change. Disabling a mode retains queued
jobs; it does not cancel or rewrite workflow history. The control socket is
local to the container and is not exposed through REST or MCP.

Maintenance also has a durable profile switch. The master switch pauses only
profile-driven background work; explicit request maintenance remains controlled
by its independent switch. `budgeted` fails closed to `lite` until at least one
windowed cap is configured:

```powershell
docker exec llm-wiki-memory-maintenance-1 llm-wiki --data-dir /var/lib/llm-wiki daemon maintenance-control --enabled true --profile budgeted --budget-json '{"daily":{"output_tokens":20000}}'
docker exec llm-wiki-memory-maintenance-1 llm-wiki --data-dir /var/lib/llm-wiki daemon maintenance-control --enabled false
```

An optional profile ladder cascades by quota. The daemon checks levels in
order on every cycle, records spend per level, and returns to the first level
when its budget window resets:

```bash
export LLM_WIKI_MAINTENANCE_PROFILE_LADDER='[{"name":"codex-high","provider":"codex","profile":"high","budget":{"daily":{"tokens":20000}}},{"name":"ollama-balanced","provider":"ollama","profile":"balanced","budget":{"daily":{"tokens":50000}}},{"name":"ollama-lite","provider":"ollama","profile":"lite","budget":{}}]'
```

The ladder is disabled when unset and does not replace the existing provider
retry chain. Configure or clear it through the TUI, or locally with
`daemon maintenance-control --profile-ladder-json '[]'`; no REST or MCP route
can change this local control.
When a ladder level is selected, its provider and model are authoritative for
that maintenance job; the ordinary provider retry chain is not allowed to
override the selected level.

On Windows, where inline JSON quoting can be altered by the shell, put the
same array in a file and run `llm-wiki codex-compose --profile-ladder-file
profile-ladder.json --dry-run`.

The daemon reports requested/effective profile, cap/spend, deferral reason, and
poll interval in startup metadata. Empty queues back off automatically. For a
single-process deployment, use the checked-in combined overlay:
`docker compose -f compose.yml -f compose.combined.yml up -d --no-build`.
It runs `llm-wiki serve` and shares one engine bundle across REST, streamable
MCP, and maintenance. Set `LLM_WIKI_COMBINED_MEMORY_LIMIT` and
`LLM_WIKI_COMBINED_CPU_LIMIT` to constrain that process. The existing split
Compose deployment remains supported.

| Layer | Role |
|---|---|
| **conversation** | Working memory — parsed artifacts, candidate links, maintenance jobs |
| **knowledge graph** | Stabilized, promoted truth |
| **wisdom engine** | Reusable patterns derived from execution history |
| **Obsidian vault** | Human-facing projection (markdown + canvas) |

> It is **not** a chatbot, a note app, or a RAG wrapper.

---

## Installation

### Option A — Local development (recommended)

```bash
bash scripts/bootstrap-dev.sh
```

The script:
1. Clones `kogwistar`, `kogwistar-obsidian-sink`, `kg-doc-parser` from GitHub if not already present locally
2. Installs all three as **editable** from the local checkout
3. Installs this package last

After running, the venv always uses local editable sources — re-running is safe (existing checkouts are kept).

### Option B — GitHub-only (CI / no local edits needed)

For cross-repo architectural refactors, those sibling repos are intentionally
editable from the same project root. Use the documented repo boundaries to
decide where a concept belongs, but do not treat the sibling checkouts as
read-only while capability and policy are being moved to their proper homes.

```bash
pip install git+https://github.com/humblemat810/kogwistar.git
pip install git+https://github.com/humblemat810/kogwistar-obsidian-sink.git
pip install git+https://github.com/humblemat810/kg-doc-parser.git
pip install -e ".[dev]"
```

> `kogwistar` and `kogwistar-obsidian-sink` are **not on PyPI** — both options install them from source.

> **Windows**: Run the bootstrap from Git Bash or WSL.

---

## Quick demo

The default demo stays in one process on purpose. It uses the in-memory engine
bundle for the graph/job state, then writes the Obsidian vault to disk before
exiting.

That is the safest local quickstart because embedded local Chroma is
process-unsafe for a multi-process demo.

The demo also mirrors the parsed semantic tree into KG so the graph view shows
more than a single promoted node.

```bash
# 1. Bootstrap (first time only)
bash scripts/bootstrap-dev.sh

# 2. Create a small demo source
mkdir -p logs/llm_wiki_demo/vault
cat > logs/llm_wiki_demo/my_document.md <<'EOF'
# My Document

This is a starter document for the LLM-Wiki quickstart.

## Contacts
- Alice
- Bob
EOF

# 3. Run the one-process demo
llm-wiki demo --workspace demo --source logs/llm_wiki_demo/my_document.md --vault logs/llm_wiki_demo/vault --title "My Document" --source-format markdown --promotion-mode sync
```

Then open `logs/llm_wiki_demo/vault` in Obsidian.

For the agent gateway and optional OpenTelemetry contract, see
[`doc/adr_agent_gateway_and_otel.md`](doc/adr_agent_gateway_and_otel.md).
Agent protocol routes are opt-in with `LLM_WIKI_AGENT_API_ENABLED=true`; keep
them behind authentication when binding beyond localhost. Install optional
support with `pip install -e ".[agent,otel]"`.

To try the iterative layerwise parser path, add `--parser-lane workflow_layered`
to the same command and keep the same provider/model settings.

For isolated REST and MCP serving in containers, see
[`doc/docker_deployment.md`](doc/docker_deployment.md). The Compose stack runs
separate REST and MCP containers against Postgres/pgvector with persistent
named volumes and workspace isolation.
For prebuilt public images and the release workflow, see
[`doc/docker_hub_publishing.md`](doc/docker_hub_publishing.md).

### Use a published application image

The GitHub repository includes the Compose files, but it does not require a
local application build. For release `v0.5.5`, pull the published Torch-free
LLM-Wiki image and point both application services at it:

```bash
docker pull profchan/kogwistar-llm-wiki:v0.5.5
LLM_WIKI_IMAGE=profchan/kogwistar-llm-wiki:v0.5.5 \
  docker compose up -d
```

PowerShell:

```powershell
docker pull profchan/kogwistar-llm-wiki:v0.5.5
$env:LLM_WIKI_IMAGE = "profchan/kogwistar-llm-wiki:v0.5.5"
docker compose up -d
```

This uses the repository's Compose definition and pulls the application image
instead of running `docker compose up --build`. PostgreSQL/pgvector remains a
separate infrastructure image pulled by Compose. The optional multimodal
embedding image is also a separate image and is not included in this release;
see [`doc/docker_deployment.md`](doc/docker_deployment.md) for its deployment
overlays and tags.

Application release tags publish both the Torch-free
`profchan/kogwistar-llm-wiki:vX.Y.Z` image and its `all-vX.Y.Z` optional-adapter
variant. CPU and CUDA embedding images are published independently after
their own runtime checks; see
[`doc/docker_hub_publishing.md`](doc/docker_hub_publishing.md) for the exact
tag workflow and targets.

### Codex project memory

LLM-Wiki provides bounded, evidence-backed project memory through its existing
MCP gateway. Use one isolated workspace per project and run the helper to
validate the backend, create the app-owned project binding, and print safe
client instructions:

```bash
python -m kogwistar_llm_wiki \
  --data-dir ./data \
  --backend postgres \
  --dsn "$KOGWISTAR_POSTGRES_DSN" \
  codex-memory --workspace my-project --project-root .
```

Memory capture is disabled by default. Enable it explicitly with
`LLM_WIKI_CODEX_MEMORY_ENABLED=true`; `memory_recall` and `memory_review` stay
read-only. Records require bounded repository or source-span evidence, reject
secrets and host paths, and never retain raw transcripts. Canonical graph
changes still require the existing `propose` and `confirm` flow. See
[`integrations/codex_integration.md`](integrations/codex_integration.md) for
MCP setup and the complete safety contract.

If you use VS Code, the launch presets already read `.env` and only prompt for
the parser lane:
- `Demo: Ollama (gemma4:e2b)`
- `Demo: Azure OpenAI (GPT-4o)`
- `Demo: Azure OpenAI (GPT-4.1)`
- `Demo: Azure OpenAI (pick model)`

### Real provider settings

The repo keeps secrets in `.env`, and `.env.example` is only a placeholder template.
When you need a specific provider/model pair, set the parser and maintenance
variables explicitly.

Ollama example:

```bash
KOGWISTAR_PARSER_PROVIDER=ollama
KOGWISTAR_PARSER_MODEL=gemma4:e2b
KOGWISTAR_PARSER_BASE_URL=http://localhost:11434

KOGWISTAR_MAINTENANCE_PROVIDER=ollama
KOGWISTAR_MAINTENANCE_MODEL=gemma4:e2b
KOGWISTAR_MAINTENANCE_BASE_URL=http://localhost:11434
```

### Embedding settings

The llm-wiki engine builders use a small deterministic `tiny`-style embedder
when no embedding settings are present. This is intentional for demos and
tests. To use a real embedding model, configure the shared parser provider
factory with `KG_DOC_EMBED_*` settings before starting the app:

```bash
KG_DOC_EMBED_PROVIDER=ollama
KG_DOC_EMBED_MODEL=qwen3-embedding:0.6b
KG_DOC_EMBED_BASE_URL=http://localhost:11434
# Set this to the model's actual output dimension, especially for Postgres.
KG_DOC_EMBED_DIMENSION=1024
```

The same settings are honored by the in-memory, persistent, and Postgres
namespace builders. For application-owned deployments, prefer the
`KOGWISTAR_LLM_WIKI_EMBED_*` names; they override `KOGWISTAR_EMBED_*`, which in
turn overrides the parser compatibility names above. Code callers can instead
pass `embedding_config` or the explicit `embedding_provider`,
`embedding_model`, and `embedding_dimension` arguments. For every backend, a
real provider without a declared dimension is rejected before engine
initialization rather than silently creating an incompatible 2D vector index;
Postgres additionally uses the dimension for its typed vector columns. Changing the model or dimension for
an existing persistent store requires a separate store or an intentional
migration. Persistent stores bind the provider, model, endpoint identity,
dimension, and similarity metric in Kogwistar metadata. A changed profile is
rejected before writes; same dimensions do not make different models
compatible. Legacy populated Chroma stores without a binding fail closed and
require explicit operator verification/adoption or archive/replay into a new
store. See [Chroma and PostgreSQL embedding migrations](doc/postgres_embedding_migration.md).

Embedding settings may also be scoped to a graph space by inserting the space
name before `EMBED`, for example:

```bash
KOGWISTAR_LLM_WIKI_CONVERSATION_EMBED_PROVIDER=ollama
KOGWISTAR_LLM_WIKI_CONVERSATION_EMBED_MODEL=nomic-embed-text
KOGWISTAR_LLM_WIKI_KNOWLEDGE_EMBED_PROVIDER=ollama
KOGWISTAR_LLM_WIKI_KNOWLEDGE_EMBED_MODEL=qwen3-embedding:0.6b
KOGWISTAR_LLM_WIKI_KNOWLEDGE_EMBED_DIMENSION=1024
KOGWISTAR_LLM_WIKI_WORKFLOW_EMBED_PROVIDER=fake
```

The spaces are `conversation` (all foreground/background interaction history),
`workflow` (runtime and maintenance state), `knowledge` (durable KG), and
`wisdom`. An unset space inherits the global app setting.
`derived_knowledge` uses the knowledge embedder by design. The maintenance
worker's chat model is independently configured with `KOGWISTAR_MAINTENANCE_*`,
but its conversation replies still use the shared `conversation` embedding
space. A separate maintenance-self conversation embedder is not currently a
supported configuration; adding one would require a new physical graph space
and persistence contract.

Azure OpenAI example using GPT-4o:

```bash
KOGWISTAR_PARSER_PROVIDER=azure_openai
KOGWISTAR_PARSER_MODEL=gpt4o
KOGWISTAR_PARSER_BASE_URL=https://<your-resource>.openai.azure.com/
KOGWISTAR_PARSER_API_KEY_ENV=OPENAI_API_KEY_GPT4O

KOGWISTAR_MAINTENANCE_PROVIDER=azure_openai
KOGWISTAR_MAINTENANCE_MODEL=gpt4o
KOGWISTAR_MAINTENANCE_BASE_URL=https://<your-resource>.openai.azure.com/
KOGWISTAR_MAINTENANCE_API_KEY_ENV=OPENAI_API_KEY_GPT4O
```

Azure OpenAI example using GPT-4.1:

```bash
KOGWISTAR_PARSER_PROVIDER=azure_openai
KOGWISTAR_PARSER_MODEL=gpt41
KOGWISTAR_PARSER_BASE_URL=https://<your-resource>.openai.azure.com/
KOGWISTAR_PARSER_API_KEY_ENV=OPENAI_API_KEY_GPT4_1

KOGWISTAR_MAINTENANCE_PROVIDER=azure_openai
KOGWISTAR_MAINTENANCE_MODEL=gpt41
KOGWISTAR_MAINTENANCE_BASE_URL=https://<your-resource>.openai.azure.com/
KOGWISTAR_MAINTENANCE_API_KEY_ENV=OPENAI_API_KEY_GPT4_1
```

The provider alias `azure_openai` is normalized to the `azure` chat provider
used by `kg-doc-parser`, while the model field carries the Azure deployment
name. Regular OpenAI still uses the `openai` provider.

Optional slower equivalents:

- In-memory, one-process demo: this is the default quick demo.
- ChromaDB shared backend: use the persistent `ingest` + `daemon` flow against
  an explicit shared Chroma deployment.
- PostgreSQL/pgvector backend:
  `llm-wiki --data-dir logs/llm_wiki_data --backend postgres --dsn postgresql://user:pass@localhost:5432/db ingest --workspace demo --source logs/llm_wiki_demo/my_document.md --title "My Document" --source-format markdown --promotion-mode sync`
  and then run the same `daemon` commands with the same backend flags.
- Embedded local Chroma: not the default demo path, because multiple local
  processes sharing that path are not the safe story.

See [QUICKSTART.md](QUICKSTART.md) for the full step-by-step tutorial.

---

## CLI reference

```
llm-wiki demo --workspace <id> --source <path> --vault <path> [--title <text>] [--promotion-mode sync|pending]
llm-wiki [--backend chroma|postgres --dsn <postgres-dsn>] ingest --workspace <id> --source <path> [--title <text>] [--promotion-mode sync|pending]
llm-wiki [--backend chroma|postgres --dsn <postgres-dsn>] daemon projection  --workspace <id> --vault <path> [--interval <s>]
llm-wiki [--backend chroma|postgres --dsn <postgres-dsn>] daemon maintenance --workspace <id>                [--interval <s>] [--background-interval <s>]
llm-wiki [--data-dir <path>] daemon maintenance-control [--request-enabled true|false] [--background-enabled true|false]
```

Full reference: [doc/cli_reference.md](doc/cli_reference.md)

---

## Docs

### System Documentation

| Document | Purpose |
|---|---|
| [QUICKSTART.md](QUICKSTART.md) | Step-by-step tutorial |
| [doc/cli_reference.md](doc/cli_reference.md) | CLI cheatsheet |
| [doc/diagrams.md](doc/diagrams.md) | CLI spider map, pipeline, algorithm & data-flow diagrams |
| [doc/architecture.md](doc/architecture.md) | System design |
| [doc/core_workflows.md](doc/core_workflows.md) | Workflow graph designs |
| [doc/adr_conversation_two_stage_materialization.md](doc/adr_conversation_two_stage_materialization.md) | Optional two-stage conversation materialization, ownership boundaries, and benchmark contract |
| [doc/agent_gateway_quickstart.md](doc/agent_gateway_quickstart.md) | Agent integration quickstart for OpenAI-shaped, A2A, MCP, and OTel usage |
| [doc/tutorial_progressive_rag_to_graph.md](doc/tutorial_progressive_rag_to_graph.md) | Stage-by-stage source-map RAG, parser, multimodal projection, and maintenance walkthrough |
| [doc/multimodal_usage_guide.md](doc/multimodal_usage_guide.md) | User-facing multimodal capture, indexing, MCP/REST retrieval, sidecar, and smoke-test guide |
| [doc/adr_agent_gateway_and_otel.md](doc/adr_agent_gateway_and_otel.md) | Agent gateway architecture, safety boundaries, and optional OpenTelemetry |
| [skills/llm-wiki-knowledge/SKILL.md](skills/llm-wiki-knowledge/SKILL.md) | Portable grounded knowledge-management and proposal-review instructions for compatible agents |
| [doc/distillation_core_migration.md](doc/distillation_core_migration.md) | Implemented and deferred boundaries for moving generic maintenance mechanics into Kogwistar core |
| [doc/testing_guide.md](doc/testing_guide.md) | Local test-running pitfalls and pytest cache guidance |
| [doc/lane_namespace_convention.md](doc/lane_namespace_convention.md) | Namespace/lane conventions |
| [doc/maintenance_job_taxonomy.md](doc/maintenance_job_taxonomy.md) | Maintenance job types |
| [doc/adr_maintenance_orchestrator_triage.md](doc/adr_maintenance_orchestrator_triage.md) | Read-only orchestrator scheduler: bounded parse-retry, reparse, and curation triage jobs |
| [doc/guide_orchestrator_worker_for_kids.md](doc/guide_orchestrator_worker_for_kids.md) | Plain-language, beginner-operable guide to the orchestrator worker |
| [doc/adr_invariant_safe_layered_reparse.md](doc/adr_invariant_safe_layered_reparse.md) | Immutable source revisions, durable layered parsing, and per-source ParseViews |
| [doc/acl_source_revision_policy.md](doc/acl_source_revision_policy.md) | ACL supersession, source-revision policy scope, and historical access rules |
| [doc/adr_bounded_maintenance_observation_and_parse_quality.md](doc/adr_bounded_maintenance_observation_and_parse_quality.md) | Bounded source, relation, and concept-neighbourhood review with parse-quality repair routing |
| [doc/tutorial_bounded_maintenance_and_cross_document_links.md](doc/tutorial_bounded_maintenance_and_cross_document_links.md) | One-document parsing, bounded review, and two-document cross-link walkthrough |
| [doc/tutorial_raw_page_mcp_curation.md](doc/tutorial_raw_page_mcp_curation.md) | Raw multi-page MCP ingest and `document_edit` page-group curation walkthrough |
| [doc/tutorial_raw_page_redirect_curation.md](doc/tutorial_raw_page_redirect_curation.md) | Raw-page ingest, promotion, maintenance-worker compaction, and redirect passthrough walkthrough |
| [doc/pypy_3_12_support_action_plan.md](doc/pypy_3_12_support_action_plan.md) | PyPy 3.12 compatibility plan, gating CI lane, and promotion gates |
| [doc/pypy_3_12_compatibility_matrix.md](doc/pypy_3_12_compatibility_matrix.md) | Current PyPy dependency and native-boundary evidence ledger |
| [doc/python_slots_memory_layout_plan.md](doc/python_slots_memory_layout_plan.md) | Measured Python object-layout optimization plan and benchmark protocol |
| [doc/pypy_slots_validation_report.md](doc/pypy_slots_validation_report.md) | Current Python 3.12, PyPy, and slots validation evidence |
| [doc/release_0.7.2.md](doc/release_0.7.2.md) | Version 0.7.2 container-backed full-suite and Core 0.8.5 release gates |
| [doc/release_0.7.1.md](doc/release_0.7.1.md) | Version 0.7.1 dependency-floor correction and installability gate |
| [doc/release_0.7.0.md](doc/release_0.7.0.md) | Version 0.7.0 Rust Workbench, trace, provenance, portability, and release gates |
| [doc/release_0.4.1.md](doc/release_0.4.1.md) | Version 0.4.1 release notes, dependency pins, and verified CI gates |
| [doc/release_0.5.0.md](doc/release_0.5.0.md) | Version 0.5.0 MCP 2.x release notes, pins, and image targets |
| [doc/release_0.5.1.md](doc/release_0.5.1.md) | Version 0.5.1 maintenance release and unified image targets |
| [doc/release_0.5.2.md](doc/release_0.5.2.md) | Version 0.5.2 multimodal evidence and profile-isolated projections |
| [doc/release_0.5.3.md](doc/release_0.5.3.md) | Version 0.5.3 Kogwistar 0.6 downstream alignment |
| [doc/release_0.5.4.md](doc/release_0.5.4.md) | Version 0.5.4 plugin isolation and current pins |
| [doc/release_0.5.5.md](doc/release_0.5.5.md) | Version 0.5.5 bounded cross-link context budgets |
| [doc/release_0.5.6.md](doc/release_0.5.6.md) | Version 0.5.6 strict prompt alias adoption and Kogwistar 0.6.3 alignment |
| [doc/release_0.5.7.md](doc/release_0.5.7.md) | Version 0.5.7 parser 0.2.5 downstream alignment |
| [doc/release_0.5.8.md](doc/release_0.5.8.md) | Version 0.5.8 parser 0.2.6 downstream alignment |
| [doc/release_0.5.9.md](doc/release_0.5.9.md) | Version 0.5.9 cross-repository type-contract hardening and CI compatibility |
| [doc/release_0.5.10.md](doc/release_0.5.10.md) | Version 0.5.10 parser 0.2.9 downstream alignment |
| [doc/mcp_v2_migration.md](doc/mcp_v2_migration.md) | MCP V2 migration, compatibility, and upgrade order |
| [doc/glossary.md](doc/glossary.md) | Term definitions |
| [doc/distillation_core_migration.md](doc/distillation_core_migration.md) | Notes on migrating distillation to kogwistar core |
| [STATUS.md](STATUS.md) | Implementation status |

### Ecosystem Analysis

| Document | Purpose |
|---|---|
| [doc/engineering_assessment.md](doc/engineering_assessment.md) | Engineering-level assessment of the author and ecosystem |
| [doc/ai_os_gap_analysis.md](doc/ai_os_gap_analysis.md) | Gap analysis: what is missing to become a genuine AI-native OS |
| [doc/ai_os_roadmap.md](doc/ai_os_roadmap.md) | Executable plan: polish to production + AI OS build order |

---

## Development

```bash
pytest tests/unit/          # fast unit tests (in-memory, no services)
pytest -m integration       # Obsidian vault + other on-disk integration checks
pytest -m manual            # opt-in smoke tests requiring local services
```

After a successful ingest/projection run, the most useful manual checks are:
- maintenance jobs in the durable meta-store should be `DONE`
- projection jobs in the durable meta-store should be `DONE`
- the projection manifest row should be `ready`
- the Obsidian vault should contain the expected `.md` files

## Repository map

See [the repository structure guide](doc/repository_structure.md) for source
ownership, vendored dependency boundaries, test markers, and operational tool
navigation.
