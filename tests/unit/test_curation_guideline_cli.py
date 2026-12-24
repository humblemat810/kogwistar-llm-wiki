"""Frozen batch for the user-facing curation-guideline CLI write path.

Covers ``llm-wiki curation-guideline {set,show,clear}`` approved after ADR
step 5. Both surfaces reuse ``CurationGuidelineStore``/``build_curation_guideline``;
no new storage semantics are introduced and the never-validate rule is unchanged.
"""

from __future__ import annotations

import io
import json
from contextlib import redirect_stdout

import pytest

from kogwistar_llm_wiki.__main__ import _command_handlers, main as llm_wiki_cli
from kogwistar_llm_wiki.curation_guideline import (
    CurationGuidelineStore,
    compute_guideline_digest,
)


def _run(argv: list[str]) -> dict[str, object]:
    buffer = io.StringIO()
    with redirect_stdout(buffer):
        assert llm_wiki_cli(argv) == 0
    return json.loads(buffer.getvalue())


# --- parser registration ------------------------------------------------


def test_parser_registers_curation_guideline_subcommand() -> None:
    from kogwistar_llm_wiki.cli.argument_parser import build_argument_parser

    parser = build_argument_parser(_command_handlers())
    args = parser.parse_args(
        [
            "--data-dir",
            "data",
            "curation-guideline",
            "set",
            "--workspace",
            "ws-a",
            "--guideline",
            "Prefer process concepts.",
        ]
    )
    assert args.curation_guideline_command == "set"
    assert args.workspace == "ws-a"
    assert args.guideline == "Prefer process concepts."


# --- set / show / clear -------------------------------------------------


def test_cli_set_writes_guideline_that_store_reads_back(tmp_path) -> None:
    result = _run(
        [
            "--data-dir",
            str(tmp_path),
            "curation-guideline",
            "set",
            "--workspace",
            "ws-a",
            "--guideline",
            "Prefer process concepts.",
        ]
    )
    assert result["operation"] == "set"
    assert result["workspace_id"] == "ws-a"
    assert result["present_before"] is False
    payload = result["guideline"]
    assert payload is not None
    assert payload["guideline"] == "Prefer process concepts."
    assert payload["version"] == 1
    assert payload["guideline_digest"] == compute_guideline_digest(
        guideline="Prefer process concepts.", orientation_hints=None, version=1
    )
    stored = CurationGuidelineStore(tmp_path).read("ws-a")
    assert stored is not None
    assert stored.guideline_digest == payload["guideline_digest"]
    assert stored.updated_at_ms > 0


def test_cli_set_includes_scoped_sections_and_orientation_hints(tmp_path) -> None:
    result = _run(
        [
            "--data-dir",
            str(tmp_path),
            "curation-guideline",
            "set",
            "--workspace",
            "ws-a",
            "--guideline",
            "Shared attention text.",
            "--extraction-guideline",
            "Favor entity mentions.",
            "--curation-guideline",
            "Favor relation proposals.",
            "--salience",
            "process",
            "--salience",
            "procedure",
            "--demote",
            "vendor",
        ]
    )
    payload = result["guideline"]
    assert payload is not None
    assert payload["extraction_guideline"] == "Favor entity mentions."
    assert payload["curation_guideline"] == "Favor relation proposals."
    assert payload["orientation_hints"] == {
        "salience": ["process", "procedure"],
        "demote": ["vendor"],
    }
    stored = CurationGuidelineStore(tmp_path).read("ws-a")
    assert stored is not None
    assert stored.extraction_guideline == "Favor entity mentions."
    assert stored.curation_guideline == "Favor relation proposals."
    assert stored.orientation_hints is not None
    assert stored.orientation_hints.salience == ("process", "procedure")


def test_cli_set_overwrites_previous_guideline(tmp_path) -> None:
    first = _run(
        [
            "--data-dir",
            str(tmp_path),
            "curation-guideline",
            "set",
            "--workspace",
            "ws-a",
            "--guideline",
            "First guideline.",
        ]
    )
    second = _run(
        [
            "--data-dir",
            str(tmp_path),
            "curation-guideline",
            "set",
            "--workspace",
            "ws-a",
            "--guideline",
            "Second guideline.",
        ]
    )
    assert first["present_before"] is False
    assert second["present_before"] is True
    first_payload = first["guideline"]
    second_payload = second["guideline"]
    assert first_payload is not None
    assert second_payload is not None
    assert second_payload["guideline_digest"] != first_payload["guideline_digest"]
    stored = CurationGuidelineStore(tmp_path).read("ws-a")
    assert stored is not None
    assert stored.guideline == "Second guideline."


def test_cli_show_reports_digest_and_version(tmp_path) -> None:
    _run(
        [
            "--data-dir",
            str(tmp_path),
            "curation-guideline",
            "set",
            "--workspace",
            "ws-a",
            "--guideline",
            "Prefer process concepts.",
        ]
    )
    result = _run(
        [
            "--data-dir",
            str(tmp_path),
            "curation-guideline",
            "show",
            "--workspace",
            "ws-a",
        ]
    )
    assert result["operation"] == "show"
    assert result["present"] is True
    payload = result["guideline"]
    assert payload is not None
    assert payload["guideline"] == "Prefer process concepts."
    assert payload["version"] == 1
    assert str(payload["guideline_digest"]).startswith("sha256:")


def test_cli_show_without_guideline_reports_absent(tmp_path) -> None:
    result = _run(
        [
            "--data-dir",
            str(tmp_path),
            "curation-guideline",
            "show",
            "--workspace",
            "ws-a",
        ]
    )
    assert result["operation"] == "show"
    assert result["present"] is False
    assert result["guideline"] is None


def test_cli_clear_removes_guideline_and_is_idempotent(tmp_path) -> None:
    _run(
        [
            "--data-dir",
            str(tmp_path),
            "curation-guideline",
            "set",
            "--workspace",
            "ws-a",
            "--guideline",
            "Prefer process concepts.",
        ]
    )
    first = _run(
        [
            "--data-dir",
            str(tmp_path),
            "curation-guideline",
            "clear",
            "--workspace",
            "ws-a",
        ]
    )
    assert first["operation"] == "clear"
    assert first["present_before"] is True
    assert first["guideline"] is None
    assert CurationGuidelineStore(tmp_path).read("ws-a") is None
    second = _run(
        [
            "--data-dir",
            str(tmp_path),
            "curation-guideline",
            "clear",
            "--workspace",
            "ws-a",
        ]
    )
    assert second["present_before"] is False


def test_cli_set_requires_workspace_and_guideline() -> None:
    with pytest.raises(SystemExit):
        llm_wiki_cli(["curation-guideline", "set", "--guideline", "text"])
    with pytest.raises(SystemExit):
        llm_wiki_cli(["curation-guideline", "set", "--workspace", "ws-a"])


def test_cli_requires_data_dir(monkeypatch) -> None:
    monkeypatch.delenv("KOGWISTAR_DATA_DIR", raising=False)
    with pytest.raises(ValueError, match="data-dir"):
        llm_wiki_cli(["curation-guideline", "show", "--workspace", "ws-a"])


def test_cli_set_rejects_blank_guideline(tmp_path) -> None:
    with pytest.raises(ValueError):
        _run(
            [
                "--data-dir",
                str(tmp_path),
                "curation-guideline",
                "set",
                "--workspace",
                "ws-a",
                "--guideline",
                "   ",
            ]
        )
    assert CurationGuidelineStore(tmp_path).read("ws-a") is None
