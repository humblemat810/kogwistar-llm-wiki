//! Runtime mode selection mirroring Python `src/kogwistar_llm_wiki/native.py`.
//!
//! Env var: `KOGWISTAR_LLM_WIKI_RUST` with values `auto`, `native`, `python`.
//! Invalid mode → error. `native` without built extension → fail closed.

use std::collections::BTreeMap;

pub const IMPLEMENTATION_ENV: &str = "KOGWISTAR_LLM_WIKI_RUST";
pub const IMPLEMENTATION_MODES: [&str; 3] = ["auto", "native", "python"];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeMode {
    Auto,
    Native,
    Python,
}

impl RuntimeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Native => "native",
            Self::Python => "python",
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct RuntimeModeError {
    pub message: String,
}

impl std::fmt::Display for RuntimeModeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.message)
    }
}

impl std::error::Error for RuntimeModeError {}

/// Mirrors Python `implementation_mode()`: read env var, validate value.
pub fn implementation_mode(
    env: &BTreeMap<String, String>,
) -> Result<RuntimeMode, RuntimeModeError> {
    let raw = env
        .get(IMPLEMENTATION_ENV)
        .map(String::as_str)
        .unwrap_or("auto")
        .trim()
        .to_lowercase();
    if raw.is_empty() {
        return Ok(RuntimeMode::Auto);
    }
    match raw.as_str() {
        "auto" => Ok(RuntimeMode::Auto),
        "native" => Ok(RuntimeMode::Native),
        "python" => Ok(RuntimeMode::Python),
        _ => Err(RuntimeModeError {
            message: format!(
                "{IMPLEMENTATION_ENV} must be one of: auto, native, python; got: '{raw}'"
            ),
        }),
    }
}

/// Mirrors Python `implementation_name()`: report which runtime is active.
pub fn implementation_name(
    env: &BTreeMap<String, String>,
    native_available: bool,
) -> Result<String, RuntimeModeError> {
    match implementation_mode(env)? {
        RuntimeMode::Python => Ok("python".to_owned()),
        RuntimeMode::Native => {
            if native_available {
                Ok("native".to_owned())
            } else {
                Err(RuntimeModeError {
                    message: "native mode requested but Rust extension is not built".to_owned(),
                })
            }
        }
        RuntimeMode::Auto => Ok(if native_available {
            "native".to_owned()
        } else {
            "python".to_owned()
        }),
    }
}

/// Mirrors Python `require_native_module()`: native mode must have extension.
pub fn require_native(
    env: &BTreeMap<String, String>,
    native_available: bool,
) -> Result<(), RuntimeModeError> {
    let mode = implementation_mode(env)?;
    if mode == RuntimeMode::Native && !native_available {
        return Err(RuntimeModeError {
            message: "native mode is unavailable; build the root Rust facade".to_owned(),
        });
    }
    Ok(())
}

/// Write tripwire: writes must not fall back to Python when native is selected.
pub fn write_must_use_native(
    env: &BTreeMap<String, String>,
    native_available: bool,
) -> Result<(), RuntimeModeError> {
    let mode = implementation_mode(env)?;
    match mode {
        RuntimeMode::Native | RuntimeMode::Auto => {
            if native_available {
                Ok(())
            } else {
                Err(RuntimeModeError {
                    message: "write operation requires native runtime; Python fallback is not allowed for state-changing work".to_owned(),
                })
            }
        }
        RuntimeMode::Python => Ok(()),
    }
}
