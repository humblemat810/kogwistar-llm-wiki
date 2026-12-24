"""Frozen batch for the curation-guideline soft prompt-context layer.

Implements ADR step 1 of ``doc/adr_curation_guideline_soft_prompt_layer.md``:
the workspace-scoped guideline artifact, its content digest, the per-workspace
store, reader/authorization, and workspace isolation. Step 1 changes no prompt
behaviour; these tests freeze the data-model and storage contract that the
later prompt-injection steps (ADR steps 2-5) build on.
"""

from __future__ import annotations

import json

from kogwistar_llm_wiki.curation_guideline import (
    CurationGuideline,
    CurationGuidelineStore,
    OrientationHints,
    build_curation_guideline,
    compute_guideline_digest,
    render_guidance_block,
)


def _build(
    workspace_id: str = "ws-a",
    guideline: str = "Prefer process concepts.",
    hints: OrientationHints | None = None,
    version: int = 1,
) -> CurationGuideline:
    return build_curation_guideline(
        workspace_id=workspace_id,
        guideline=guideline,
        orientation_hints=hints,
        version=version,
        updated_at_ms=1_700_000_000_000,
    )


# --- digest ------------------------------------------------------------


def test_guideline_digest_is_deterministic_and_whitespace_normalised() -> None:
    a = compute_guideline_digest(
        guideline="  Prefer process concepts.  ", orientation_hints=None, version=1
    )
    b = compute_guideline_digest(
        guideline="Prefer process concepts.", orientation_hints=None, version=1
    )
    assert a == b
    assert a.startswith("sha256:")


def test_guideline_digest_changes_with_content_version_or_hints() -> None:
    base = compute_guideline_digest(guideline="g", orientation_hints=None, version=1)
    assert base != compute_guideline_digest(guideline="g2", orientation_hints=None, version=1)
    assert base != compute_guideline_digest(guideline="g", orientation_hints=None, version=2)
    hints = OrientationHints(salience=("process",), demote=())
    assert base != compute_guideline_digest(guideline="g", orientation_hints=hints, version=1)


def test_build_guideline_computes_digest_and_keeps_fields() -> None:
    guideline = _build(guideline="Prefer procedures.")
    assert isinstance(guideline, CurationGuideline)
    assert guideline.workspace_id == "ws-a"
    assert guideline.guideline == "Prefer procedures."
    assert guideline.version == 1
    assert guideline.updated_at_ms == 1_700_000_000_000
    assert guideline.guideline_digest == compute_guideline_digest(
        guideline="Prefer procedures.", orientation_hints=None, version=1
    )


# --- render ------------------------------------------------------------


def test_render_guidance_block_is_none_when_guideline_absent() -> None:
    assert render_guidance_block(None) is None


def test_render_guidance_block_includes_orientation_hints_when_present() -> None:
    hints = OrientationHints(salience=("process", "procedure"), demote=("boilerplate",))
    guideline = _build(guideline="Prefer process concepts.", hints=hints)
    block = render_guidance_block(guideline)
    assert block is not None
    assert "Prefer process concepts." in block
    assert "process" in block and "procedure" in block
    assert "boilerplate" in block
    # Advisory framing: never a validation or authorization rule.
    assert "advisory" in block.lower()


# --- revision 1: extraction/curation attention scopes ----------------------


def test_scoped_sections_absent_fall_back_to_shared_text() -> None:
    guideline = _build(guideline="Prefer process concepts.")
    assert render_guidance_block(guideline, scope="extraction") == render_guidance_block(
        guideline
    )
    assert render_guidance_block(guideline, scope="curation") == render_guidance_block(
        guideline
    )


def test_scoped_sections_override_shared_text_for_their_scope() -> None:
    guideline = build_curation_guideline(
        workspace_id="ws-a",
        guideline="Shared default.",
        extraction_guideline="Extract API contract terms.",
        curation_guideline="Prefer provenance-backed links.",
        updated_at_ms=1_700_000_000_000,
    )
    extraction = render_guidance_block(guideline, scope="extraction")
    curation = render_guidance_block(guideline, scope="curation")
    shared = render_guidance_block(guideline)
    assert extraction is not None and curation is not None and shared is not None
    assert "Extract API contract terms." in extraction
    assert "Prefer provenance-backed links." not in extraction
    assert "Prefer provenance-backed links." in curation
    assert "Extract API contract terms." not in curation
    assert "Shared default." in shared
    assert "Extract API contract terms." not in shared


