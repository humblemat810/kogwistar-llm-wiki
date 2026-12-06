# WASM Memory Crate Checklist

Requirement source: `doc/wasm_runtime_compatibility_audit.md` section H.1 and
the browser workbench ADR pack in `kogwistar-wasm-workbench`.

The memory service is application state, not graph semantics. It captures,
recalls and reviews memory records with their evidence. It is the piece the
browser memory page needs, and it was the last piece of it that lived inside
a native-only crate.

## WM-1 — The memory service is its own portable crate

**Problem.** `MemoryService` lived in `kogwistar-llm-wiki-port`, a crate that
cannot build for the browser: it carries the tokio `net` runtime, the JWT RSA
path and the TCP servers. The memory service itself is pure: it uses only
`serde`, `serde_json` and `std` collections, and it reads no environment
variable, no file and no socket.

**Frozen acceptance set.**

| # | Selector | Cell | Assertion |
|---|----------|------|------------|
| WM-1.1 | `cargo test -p kogwistar-llm-wiki-memory` | native | the memory crate's own tests pass |
| WM-1.2 | `cargo test -p kogwistar-llm-wiki-port` | native | the product crate's tests pass unchanged after the extraction |
| WM-1.3 | `cargo build -p kogwistar-llm-wiki-memory --target wasm32-unknown-unknown` | browser compile | the memory crate compiles for the browser target |
| WM-1.4 | `cargo build --workspace --all-targets --locked` | native | the whole workspace still builds with the new member |
| WM-1.5 | `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets --locked -- -D warnings` | native | no formatting or lint findings |
| WM-1.6 | `cargo test --workspace --all-targets --locked` | native | every workspace test passes |
| WM-1.7 | the public path `kogwistar_llm_wiki_port::project_memory::MemoryService` | native | the extraction keeps the public path, so the callers and the browser page are unchanged |

**Baseline before implementation.** WM-1.1 and WM-1.3 are impossible: the
crate does not exist. WM-1.7 fails: `project_memory` is a module of the
product crate, not a re-export of a portable one.

**Result.** PASS. 7 of 7 frozen cases pass.

- WM-1.1 PASS, WM-1.2 PASS, WM-1.3 PASS, WM-1.4 PASS, WM-1.5 PASS,
  WM-1.6 PASS, WM-1.7 PASS.
- The product crate re-exports the memory crate as its `project_memory`
  module, so `crate::project_memory::MemoryService` and
  `kogwistar_llm_wiki_port::project_memory::MemoryService` both still resolve.
- The memory crate carries no native dependency: `serde`, `serde_json` and
  `std` only. It compiles for `wasm32-unknown-unknown` and for
  `wasm32-wasip1`.

## Scope

This slice does not claim the browser memory page. The page is built in
`kogwistar-wasm-workbench`. This slice only makes the memory service
reachable from a browser without the native-only product crate around it.
