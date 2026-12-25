# ADR: Backend Agent Orchestration

## Status

Proposed

## Context

LLM-Wiki maintenance is currently a deterministic workflow: fixed
job kinds, fixed detection/proposal/critic/apply stages, and hot-reloadable
control knobs (`knowledge_compaction`, crosslink, parse workers). Downstream
operators want a more autonomous, Codex-like agent that manages the backend:
observing state, deciding what to work on next, and invoking backend
operations through a governed boundary, instead of only fixed workflow lanes.

The `kogwistar-agent` repository already provides the generic machinery:

- `AgentOrchestrator`: a bounded model loop (propose, authorize, execute,
  observe) with steering, cancellation, and turn recording. Model output is
  never treated as authorization; every trusted proposal is re-authorized by
  the policy broker inside `AgentRuntime.call`.
- Fail-closed security: explicit principal/capability/resource/operation on
  every action, attenuated delegation chains, and an audit chain.
- `GovernedToolRegistry` and `McpGateway`/`StreamableHttpMcpServerDescriptor`
  for governed in-process and MCP tool invocation.

The proposal under consideration is that LLM-Wiki depends on and imports
`kogwistar-agent`, embedding the orchestrator in-process.

## Decision

In-process embedding is the target architecture. LLM-Wiki adds
`kogwistar-agent` as a dependency and wires an `AgentOrchestrator` inside the
LLM-Wiki process. The agent's bounded loop proposes backend actions; the
policy broker authorizes each proposal; trusted tools execute against
LLM-Wiki services directly. A standalone sidecar that reaches LLM-Wiki only
through `McpGateway`/`StreamableHttpMcpServerDescriptor` remains the
documented fallback.

### Ownership Split

| Concern | Owner |
| --- | --- |
| Orchestrator loop, policy broker, tool registry, MCP boundary, provider protocol | `kogwistar-agent` |
| Concrete OpenAI-compatible provider adapter, daemon pacing skeleton | `kogwistar-agent` (stdlib-only, no provider SDK) |
| Backend operations exposed to the agent (maintenance enqueue/status, knob hot-reload, compaction trigger, CDC/event read) | LLM-Wiki |
| Critic gates, append-only apply, ACL enforcement | LLM-Wiki (server-side; the agent can propose but never bypass) |
| Wake loop / product wiring of the backend manager | LLM-Wiki |
| Rust parity of agent-repo machinery | `kogwistar-agent` |
| MCP tool contract and capability naming across repos | Shared contract + cross-repo test |

## Prerequisites (agent repo, blocking in-process embedding)

1. `kogwistar-agent 0.2.0` pins `kogwistar==0.8.6`, while LLM-Wiki requires
   `kogwistar>=0.8.9` (CI pins v0.8.10). The pin must be raised with a
   compatibility pass over the Python package and the Rust crate, then
   released.
2. `kogwistar-agent` is not published on PyPI. Either publish it, or vendor a
   checkout in LLM-Wiki as an editable path dependency (the existing pattern
   for `kogwistar` and `graph-knowledge-doc-parser`), noting that the package
   builds a native Rust extension via maturin.
3. A concrete provider adapter: the agent repo defines `ModelProvider` as a
   protocol only. A stdlib-only OpenAI-compatible chat-completions adapter
   (no provider SDK runtime dependency) plus a generic daemon pacing skeleton
   are the first agent-repo slice.

Until prerequisites 1 and 2 land, only the sidecar fallback is deployable,
and it carries the same packaging prerequisite.

## Phased Plan

- **Phase A (agent repo):** provider adapter, daemon pacing skeleton, tests
  including negative security tests for every new execution path; core pin
  bump with compatibility pass; publish to PyPI or record the vendoring
  decision.
- **Phase B (LLM-Wiki):** depend on `kogwistar-agent`; register backend
  operations as trusted tools with declared capabilities; wire the backend
  manager daemon (observe -> bounded agent run -> act) honoring the existing
  pacing knob conventions; parity and contract tests.
- **Phase C (optional):** standalone `kogwistar-agent daemon` CLI using the
  MCP fallback for deployments that require process isolation.

## Security Invariants

- Model proposals are untrusted input; authorization always happens in the
  policy broker with capabilities declared by reviewed tool descriptors.
- The agent cannot bypass critic gates, append-only apply, or ACL checks;
  those remain server-side LLM-Wiki semantics.
- The agent repo must not depend on LLM-Wiki, the parser, or vendor adapters;
  composition flows from LLM-Wiki into the agent runtime only.
- Every new execution path in the agent repo carries a negative security
  test (unregistered tool proposals skipped, ambiguous capability proposals
  skipped, transport failures fail closed).

## Consequences

- Single-process deployment (no second container, no MCP token wiring for
  the agent itself) at the cost of version coupling: LLM-Wiki core bumps may
  require agent releases.
- The deterministic maintenance workflows remain the execution authority;
  the agent composes with them as a proposer, not a replacement.
- The sidecar fallback preserves the escape hatch for hard isolation
  requirements without new design work.
