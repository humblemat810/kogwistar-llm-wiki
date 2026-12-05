# kogwistar-wasm-audit

The runtime and semantic compatibility audit harness for the kogwistar Rust
workspace.

This crate is a **standalone workspace**. It depends on the vendored kogwistar
crates by path, so it never joins the core workspace manifest and never
changes a production crate's public API.

## What it does

Every scenario lives in `src/scenarios.rs` and is **target-agnostic**. The
native parity test and the browser WASM export call the same functions with
the same embedded golden fixtures, so a divergence between the two runs is a
real semantic difference in the shared code, not a harness artefact.

The shared golden fixtures are embedded with `include_str!`, so the native and
the browser run consume byte-identical inputs.

## Run the native parity test

```
cargo test --test native_parity -- --nocapture
```

It starts a real PGlite server (Node) on port 18997, runs every scenario over
the native socket transport and writes
`target/native-audit-report.json`.

## Run the browser audit

```
cargo build --target wasm32-unknown-unknown
rust/.tools/wasm-bindgen-0.2.130/bin/wasm-bindgen.exe \
  target/wasm32-unknown-unknown/debug/kogwistar_wasm_audit.wasm \
  --out-dir browser/pkg --target web

$env:PLAYWRIGHT_MODULE="file:///.../frontend/node_modules/playwright/index.mjs"
node browser/audit_e2e.mjs --browser chromium
node browser/audit_e2e.mjs --browser firefox
```

The driver serves the page and the PGlite vendor assets, drives a real
browser, compares the browser report with the native report check by check,
and verifies that the committed state survives a page reload and an abrupt
page termination. It writes `target/browser-audit-report.json`.

Set `PLAYWRIGHT_FIREFOX_PATH` if the installed Firefox build does not match
the one the ambient Playwright version expects.

## Findings

The report is at `doc/wasm_runtime_compatibility_audit.md` in the
`kogwistar-llm-wiki` repository.
