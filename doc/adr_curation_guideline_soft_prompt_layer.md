# ADR: Curation Guideline as a Soft Prompt-Context Layer over the Hard Ontology

- Status: Proposed
- Date: 2026-12-23
- Revision: 1 (adds extraction/curation attention scopes; see
  "Revision 1" section)
- Scope: kogwistar-llm-wiki product layer (llm-wiki + kg-doc-parser prompt seams).
  kogwistar core ontology contracts are referenced as the hard layer and are NOT
  modified by this ADR.
- Related: doc/ADR-knowledge-management-policy-defaults.md,
  kogwistar/kogwistar/ontology/models.py,
  kogwistar/kogwistar/ontology/composition.py

## Problem

Extraction and curation quality today depends entirely on the source text plus a
fixed set of structural knobs. Every prompt that shapes what gets extracted or
curated is a hardcoded string:

| Seam | Location | Current prompt |
|------|----------|----------------|
| Layerwise layer revision | kg-doc-parser/kg_doc_parser/workflow_ingest/layerwise_llm.py:364, :1110 | "You are revising ONE semantic layer…" |
| Cutpoint refinement | kg-doc-parser/kg_doc_parser/workflow_ingest/layerwise_llm.py:683 | "You are refining one ambiguous semantic cutpoint…" |
| Strategy triage | kg-doc-parser/kg_doc_parser/workflow_ingest/strategy.py:164 | "You are a conservative parser-strategy triage classifier." |
| Page-index assignment | kg-doc-parser/kg_doc_parser/workflow_ingest/page_index_provider.py:245 | "You are a grounded page-index block assigner." |
| Excerpt refinement / summary | kg-doc-parser/kg_doc_parser/workflow_ingest/page_index_refinement.py:133, :364 | grounded refiner / summary editor |
| OCR | kg-doc-parser/kg_doc_parser/workflow_ingest/ocr_page_runner.py:315 | OCR model prompt |
| Cross-link proposer | src/kogwistar_llm_wiki/maintenance/worker_execution.py:1845 | "You produce bounded graph-link candidates, not authoritative facts." |
| Cross-link critic | src/kogwistar_llm_wiki/maintenance/worker_execution.py:1900 | verdict/explanation/cited-evidence reviewer |
| Observation critic | src/kogwistar_llm_wiki/maintenance/observation_critic.py:181, :204 | system message + structured.invoke |
| Promotion reviewer | src/kogwistar_llm_wiki/policies/promotion_review.py:77 | PROMOTION_CRITIC_SYSTEM_PROMPT |

There is no user-injectable guidance anywhere: a search for
`system_prompt|user_guideline|guidance|extra_instruction|prompt_override|prompt_template|custom_prompt`
across llm-wiki `src/` and the vendored parser returns zero hits. `SettingsService`
desired keys (src/kogwistar_llm_wiki/configuration/settings_service.py:49) are
operational only (auth, models, providers, embedding budgets) and are explicitly
"not a second runtime config system".

Operators therefore cannot express basic curation behavior — for example "this
corpus is procedural knowledge; prefer surfacing process concepts over instance
entities", "vendor names are salient", "summarize toward reusable practices" —
without editing code.

## Decision

Introduce a two-layer split with an explicit boundary:

1. **Hard layer — ontology (already exists, unchanged).**
   kogwistar core ships declarative ontology contracts: `OntologyPackage`
   (kogwistar/kogwistar/ontology/models.py:305) is an immutable, self-verifying
   package with a canonical content digest and exact dependency pins;
   class/relation/edge-shape vocabulary is expressed through
   `OntologyClassDescriptor` (:219), `OntologyRelationDescriptor` (:232),
   `OntologyEdgeShapeDescriptor` (:276), and `OntologyEdgeRole` (:245);
   `compose_ontology_packages`, `validate_payload`, and `validate_edge_roles`
   (kogwistar/kogwistar/ontology/composition.py) enforce structural validity.
   Entity-graph vs concept-graph orientation, vocabulary, and edge shapes remain
   ontology-package concerns: versioned, digest-pinned, enforced at validation.

