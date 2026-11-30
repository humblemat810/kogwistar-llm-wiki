use std::collections::BTreeMap;

use kogwistar_llm_wiki_port::runtime_mode::{
    implementation_mode, implementation_name, require_native, write_must_use_native, RuntimeMode,
    IMPLEMENTATION_ENV,
};

fn env_with_mode(mode: &str) -> BTreeMap<String, String> {
    BTreeMap::from([(IMPLEMENTATION_ENV.to_owned(), mode.to_owned())])
}

fn env_empty() -> BTreeMap<String, String> {
    BTreeMap::new()
}

// --- implementation_mode: valid modes ---

#[test]
fn mode_auto_is_valid() {
    assert_eq!(
        implementation_mode(&env_with_mode("auto")),
        Ok(RuntimeMode::Auto)
    );
}

#[test]
fn mode_native_is_valid() {
    assert_eq!(
        implementation_mode(&env_with_mode("native")),
        Ok(RuntimeMode::Native)
    );
}

#[test]
fn mode_python_is_valid() {
    assert_eq!(
        implementation_mode(&env_with_mode("python")),
        Ok(RuntimeMode::Python)
    );
}

#[test]
fn mode_defaults_to_auto_when_unset() {
    assert_eq!(implementation_mode(&env_empty()), Ok(RuntimeMode::Auto));
}

#[test]
fn mode_defaults_to_auto_when_empty_string() {
    assert_eq!(
        implementation_mode(&env_with_mode("")),
        Ok(RuntimeMode::Auto)
    );
}

#[test]
fn mode_is_case_insensitive() {
    assert_eq!(
        implementation_mode(&env_with_mode("AUTO")),
        Ok(RuntimeMode::Auto)
    );
    assert_eq!(
        implementation_mode(&env_with_mode("Native")),
        Ok(RuntimeMode::Native)
    );
    assert_eq!(
        implementation_mode(&env_with_mode("PYTHON")),
        Ok(RuntimeMode::Python)
    );
}

#[test]
fn mode_trims_whitespace() {
    assert_eq!(
        implementation_mode(&env_with_mode("  auto  ")),
        Ok(RuntimeMode::Auto)
    );
    assert_eq!(
        implementation_mode(&env_with_mode("\tnative\n")),
        Ok(RuntimeMode::Native)
    );
}

// --- implementation_mode: invalid modes fail closed ---

#[test]
fn mode_invalid_bogus_fails() {
    let result = implementation_mode(&env_with_mode("bogus"));
    assert!(result.is_err());
    let error = result.unwrap_err().message;
    assert!(
        error.contains("must be one of"),
        "error must list valid modes, got: {error}"
    );
    assert!(
        error.contains("bogus"),
        "error must include the invalid value, got: {error}"
    );
}

#[test]
fn mode_invalid_rust_case_fails() {
    assert!(implementation_mode(&env_with_mode("Rust")).is_err());
}

#[test]
fn mode_invalid_py_fails() {
    assert!(implementation_mode(&env_with_mode("py")).is_err());
}

#[test]
fn mode_invalid_number_fails() {
    assert!(implementation_mode(&env_with_mode("123")).is_err());
}

// --- implementation_name: resolution ---

#[test]
fn name_python_mode_always_python() {
    let name = implementation_name(&env_with_mode("python"), false).expect("python mode");
    assert_eq!(name, "python");
    let name = implementation_name(&env_with_mode("python"), true).expect("python mode");
    assert_eq!(name, "python");
}

#[test]
fn name_native_mode_with_native() {
    let name = implementation_name(&env_with_mode("native"), true).expect("native available");
    assert_eq!(name, "native");
}

#[test]
fn name_native_mode_without_native_fails_closed() {
    let result = implementation_name(&env_with_mode("native"), false);
    assert!(result.is_err());
    let error = result.unwrap_err().message;
    assert!(
        error.contains("not built"),
        "error must say extension not built, got: {error}"
    );
}

#[test]
fn name_auto_with_native_uses_native() {
    let name = implementation_name(&env_empty(), true).expect("auto with native");
    assert_eq!(name, "native");
}

#[test]
fn name_auto_without_native_uses_python() {
    let name = implementation_name(&env_empty(), false).expect("auto without native");
    assert_eq!(name, "python");
}

// --- require_native: fail closed on unavailable extension ---

#[test]
fn require_native_passes_when_available() {
    let result = require_native(&env_with_mode("native"), true);
    assert!(result.is_ok());
}

#[test]
fn require_native_fails_when_unavailable() {
    let result = require_native(&env_with_mode("native"), false);
    assert!(result.is_err());
    let error = result.unwrap_err().message;
    assert!(
        error.contains("build the root Rust facade"),
        "error must mention building, got: {error}"
    );
}

#[test]
fn require_native_passes_for_python_mode() {
    let result = require_native(&env_with_mode("python"), false);
    assert!(result.is_ok(), "python mode never requires native");
}

// --- write_must_use_native: write tripwire ---

#[test]
fn write_in_native_mode_with_native_passes() {
    let result = write_must_use_native(&env_with_mode("native"), true);
    assert!(result.is_ok());
}

#[test]
fn write_in_native_mode_without_native_fails_closed() {
    let result = write_must_use_native(&env_with_mode("native"), false);
    assert!(result.is_err());
    let error = result.unwrap_err().message;
    assert!(
        error.contains("Python fallback is not allowed"),
        "error must mention no Python fallback for writes, got: {error}"
    );
}

#[test]
fn write_in_auto_mode_without_native_fails_closed() {
    let result = write_must_use_native(&env_empty(), false);
    assert!(result.is_err(), "auto without native must not allow writes");
    let error = result.unwrap_err().message;
    assert!(
        error.contains("write operation requires native runtime"),
        "got: {error}"
    );
}

#[test]
fn write_in_python_mode_passes() {
    let result = write_must_use_native(&env_with_mode("python"), false);
    assert!(result.is_ok(), "python mode writes are allowed");
}
