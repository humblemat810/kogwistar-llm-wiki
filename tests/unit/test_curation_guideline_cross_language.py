"""Frozen batch: cross-language guideline-store file compatibility.

The Rust port (``rust/crates/kogwistar-llm-wiki-port/src/curation_guideline.rs``
``CurationGuidelineStore``) writes the same per-workspace JSON artifact as
Python ``CurationGuidelineStore``. Rust omits null optional keys and uses
compact separators; Python must read that shape (and the reverse direction is
frozen in the Rust unit tests via a Python-written fixture). Digests are
byte-identical across languages, so a guideline written by either side keeps
its provenance stamp valid.
"""

from __future__ import annotations

from kogwistar_llm_wiki.curation_guideline import (
    CurationGuidelineStore,
    compute_guideline_digest,
)

# Rust-format artifact: compact separators, null optional keys omitted,
# orientation_hints with both list fields (serde does not skip empty vecs).
_RUST_WRITTEN_FILE = (
    '{"version":1,"workspace_id":"ws-a","guideline":"Prefer process concepts.",'
    '"orientation_hints":{"salience":["process"],"demote":[]},'
    '"guideline_digest":"sha256:9e91c4c9a81694a2c5aa7e080a2ad44026f733293a39ff9352ff5d99e791a564",'
    '"updated_at_ms":1700000000000}'
)

_RUST_DIGEST = (
    "sha256:9e91c4c9a81694a2c5aa7e080a2ad44026f733293a39ff9352ff5d99e791a564"
)


def test_store_reads_rust_written_guideline_file(tmp_path) -> None:
    store = CurationGuidelineStore(tmp_path)
    path = store._path("ws-a")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(_RUST_WRITTEN_FILE, encoding="utf-8")
    guideline = store.read("ws-a")
    assert guideline is not None
    assert guideline.workspace_id == "ws-a"
    assert guideline.guideline == "Prefer process concepts."
    assert guideline.version == 1
    assert guideline.updated_at_ms == 1_700_000_000_000
    # The digest written by Rust must equal the Python-computed digest for the
    # same content: provenance stamps stay valid across languages.
    assert guideline.guideline_digest == _RUST_DIGEST
    assert guideline.guideline_digest == compute_guideline_digest(
        guideline="Prefer process concepts.",
        orientation_hints=guideline.orientation_hints,
        version=1,
    )
    assert guideline.orientation_hints is not None
    assert guideline.orientation_hints.salience == ("process",)
    assert guideline.orientation_hints.demote == ()
    assert guideline.extraction_guideline is None
    assert guideline.curation_guideline is None


def test_python_written_file_is_readable_shape_for_rust(tmp_path) -> None:
    # Freeze the Python side of the same contract: the artifact Python writes
    # keeps the digest stable when re-read, and the filename convention the
    # Rust store frozen tests assert is the one Python produces.
    from kogwistar_llm_wiki.curation_guideline import build_curation_guideline

    store = CurationGuidelineStore(tmp_path)
    guideline = build_curation_guideline(
        workspace_id="ws-a",
        guideline="Prefer process concepts.",
        updated_at_ms=1_700_000_000_000,
    )
    store.write(guideline)
    assert (
        store._path("ws-a").name == "ws-a--4e4ff55271492753.json"
    )
    assert guideline.guideline_digest == (
        "sha256:44c2869e6bafe055c2c4dfaa7ed203ab8f6efbb13c634d12be9ea9348ec72802"
    )
    assert store.read("ws-a") == guideline