def test_unscoped_digest_is_unchanged_by_the_scope_revision() -> None:
    # Pre-revision artifacts (no scoped sections) must keep the exact digest
    # the old normalization produced, so existing provenance stamps stay valid.
    guideline = _build(guideline="Prefer process concepts.")
    assert guideline.extraction_guideline is None
    assert guideline.curation_guideline is None
    assert guideline.guideline_digest == compute_guideline_digest(
        guideline="Prefer process concepts.", orientation_hints=None, version=1
    )


def test_scoped_digest_covers_scoped_sections() -> None:
    base = compute_guideline_digest(guideline="g", orientation_hints=None, version=1)
    assert base != compute_guideline_digest(
        guideline="g",
        orientation_hints=None,
        version=1,
        extraction_guideline="e",
    )
    assert base != compute_guideline_digest(
        guideline="g",
        orientation_hints=None,
        version=1,
        curation_guideline="c",
    )
    spaced = compute_guideline_digest(
        guideline="g",
        orientation_hints=None,
        version=1,
        extraction_guideline="  e  ",
    )
    exact = compute_guideline_digest(
        guideline="g",
        orientation_hints=None,
        version=1,
        extraction_guideline="e",
    )
    # Whitespace-normalised like the shared text.
    assert spaced == exact


def test_scoped_artifact_roundtrips_through_store(tmp_path) -> None:
    store = CurationGuidelineStore(tmp_path)
    guideline = build_curation_guideline(
        workspace_id="ws-a",
        guideline="Shared.",
        extraction_guideline="Extract concepts.",
        updated_at_ms=1_700_000_000_000,
    )
    store.write(guideline)
    assert store.read("ws-a") == guideline


# --- store -------------------------------------------------------------


def test_store_roundtrips_guideline_for_its_workspace(tmp_path) -> None:
    store = CurationGuidelineStore(tmp_path)
    guideline = _build(workspace_id="ws-a", guideline="Prefer processes.")
    store.write(guideline)
    assert store.curation_guideline("ws-a") == guideline
    assert store.read("ws-a") == guideline


def test_store_read_returns_none_for_absent_workspace(tmp_path) -> None:
    store = CurationGuidelineStore(tmp_path)
    assert store.curation_guideline("ws-missing") is None
    assert store.read("ws-missing") is None


def test_store_read_rejects_guideline_bound_to_another_workspace(tmp_path) -> None:
    store = CurationGuidelineStore(tmp_path)
    store.write(_build(workspace_id="ws-a"))
    # Place workspace-A content at workspace-B's path; the content check must
    # reject the mismatch so workspace A's guideline never reaches workspace B.
    path = store._path("ws-b")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(
        json.dumps(_build(workspace_id="ws-a").model_dump(mode="json")), encoding="utf-8"
    )
    assert store.read("ws-b") is None


def test_store_corrupt_file_reads_as_absent_without_raising(tmp_path) -> None:
    store = CurationGuidelineStore(tmp_path)
    path = store._path("ws-a")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("{not valid json", encoding="utf-8")
    assert store.read("ws-a") is None
    assert store.curation_guideline("ws-a") is None


def test_store_write_overwrites_previous_version(tmp_path) -> None:
    store = CurationGuidelineStore(tmp_path)
    store.write(_build(workspace_id="ws-a", guideline="v1", version=1))
    store.write(_build(workspace_id="ws-a", guideline="v2", version=2))
    loaded = store.read("ws-a")
    assert loaded is not None
    assert loaded.guideline == "v2"
    assert loaded.version == 2


def test_store_clear_removes_guideline(tmp_path) -> None:
    store = CurationGuidelineStore(tmp_path)
    store.write(_build(workspace_id="ws-a"))
    store.clear("ws-a")
    assert store.read("ws-a") is None


# --- operational separation invariant ----------------------------------


def test_guideline_is_not_part_of_operational_desired_keys() -> None:
    from kogwistar_llm_wiki.configuration.settings_service import _DESIRED_KEYS

    assert "curation_guideline" not in _DESIRED_KEYS
    assert not any("guideline" in key for key in _DESIRED_KEYS)
