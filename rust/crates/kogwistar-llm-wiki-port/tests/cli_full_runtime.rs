use std::collections::BTreeMap;

use kogwistar_llm_wiki_port::cli::parse_cli_with_env;
use kogwistar_llm_wiki_port::cli_runtime::{run_cli, InMemoryCliRuntime};

fn arguments(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

fn assert_runs(values: &[&str], expected_command: &str) {
    let environment = BTreeMap::new();
    let invocation = parse_cli_with_env(&arguments(values), &environment).unwrap();
    let mut runtime = InMemoryCliRuntime::default();
    let value = run_cli(&invocation, &mut runtime).unwrap();
    assert_eq!(value["command"], expected_command);
    assert!(!value["status"].is_null());
}

#[test]
fn every_top_level_cli_command_has_runtime_path() {
    assert_runs(&["workbench", "--workspace", "ws"], "workbench");
    assert_runs(&["mcp", "--workspace", "ws"], "mcp");
    assert_runs(&["serve", "--workspace", "ws"], "serve");
    assert_runs(&["embedding-service"], "embedding-service");
    assert_runs(
        &[
            "seed-bundle",
            "--workspace",
            "ws",
            "--bundle",
            "seed.json",
            "--output",
            "seed-out.json",
        ],
        "seed-bundle",
    );
    assert_runs(
        &[
            "archive",
            "create",
            "--workspace",
            "ws",
            "--output",
            "archive.zip",
        ],
        "archive",
    );
    assert_runs(
        &["embeddings", "inspect", "--workspace", "ws"],
        "embeddings",
    );
    assert_runs(&["codex-memory", "--workspace", "ws"], "codex-memory");
    assert_runs(&["codex-bridge"], "codex-bridge");
    assert_runs(&["codex-compose"], "codex-compose");
    assert_runs(
        &["compose", "generate", "--output", "compose.yml"],
        "compose",
    );
    assert_runs(
        &[
            "daemon",
            "projection",
            "--workspace",
            "ws",
            "--vault",
            "vault",
        ],
        "daemon",
    );
}
