from __future__ import annotations

from pathlib import Path

import yaml


WORKFLOW = Path(".github/workflows/ci.yml")
CORE_REVISION = "e73e639a3e4bb14e2d5fb4846dda5435bcef2330"


def _workflow() -> dict[str, object]:
    return yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))


def test_ci_declares_supported_python_and_rust_contract_gates() -> None:
    workflow = _workflow()
    jobs = workflow["jobs"]
    python_matrix = jobs["python-tests"]["strategy"]["matrix"]["include"]
    assert {
        "cpython312",
        "cpython313",
        "cpython314",
        "pypy311",
    } <= {entry["label"] for entry in python_matrix}
    rust_steps = jobs["rust"]["steps"]
    assert any(
        step.get("run") == "cargo test --workspace --all-targets --locked"
        for step in rust_steps
    )



def test_workflows_pin_the_bumped_kogwistar_core() -> None:
    workflow_files = sorted(Path(".github/workflows").glob("*.yml"))
    pinned_workflows = [
        path
        for path in workflow_files
        if "KOGWISTAR_REVISION" in path.read_text(encoding="utf-8")
    ]
    assert pinned_workflows
    for path in pinned_workflows:
        content = path.read_text(encoding="utf-8")
        assert CORE_REVISION in content, path
        assert "9f36d88a8148e7a643fa72ca49f955228f17308d" not in content, path


def test_ci_declares_reproducible_mcp_container_matrix() -> None:
    workflow = _workflow()
    jobs = workflow["jobs"]
    container_job = jobs["mcp-container-smoke"]
    matrix = container_job["strategy"]["matrix"]["include"]
    assert {entry["target"] for entry in matrix} == {"python", "rust", "interop"}
    steps = container_job["steps"]
    pinned_checkouts = {
        step["with"]["path"]: step["with"]["repository"]
        for step in steps
        if step.get("name", "").startswith("Checkout pinned")
    }
    assert pinned_checkouts == {
        "kogwistar": "humblemat810/kogwistar",
        "kg-doc-parser": "humblemat810/kg-doc-parser",
        "kogwistar-obsidian-sink": "humblemat810/kogwistar-obsidian-sink",
    }
    commands = [step.get("run", "") for step in steps]
    assert any("test_python_mcp_container.py" in command for command in commands)
    assert any("test_rust_mcp_container.py" in command for command in commands)
    assert any("test_interop_mcp_container.py" in command for command in commands)
    assert any("docker compose" in command for command in commands)
    pytest_commands = [
        command for command in commands if "python -m pytest" in command
    ]
    assert len(pytest_commands) == 3
    assert all(
        "--confcutdir=tests/integration" in command
        for command in pytest_commands
    )
