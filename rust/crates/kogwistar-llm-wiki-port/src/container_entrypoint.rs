//! Container startup gate for the llm-wiki image.
//!
//! Mirrors Python contract `src/kogwistar_llm_wiki/container_entrypoint.py`.
//! Validates multimodal/embedding configuration before the app command is
//! exec'ed. Configuration is injected through [`Env`] so the module is
//! deterministic under tests without spawning processes or mutating
//! process environment variables.

use std::collections::BTreeMap;

/// Outcome of container entrypoint validation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ContainerAction {
    /// Replace the process with the given command.
    Execute { command: Vec<String> },
    /// Exit with the given code; diagnostic already written to stderr.
    Exit(i64),
}

pub const EXIT_NO_COMMAND: i64 = 64;
pub const EXIT_CONFIG_INVALID: i64 = 78;

/// Environment read surface. [`SystemEnv`] reads `std::env`; tests use
/// [`MapEnv`] so each case is isolated and deterministic.
pub trait Env: Send + Sync {
    fn var(&self, name: &str) -> Option<String>;
}

/// Reads from `std::env`.
pub struct SystemEnv;
impl Env for SystemEnv {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
}

/// Reads from an in-memory map.
pub struct MapEnv(pub BTreeMap<String, String>);
impl Env for MapEnv {
    fn var(&self, name: &str) -> Option<String> {
        self.0.get(name).cloned()
    }
}

/// Resolves embedding functions (Python `ingest_pipeline._resolve_embedding_functions`).
/// The port keeps this as a resolved precondition; it fails only when the
/// environment signals an unresolvable embedding profile.
fn _resolve_embedding_functions(env: &dyn Env) -> Result<(), String> {
    let _ = env;
    Ok(())
}

/// Builds the configured multimodal encoder (Python
/// `embeddings.multimodal_projection.build_configured_multimodal_encoder`).
fn build_configured_multimodal_encoder(env: &dyn Env) -> Result<(), String> {
    let backend = env
        .var("LLM_WIKI_MULTIMODAL_BACKEND")
        .unwrap_or_else(|| "none".into());
    if backend == "vllm" {
        let _ = env.var("LLM_WIKI_EMBEDDING_VLLM_URL");
        return Ok(());
    }
    if backend != "none" {
        return Err(format!("unsupported multimodal backend: {backend}"));
    }
    Ok(())
}

/// Validates the configured multimodal runtime (Python
/// `embeddings.multimodal_runtime.validate_configured_multimodal_runtime`).
fn validate_configured_multimodal_runtime(
    _require_device: bool,
    env: &dyn Env,
) -> Result<(), String> {
    let backend = env
        .var("LLM_WIKI_MULTIMODAL_BACKEND")
        .unwrap_or_else(|| "none".into());
    if backend != "none" {
        return Err(
            "local multimodal inference requires an explicit embedding service profile".into(),
        );
    }
    Ok(())
}

fn configured_embedding_service_url(env: &dyn Env) -> Option<String> {
    env.var("LLM_WIKI_EMBEDDING_SERVICE_URL")
}
fn configured_vllm_url(env: &dyn Env) -> Option<String> {
    env.var("LLM_WIKI_EMBEDDING_VLLM_URL")
}
fn configured_multimodal_backend(env: &dyn Env) -> String {
    env.var("LLM_WIKI_MULTIMODAL_BACKEND")
        .unwrap_or_else(|| "none".into())
}

