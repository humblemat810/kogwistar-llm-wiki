from __future__ import annotations

from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[2]
COMPOSE_FILE = ROOT / "compose.test-pgvector.yml"
PREPARE_SCRIPT = ROOT / "scripts" / "prepare_pgvector_test_db.py"


def test_pgvector_test_compose_declares_healthcheck_and_stable_port() -> None:
    compose = yaml.safe_load(COMPOSE_FILE.read_text(encoding="utf-8"))
    postgres = compose["services"]["postgres"]

    assert postgres["image"] == "pgvector/pgvector:pg17"
    assert postgres["environment"] == {
        "POSTGRES_DB": "kogwistar",
        "POSTGRES_USER": "postgres",
        "POSTGRES_PASSWORD": "kogwistar",
    }
    assert postgres["ports"] == ["${KOGWISTAR_TEST_PG_PORT:-5433}:5432"]
    assert "pg_isready" in postgres["healthcheck"]["test"][-1]


def test_pgvector_prepare_script_enables_extension_and_probes_vector_distance() -> None:
    script = PREPARE_SCRIPT.read_text(encoding="utf-8")

    assert "CREATE EXTENSION IF NOT EXISTS vector" in script
    assert "<=>" in script
    assert "LLM_WIKI_TEST_PG_DSN" in script