2. **Soft layer — curation guideline (new, this ADR).**
   A workspace-scoped, advisory behavioral guideline that biases curation
   attention. It is prompt context only. It never validates, never rejects,
   never relaxes a check, and never crosses a workspace ACL boundary.

| | Ontology (hard) | Curation guideline (soft) |
|---|---|---|
| Question answered | What is structurally valid? | What deserves attention; how to bias curation? |
| Enforcement | `validate_payload` rejects violations | Advisory only; biases prompts, never rejects |
| Form | Versioned packages, content digests, exact pins | Workspace-scoped advisory text + optional structured orientation hints |
| Lives in | kogwistar core (`kogwistar/ontology/`) | llm-wiki workspace config (app layer, not core) |
| Shared or local | Shared contract, digest-pinned | Per-workspace preference data |
| Failure mode | Validation error | Nothing breaks; at worst the bias is ignored |

The guideline is a **basic behaviour guideline for curation**: it steers what
the proposer/critic/refiner prioritize. It is not an ontology knob, not a
schema switch, and not a validation rule. If a guideline conflicts with the
ontology, the ontology wins silently — the guideline bias simply has no
structural outlet.

## Data model

One guideline artifact per workspace, stored under the data dir like other
workspace state (never inside code, never in `_DESIRED_KEYS`, which remain
operational):

```json
{
  "version": 1,
  "workspace_id": "ws-agent",
  "guideline": "Prefer surfacing process concepts over instance entities. Vendor and product names are salient. Summarize toward reusable practices.",
  "extraction_guideline": "optional; parser/extraction seams only",
  "curation_guideline": "optional; curation seams only",
  "orientation_hints": {
    "salience": ["process", "procedure", "constraint"],
    "demote": ["instance identifiers", "boilerplate headers"]
  },
  "guideline_digest": "sha256:...",
  "updated_at_ms": 1734999999999
}
```

Rules:

- `guideline` is free text; `orientation_hints` are optional structured
  preferences (advisory vocabulary, never a type system).
- `extraction_guideline` and `curation_guideline` are optional scoped attention
  sections (Revision 1); a seam renders its scoped section when present and
  falls back to the shared `guideline` text otherwise.
- `guideline_digest` is computed over the normalized content, mirroring the
  ontology package digest convention so provenance stamping is exact.
  Scoped sections join the normalized payload only when present, so artifacts
  created before Revision 1 keep their exact digest.
- Stored per workspace under the workspace ACL domain; reads are authorized
  like other workspace settings. No cross-namespace visibility.
- Absent guideline ⇒ every prompt is byte-identical to today (no-op default).

## Revision 1: extraction and curation attention scopes

Extraction and curation are different attention models. Extraction bias
changes the corpus itself: a guideline applied at parse time can mean an
entity type is never extracted — a provenance-significant effect. Curation
bias re-ranks or re-judges candidates that already exist. The critic seams
are grounding gates, so an aggressive-extraction bias fed to a critic pulls
against its grounding-first contract. A single unscoped text therefore
cannot honestly serve both phases.

Revision 1 adds two optional scoped attention sections to the same artifact:

- `extraction_guideline` — what to focus on when extracting concepts/entities
  from sources. Consumed only by parser seams (rollout step 3), which render
  `extraction_guideline or guideline`.
- `curation_guideline` — how to prioritise, link, and judge curated
  candidates. Consumed by the maintenance seams wired in rollout step 2,
  which render `curation_guideline or guideline`.

Rules:

- One artifact per workspace stays: scopes are persisted sections of the
  same versioned, digest-stamped artifact — not separate guidelines, not
  per-request flags.
- A seam renders its scoped section when present and falls back to the shared
  `guideline` text otherwise. A scope never reads another scope's section:
  the curation seams never see `extraction_guideline`, and the parser seams
  never see `curation_guideline`.
