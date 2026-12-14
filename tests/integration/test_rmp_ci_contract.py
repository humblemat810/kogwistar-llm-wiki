from __future__ import annotations

import re
from pathlib import Path

import yaml

WORKFLOW = Path(".github/workflows/ci.yml")
FULL_WORKFLOW = Path(".github/workflows/ci-full.yml")
CORE_REVISION = "dfe9cdb994fac32d5be2638743edb5309882bd03"
PARSER_REVISION = "92b8f80088a435d104c561d032b8390376c3a095"
SINK_REVISION = "ec532fa332cb67955d59558d475a5fee35bab477"


def _workflow() -> dict[str, object]:
    return yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))


def _full_workflow() -> dict[str, object]:
    return yaml.safe_load(FULL_WORKFLOW.read_text(encoding="utf-8"))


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


def test_workflows_pin_the_core_aligned_sibling_releases() -> None:
    workflow_files = sorted(Path(".github/workflows").glob("*.yml"))
    pinned_workflows = [
        path
        for path in workflow_files
        if "KG_DOC_PARSER_REVISION" in path.read_text(encoding="utf-8")
    ]
    assert pinned_workflows
    for path in pinned_workflows:
        content = path.read_text(encoding="utf-8")
        assert PARSER_REVISION in content, path
        assert SINK_REVISION in content, path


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


def test_full_ci_provisions_pgvector_and_runs_explicit_container_gates() -> None:
    workflow = _full_workflow()
    job = workflow["jobs"]["full-python"]
    service = job["services"]["postgres"]
    assert service["image"] == "pgvector/pgvector:pg17"
    assert service["env"] == {
        "POSTGRES_DB": "kogwistar",
        "POSTGRES_USER": "postgres",
        "POSTGRES_PASSWORD": "kogwistar",
    }
    assert service["ports"] == ["5433:5432"]

    commands = [step.get("run", "") for step in job["steps"]]
    assert any("docker version" in command for command in commands)
    assert any(
        "scripts/prepare_pgvector_test_db.py" in command
        for command in commands
    )
    docker_gate = next(
        command
        for command in commands
        if "python -m pytest" in command
        and "test_python_mcp_container.py" in command
    )
    for filename in (
        "test_python_mcp_container.py",
        "test_rust_mcp_container.py",
        "test_interop_mcp_container.py",
        "test_mcp_runtime_trace_parity.py",
    ):
        assert filename in docker_gate
    pgvector_gate = next(
        command
        for command in commands
        if "python -m pytest" in command
        and "test_postgres_acl_crosslink_profile.py" in command
    )
    assert "test_profile_scoped_vector_backends.py" in pgvector_gate
    assert "--confcutdir" not in pgvector_gate

    full_suite = next(
        command
        for command in commands
        if "test-results/pytest-full.log" in command
    )
    assert "not manual" in full_suite
    assert "not llm_real" in full_suite
    assert "not docker" in full_suite
    assert "--ignore=tests/integration/test_postgres_acl_crosslink_profile.py" in full_suite
    assert "--ignore=tests/integration/test_profile_scoped_vector_backends.py" in full_suite


def test_docker_gate_covers_every_docker_marked_integration_file() -> None:
    integration_dir = Path("tests/integration")
    actual = {
        path.as_posix()
        for path in integration_dir.glob("test_*.py")
        if re.search(
            r"@pytest\.mark\.docker\b",
            path.read_text(encoding="utf-8"),
        )
    }
    assert actual == {
        "tests/integration/test_python_mcp_container.py",
        "tests/integration/test_rust_mcp_container.py",
        "tests/integration/test_interop_mcp_container.py",
        "tests/integration/test_mcp_runtime_trace_parity.py",
    }
