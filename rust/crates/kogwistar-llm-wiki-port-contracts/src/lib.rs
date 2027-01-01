//! Wasm-safe view of the pure contract modules of `kogwistar-llm-wiki-port`.
//!
//! Every module below is the *same source file* as in the port crate, pulled
//! in through `#[path]`. The port crate keeps owning the canonical module
//! tree (mirroring the Python package layout); this crate exists only so the
//! browser workbench can compile the wasm-safe subset for
//! `wasm32-unknown-unknown` without the port crate's native-only
//! dependencies (jsonwebtoken, reqwest, tokio, tempfile, hostname).
//!
//! If a file listed here grows a native-only dependency, remove it from this
//! shim rather than weakening the port crate.

#[path = "../../kogwistar-llm-wiki-port/src/ids.rs"]
pub mod ids;

#[path = "../../kogwistar-llm-wiki-port/src/lens_projection.rs"]
pub mod lens_projection;

#[path = "../../kogwistar-llm-wiki-port/src/maintenance_control.rs"]
pub mod maintenance_control;

#[path = "../../kogwistar-llm-wiki-port/src/maintenance_orchestrator.rs"]
pub mod maintenance_orchestrator;

#[path = "../../kogwistar-llm-wiki-port/src/maintenance_profiles.rs"]
pub mod maintenance_profiles;

#[path = "../../kogwistar-llm-wiki-port/src/maintenance_selection.rs"]
pub mod maintenance_selection;

#[path = "../../kogwistar-llm-wiki-port/src/namespace_acl.rs"]
pub mod namespace_acl;

#[path = "../../kogwistar-llm-wiki-port/src/node_history.rs"]
pub mod node_history;

#[path = "../../kogwistar-llm-wiki-port/src/personal_write.rs"]
pub mod personal_write;

#[path = "../../kogwistar-llm-wiki-port/src/semantic_lens.rs"]
pub mod semantic_lens;

#[path = "../../kogwistar-llm-wiki-port/src/tool_policy.rs"]
pub mod tool_policy;

#[path = "../../kogwistar-llm-wiki-port/src/write_admission.rs"]
pub mod write_admission;

pub mod configuration;