- Digest compatibility: scoped sections join the normalized digest payload
  only when present. Unscoped artifacts keep their exact pre-revision digest,
  so existing provenance stamps stay valid.
- `orientation_hints` remain workspace-wide vocabulary preferences shared by
  both scopes; scoped sections are free text only in Revision 1.
- The never-validate rule is unchanged: a scoped section biases prompts,
  never validation, rejection, ACL, provenance, or transaction semantics.

## Injection seams

Guideline text is appended as an additional context block **after** the
existing system prompt at each seam. Existing system prompts are not modified
or reordered.

Parser side (kg-doc-parser):

- Add an optional `guidance` field to `WorkflowProviderSettings`
  (kg-doc-parser/kg_doc_parser/workflow_ingest/providers.py:632) with
  Dto/Backend/Frontend/LLM field exposure, defaulting to `None`.
- The layered-workflow proposal/refine prompts (layerwise_llm.py:364, :683,
  :1110), triage (strategy.py:164), page-index assignment
  (page_index_provider.py:245), and refinement/summary
  (page_index_refinement.py:133, :364) append the guidance block when present.
- The guidance value these seams receive is the extraction-scope block
  (`extraction_guideline or guideline`) resolved by the llm-wiki layer;
  kg-doc-parser receives plain data and never performs scope resolution.
- OCR prompts are out of scope for v1 (guidance does not change extraction of
  raw text).

Maintenance side (llm-wiki):

- Cross-link proposer (worker_execution.py:1845) and critic (:1900),
  observation critic (observation_critic.py:181), and promotion reviewer
  (promotion_review.py:77) read the workspace guideline through a small
  `PromptGuidance` protocol and append it after the system prompt.
- These curation-side seams render the curation scope
  (`curation_guideline or guideline`) and never read the extraction section.
- Injection happens at prompt-build time only. Pacing, retry, and structured
  output validation paths are untouched.

Rust parity:

- The Rust port builds prompts in kogwistar-llm-wiki-port
  (codex_bridge.rs:287 `build_prompt`, llm_client.rs, observation_critic.rs,
  structured_runner.rs, parsing.rs). It receives the same `guidance` value as
  plain data through the same protocol; no new concurrency primitives and no
  divergence between Python and Rust prompt context assembly.

## Never-validate rule (invariant)

Guideline content must never appear in any validation path:

- `validate_payload` / ontology validation: unchanged, ontology remains the
  sole structural authority.
- Span validation, repair, and ambiguity checks (ambiguous_exact, etc.):
  unchanged.
- ACL, provenance, transaction, and lifecycle checks: unchanged.
- Structured output schemas: unchanged. A guideline may influence which fields
  the model emphasizes, never which fields are required or accepted.

Rationale: a soft layer that can reject would silently become a second,
unversioned ontology — the exact failure mode this split prevents.

## Provenance stamping

When a guideline is present at prompt-build time, its `guideline_digest` and
`version` are recorded in the maintenance event emitted for the resulting
operation (cross-link proposal, observation, promotion decision). The stamp is
descriptive provenance only: it lets an operator trace "which bias shaped this
curated artifact", and it never participates in authorization or validation.

## Workspace isolation and safety

- Guideline is user-supplied prompt content inside the workspace owner's own
  trust domain — the same domain as the workspace's own source documents.
- It never crosses namespaces: workspace A's guideline is never read for
  workspace B's jobs.
- It is never interpolated into any non-prompt context (no SQL, no shell, no
  file paths, no ACL expressions).
- Prompt-injection posture: a hostile guideline can bias curation within its
  own workspace but cannot escalate, because every structured output still
  passes unchanged schema/ACL/provenance validation.

## What this is not

- Not an ontology extension. Entity/concept schema orientation stays in
  ontology packages.
- Not a promotion-gate replacement. `promotion_mode`, `auto_accept_mode`, and
  `approval_mode` semantics are unchanged.