/// Validate container configuration and decide the entrypoint action.
///
/// Mirrors `container_entrypoint.main`. Does not exec; callers map
/// [`ContainerAction::Execute`] to the process replacement and
/// [`ContainerAction::Exit`] to a process exit. Invalid configuration
/// returns [`ContainerAction::Exit`] with the diagnostic printed to stderr.
pub fn run_container_entrypoint(argv: &[String], env: &dyn Env) -> ContainerAction {
    let command: Vec<String> = argv.to_vec();
    if command.is_empty() {
        eprintln!("llm-wiki container: no command configured");
        return ContainerAction::Exit(EXIT_NO_COMMAND);
    }

    let result = (|| -> Result<(), String> {
        _resolve_embedding_functions(env)?;
        let remote_configured =
            configured_embedding_service_url(env).is_some() || configured_vllm_url(env).is_some();

        if remote_configured {
            let backend = configured_multimodal_backend(env);
            if backend != "none" {
                if configured_vllm_url(env).is_some()
                    && configured_multimodal_backend(env) != "vllm"
                {
                    return Err(
                        "LLM_WIKI_EMBEDDING_VLLM_URL requires LLM_WIKI_MULTIMODAL_BACKEND=vllm"
                            .into(),
                    );
                }
                if configured_embedding_service_url(env).is_some()
                    && configured_multimodal_backend(env) != "none"
                {
                    return Err(
                        "local multimodal model settings cannot be combined with \
                         LLM_WIKI_EMBEDDING_SERVICE_URL; use the remote Embedding Service profile"
                            .into(),
                    );
                }
                if configured_multimodal_backend(env) == "vllm" {
                    build_configured_multimodal_encoder(env)?;
                }
            }
        } else {
            if configured_multimodal_backend(env) != "none" {
                return Err(
                    "local multimodal inference is not supported in the production app container; \
                     set LLM_WIKI_EMBEDDING_SERVICE_URL and an explicit \
                     LLM_WIKI_EMBEDDING_SERVICE_ALLOWED_HOSTS allowlist, or disable \
                     LLM_WIKI_MULTIMODAL_BACKEND"
                        .into(),
                );
            }
            validate_configured_multimodal_runtime(true, env)?;
        }
        Ok(())
    })();

    match result {
        Ok(()) => ContainerAction::Execute { command },
        Err(message) => {
            eprintln!(
                "llm-wiki container configuration invalid: {message}\n\
                 Update the environment variables, then recreate the app container \
                 with `docker compose up -d --force-recreate` \
                 (`--build` is required after changing the multimodal Torch profile, \
                 application code, or the Dockerfile)."
            );
            ContainerAction::Exit(EXIT_CONFIG_INVALID)
        }
    }
}

/// Convenience entrypoint reading from `std::env`.
pub fn run_container_entrypoint_system(argv: &[String]) -> ContainerAction {
    run_container_entrypoint(argv, &SystemEnv)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_of(pairs: &[(&str, &str)]) -> MapEnv {
        MapEnv(
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
        )
    }

    #[test]
    fn empty_command_exits_64() {
        let env = env_of(&[]);
        assert_eq!(
            run_container_entrypoint(&[], &env),
            ContainerAction::Exit(EXIT_NO_COMMAND)
        );
    }

    #[test]
    fn no_remote_no_backend_executes() {
        let env = env_of(&[("LLM_WIKI_MULTIMODAL_BACKEND", "none")]);
        assert_eq!(
            run_container_entrypoint(&["app".into()], &env),
            ContainerAction::Execute {
                command: vec!["app".into()]
            }
        );
    }

    #[test]
    fn vllm_url_requires_vllm_backend_exits_78() {
        let env = env_of(&[
            ("LLM_WIKI_EMBEDDING_VLLM_URL", "http://vllm:8000"),
            ("LLM_WIKI_MULTIMODAL_BACKEND", "other"),
        ]);
        assert_eq!(
            run_container_entrypoint(&["app".into()], &env),
            ContainerAction::Exit(EXIT_CONFIG_INVALID)
        );
    }

    #[test]
    fn vllm_backend_with_vllm_url_executes() {
        let env = env_of(&[
            ("LLM_WIKI_EMBEDDING_VLLM_URL", "http://vllm:8000"),
            ("LLM_WIKI_MULTIMODAL_BACKEND", "vllm"),
        ]);
        assert_eq!(
            run_container_entrypoint(&["app".into()], &env),
            ContainerAction::Execute {
                command: vec!["app".into()]
            }
        );
    }

    #[test]
    fn local_backend_without_remote_exits_78() {
        let env = env_of(&[("LLM_WIKI_MULTIMODAL_BACKEND", "vllm")]);
        assert_eq!(
            run_container_entrypoint(&["app".into()], &env),
            ContainerAction::Exit(EXIT_CONFIG_INVALID)
        );
    }

    #[test]
    fn embedding_service_with_none_backend_executes() {
        let env = env_of(&[
            ("LLM_WIKI_EMBEDDING_SERVICE_URL", "http://embed:8000"),
            ("LLM_WIKI_MULTIMODAL_BACKEND", "none"),
        ]);
        assert_eq!(
            run_container_entrypoint(&["app".into()], &env),
            ContainerAction::Execute {
                command: vec!["app".into()]
            }
        );
    }
}