- Not a per-request flag. There is no ephemeral prompt override; guidance is a
  persisted, versioned, digest-stamped workspace artifact.
- Not a validation authority (see Never-validate rule).

## Rollout

1. Guideline artifact + reader/authorization (llm-wiki app layer). No prompt
   change; behavior identical when absent.
2. Injection into maintenance seams (cross-link proposer/critic, observation
   critic, promotion reviewer) behind the `PromptGuidance` protocol.
3. Parser-side injection via the optional `WorkflowProviderSettings.guidance`
   field (kg-doc-parser), keeping the no-op default.
4. Provenance stamping of `guideline_digest` in maintenance events.
5. Rust port mirrors steps 2–4 through the same protocol.

Each step ships with its frozen test batch; steps are independently releasable.

## Test plan (frozen batch shape)

- Guideline absent ⇒ prompts byte-identical to baseline at every seam.
- Guideline present ⇒ guidance block appended after the system prompt; system
  prompt text unchanged.
- Scoped attention ⇒ curation seams render `curation_guideline or guideline`
  and never leak the extraction section; parser seams (step 3) render
  `extraction_guideline or guideline`; absent scoped sections fall back to the
  shared text; unscoped artifacts keep their pre-revision digest exactly.
- Guideline present with hostile content ⇒ structured outputs still pass the
  unchanged schema/ACL/span validation; no rejection path is triggered.
- Workspace isolation ⇒ workspace A's guideline never reaches workspace B's
  prompt builds.
- Provenance ⇒ maintenance events carry `guideline_digest`/`version` when a
  guideline was in effect; absent when not.
- Parser parity ⇒ `WorkflowProviderSettings.guidance=None` leaves the layered
  workflow byte-identical; Rust `build_prompt` parity test asserts the same
  context assembly contract.

## User-facing write path (post-step-5 addition)

After step 5, the guideline gained a user-facing write surface so operators
and agents can set it without hand-writing store files:

- **CLI**: `llm-wiki curation-guideline {set,show,clear} --workspace <id>`
  (requires `--data-dir` or `KOGWISTAR_DATA_DIR`); writes go through
  `CurationGuidelineStore`/`build_curation_guideline`, so digests, atomic
  writes, and workspace isolation are unchanged.
- **MCP tool**: `curation_guideline` with `operation: get|set|clear`
  (default `get`). The tool mutates workspace state, so it stays in the
  `write` auth scope rather than `READ_TOOL_NAMES`.
- **Rust parity**: the Rust MCP gateway (`mcp_runtime.rs`) exposes the same
  `curation_guideline` tool backed by a `CurationGuidelineStore` mirror that
  reads/writes the identical per-workspace artifact (same filename convention,
  same byte-identical digests; null-omission on Rust write is tolerated by
  both readers). The interop container test freezes full surface equality
  (19 tools on both runtimes). Rust *live prompt injection* remains deferred
  until a real Rust prompt seam replaces the `structured_runner` echo stub;
  the store and tool are real, the injection consumer is not yet wired.

The guideline remains advisory: neither surface adds validation, filtering,
or authorization semantics, and `_DESIRED_KEYS` is unchanged.

## Alternatives considered

- **Extend ontology packages with bias metadata.** Rejected: ontology packages
  are shared, digest-pinned structural contracts; per-workspace behavioral
  preference would pollute the shared contract and require republishing
  digests for a local concern.
- **Per-request prompt flags (CLI/API parameter).** Rejected: no persistence,
  no versioning, no provenance; every caller would have to repeat the bias,
  and maintenance daemons would lose it across restarts.
- **Embedding-space steering (adjust similarity thresholds per guideline).**
  Rejected for v1: retrieval bias is a different mechanism with different
  failure modes; it can be revisited as a separate, later layer.
- **Make the promotion reviewer the only guidance consumer.** Rejected:
  extraction-side seams (layerwise/page-index) shape what candidates exist at
  all; biasing only the gate would let poor candidates through unchallenged.
