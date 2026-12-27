"""Frozen tests for configurable + composable ontology selection.

Contract under test (ADR_ontology_driven_document_edit.md follow-up):

- ``load_ontology_resolver`` selects ontology packages with the priority
  explicit path > per-workspace config ``<data_dir>/ontology/<workspace>.json``
  > ``LLM_WIKI_ONTOLOGY_PATHS`` env var (os.pathsep separated) > bundled
  ``page_document_assembler.json``.
- A selection config is ``{"packages": [...]}`` (or ``{"path": "..."}``);
  relative entries resolve against the config file's directory.
- ``compose_ontology_packages`` merges classes/relations/edge_shapes
  deterministically; identical duplicates dedupe, conflicting definitions
  raise ``ontology_composition_conflict:<kind>:<name>``.
- Every member package is digest-verified at load time; the composed package
  carries a fresh self-consistent digest.

The "building strata" package below is a test-only fixture proving
composability; it is deliberately NOT shipped as a real ontology.
"""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
from typing import Any

import pytest

from kogwistar_llm_wiki.ontology.config import (
    BUNDLED_ONTOLOGY_PACKAGE_PATH,
    ONTOLOGY_PATHS_ENV_VAR,
    compose_ontology_packages,
    load_ontology_packages,
    load_ontology_resolver,
)
from kogwistar_llm_wiki.ontology.resolver import (
    OntologyPackage,
    OntologyResolver,
    _parse_ontology_package,
)

# Frozen contract: the bundled package digest must never drift silently.
_BUNDLED_DIGEST = (
    "587ee234b31179f88a3af5d6c470baefba2271a4d4017e813800bf54ca5b90e2"
)


def _package_content_digest(package: dict[str, Any]) -> str:
    """Independent mirror of the frozen digest normalization.

    Mirrors ``OntologyPackage.verify_digest``: sha256 over
    ``json.dumps(payload, sort_keys=True)`` of the normalized subset.
    """
    payload = {
        "version": package["version"],
        "name": package["name"],
        "classes": [
            {"name": c["name"], "required_fields": list(c.get("required_fields", []))}
            for c in package.get("classes", [])
        ],
        "relations": [
            {
                "name": r["name"],
                "source_role": r["source_role"],
                "target_role": r["target_role"],
            }
            for r in package.get("relations", [])
        ],
        "edge_shapes": [
            {
                "relation": e["relation"],
                "allowed_source_roles": list(e.get("allowed_source_roles", [])),
                "allowed_target_roles": list(e.get("allowed_target_roles", [])),
            }
            for e in package.get("edge_shapes", [])
        ],
    }
    return hashlib.sha256(
        json.dumps(payload, sort_keys=True).encode("utf-8")
    ).hexdigest()


def _write_package(path: Path, package: dict[str, Any]) -> Path:
    payload = dict(package)
    payload["content_digest"] = _package_content_digest(package)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(payload, indent=2), encoding="utf-8")
    return path


def _parse_package(package: dict[str, Any]) -> OntologyPackage:
    payload = dict(package)
    payload["content_digest"] = _package_content_digest(package)
    return _parse_ontology_package(payload)


def _stratum_package() -> dict[str, Any]:
    """Test-only 'building strata' mini package (composability fixture)."""
    return {
        "version": 1,
        "name": "building_strata_mini",
        "description": "Test-only mini package proving ontology composability",
        "classes": [
            {
                "name": "stratum",
                "description": "A building stratum layer",
                "required_fields": ["node_id", "stratum_name"],
                "optional_fields": ["depth_m"],
            }
        ],
        "relations": [
            {
                "name": "overlies",
                "description": "A stratum lies above another stratum",
                "source_role": "src",
                "target_role": "tgt",
            }
        ],
        "edge_shapes": [
            {
                "relation": "overlies",
                "allowed_source_roles": ["stratum"],
                "allowed_target_roles": ["stratum"],
            }
        ],
    }


def _mini_package(name: str, class_name: str) -> dict[str, Any]:
    return {
        "version": 1,
        "name": name,
        "description": f"Test-only mini package {name}",
        "classes": [
            {
                "name": class_name,
                "description": "test class",
                "required_fields": ["node_id"],
                "optional_fields": [],
            }
        ],
        "relations": [
            {
                "name": f"{name}_relation",
                "description": "test relation",
                "source_role": "src",
                "target_role": "tgt",
            }
        ],
        "edge_shapes": [
            {
                "relation": f"{name}_relation",
                "allowed_source_roles": [class_name],
                "allowed_target_roles": [class_name],
            }
        ],
    }


def _bundled_package() -> OntologyPackage:
    return OntologyResolver.load_from_file().package


@pytest.fixture(autouse=True)
def _clear_ontology_env(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv(ONTOLOGY_PATHS_ENV_VAR, raising=False)


class TestOntologySelection:
    """Frozen batch: selection priority and failure modes."""

    def test_default_selection_loads_bundled_package(self, tmp_path: Path) -> None:
        resolver = load_ontology_resolver(
            workspace_id="ws-demo", data_dir=str(tmp_path), explicit_path=None
        )
        assert resolver.package is not None
        assert resolver.package.name == "page_document_assembler"
        assert resolver.package.content_digest == _BUNDLED_DIGEST
        assert resolver.package.verify_digest() is True

    def test_explicit_package_path_wins_over_config_and_env(
        self, tmp_path: Path
    ) -> None:
        stratum_path = _write_package(tmp_path / "stratum.json", _stratum_package())
        # Decoy workspace config and env entry must both lose to explicit.
        ontology_dir = tmp_path / "ontology"
        ontology_dir.mkdir()
        _write_package(
            ontology_dir / "decoy.json", _mini_package("decoy_pkg", "decoy_class")
        )
        (ontology_dir / "ws-demo.json").write_text(
            json.dumps({"packages": ["decoy.json"]}), encoding="utf-8"
        )
        decoy_env = _write_package(
            tmp_path / "decoy_env.json", _mini_package("decoy_env_pkg", "decoy_env_class")
        )
        os.environ[ONTOLOGY_PATHS_ENV_VAR] = str(decoy_env)

        resolver = load_ontology_resolver(
            workspace_id="ws-demo",
            data_dir=str(tmp_path),
            explicit_path=str(stratum_path),
        )
        assert resolver.package is not None
        assert resolver.package.name == "building_strata_mini"

    def test_explicit_selection_config_path_is_used(self, tmp_path: Path) -> None:
        _write_package(tmp_path / "pkgs" / "stratum.json", _stratum_package())
        config_path = tmp_path / "selection.json"
        config_path.write_text(
            json.dumps({"packages": ["pkgs/stratum.json"]}), encoding="utf-8"
        )
        resolver = load_ontology_resolver(explicit_path=str(config_path))
        assert resolver.package is not None
        assert resolver.package.name == "building_strata_mini"

    def test_per_workspace_config_selected_from_data_dir(
        self, tmp_path: Path
    ) -> None:
        ontology_dir = tmp_path / "ontology"
        _write_package(ontology_dir / "stratum.json", _stratum_package())
        (ontology_dir / "ws-demo.json").write_text(
            json.dumps({"packages": ["stratum.json"]}), encoding="utf-8"
        )
        resolver = load_ontology_resolver(
            workspace_id="ws-demo", data_dir=str(tmp_path)
        )
        assert resolver.package is not None
        assert resolver.package.name == "building_strata_mini"

    def test_workspace_config_relative_paths_resolve_against_config_dir(
        self, tmp_path: Path
    ) -> None:
        _write_package(tmp_path / "packages" / "stratum.json", _stratum_package())
        ontology_dir = tmp_path / "ontology"
        ontology_dir.mkdir()
        (ontology_dir / "ws-demo.json").write_text(
            json.dumps({"packages": ["../packages/stratum.json"]}), encoding="utf-8"
        )
        resolver = load_ontology_resolver(
            workspace_id="ws-demo", data_dir=str(tmp_path)
        )
        assert resolver.package is not None
        assert resolver.package.name == "building_strata_mini"

    def test_env_paths_select_single_package(self, tmp_path: Path) -> None:
        stratum_path = _write_package(tmp_path / "stratum.json", _stratum_package())
        os.environ[ONTOLOGY_PATHS_ENV_VAR] = str(stratum_path)
        resolver = load_ontology_resolver(
            workspace_id="ws-demo", data_dir=str(tmp_path)
        )
        assert resolver.package is not None
        assert resolver.package.name == "building_strata_mini"

    def test_env_paths_compose_multiple_packages(self, tmp_path: Path) -> None:
        stratum_path = _write_package(tmp_path / "stratum.json", _stratum_package())
        os.environ[ONTOLOGY_PATHS_ENV_VAR] = os.pathsep.join(
            [str(BUNDLED_ONTOLOGY_PACKAGE_PATH), str(stratum_path)]
        )
        resolver = load_ontology_resolver(
            workspace_id="ws-demo", data_dir=str(tmp_path)
        )
        assert resolver.package is not None
        assert resolver.package.verify_digest() is True
        class_names = {c.name for c in resolver.package.classes}
        assert "source_document" in class_names
        assert "stratum" in class_names

    def test_workspace_config_beats_env(self, tmp_path: Path) -> None:
        env_path = _write_package(
            tmp_path / "env_pkg.json", _mini_package("env_pkg", "env_class")
        )
        ontology_dir = tmp_path / "ontology"
        _write_package(ontology_dir / "stratum.json", _stratum_package())
        (ontology_dir / "ws-demo.json").write_text(
            json.dumps({"packages": ["stratum.json"]}), encoding="utf-8"
        )
        os.environ[ONTOLOGY_PATHS_ENV_VAR] = str(env_path)
        resolver = load_ontology_resolver(
            workspace_id="ws-demo", data_dir=str(tmp_path)
        )
        assert resolver.package is not None
        assert resolver.package.name == "building_strata_mini"

    def test_missing_package_file_raises(self, tmp_path: Path) -> None:
        config_path = tmp_path / "selection.json"
        config_path.write_text(
            json.dumps({"packages": ["does_not_exist.json"]}), encoding="utf-8"
        )
        with pytest.raises(FileNotFoundError, match="ontology_package_missing"):
            load_ontology_resolver(explicit_path=str(config_path))

    def test_digest_mismatch_raises(self, tmp_path: Path) -> None:
        path = _write_package(tmp_path / "stratum.json", _stratum_package())
        raw = json.loads(path.read_text(encoding="utf-8"))
        raw["content_digest"] = "0" * 64
        path.write_text(json.dumps(raw), encoding="utf-8")
        with pytest.raises(ValueError, match="ontology_package_digest_mismatch"):
            load_ontology_resolver(explicit_path=str(path))


class TestOntologyComposition:
    """Frozen batch: deterministic merge semantics."""

    def test_composition_merges_classes_relations_edge_shapes(self) -> None:
        composed = compose_ontology_packages(
            [load_ontology_packages([BUNDLED_ONTOLOGY_PACKAGE_PATH])[0], _parse_package(_stratum_package())]
        )
        class_names = {c.name for c in composed.classes}
        relation_names = {r.name for r in composed.relations}
        shape_relations = {e.relation for e in composed.edge_shapes}
        assert "source_document" in class_names
        assert "stratum" in class_names
        assert "next_page" in relation_names
        assert "overlies" in relation_names
        assert "next_page" in shape_relations
        assert "overlies" in shape_relations

    def test_composition_conflict_raises(self) -> None:
        bundled = _bundled_package()
        conflicting_class = {
            "version": 1,
            "name": "conflicting",
            "description": "redefines source_document",
            "classes": [
                {
                    "name": "source_document",
                    "description": "different shape",
                    "required_fields": ["node_id"],
                    "optional_fields": [],
                }
            ],
            "relations": [],
            "edge_shapes": [],
        }
        with pytest.raises(
            ValueError, match="ontology_composition_conflict:class:source_document"
        ):
            compose_ontology_packages([bundled, _parse_package(conflicting_class)])

        conflicting_relation = {
            "version": 1,
            "name": "conflicting_relation",
            "description": "redefines next_page",
            "classes": [],
            "relations": [
                {
                    "name": "next_page",
                    "description": "different roles",
                    "source_role": "tgt",
                    "target_role": "src",
                }
            ],
            "edge_shapes": [],
        }
        with pytest.raises(
            ValueError,
            match="ontology_composition_conflict:relation:next_page",
        ):
            compose_ontology_packages(
                [bundled, _parse_package(conflicting_relation)]
            )

        conflicting_shape = {
            "version": 1,
            "name": "conflicting_shape",
            "description": "redefines next_page shape",
            "classes": [],
            "relations": [],
            "edge_shapes": [
                {
                    "relation": "next_page",
                    "allowed_source_roles": ["topic_node"],
                    "allowed_target_roles": ["src"],
                }
            ],
        }
        with pytest.raises(
            ValueError,
            match="ontology_composition_conflict:edge_shape:next_page",
        ):
            compose_ontology_packages(
                [bundled, _parse_package(conflicting_shape)]
            )

    def test_composition_deduplicates_identical_definitions(self) -> None:
        bundled = _bundled_package()
        composed = compose_ontology_packages([bundled, bundled])
        assert len(composed.classes) == len(bundled.classes)
        assert len(composed.relations) == len(bundled.relations)
        assert len(composed.edge_shapes) == len(bundled.edge_shapes)

    def test_composed_package_digest_verifies(self) -> None:
        composed = compose_ontology_packages(
            [_bundled_package(), _parse_package(_stratum_package())]
        )
        assert composed.verify_digest() is True
        assert "building_strata_mini" in composed.name
        assert "page_document_assembler" in composed.name


class TestComposedResolverValidation:
    """Frozen batch: composed package still drives validation."""

    def test_composed_resolver_validates_link_next_page(self) -> None:
        resolver = OntologyResolver(
            package=compose_ontology_packages(
                [_bundled_package(), _parse_package(_stratum_package())]
            )
        )
        result = resolver.validate_edit(
            workspace_id="ws-composed",
            operation="link_next_page",
            document_id="doc-composed",
            page_node_ids=("page-1", "page-2", "page-3"),
            source_cluster_id="cluster-composed",
            page_number_map={"page-1": 1, "page-2": 2, "page-3": 3},
        )
        assert result.valid is True, result.errors
        assert len(result.proposed_mutations) == 2
        assert all(
            mutation["relation"] == "next_page"
            for mutation in result.proposed_mutations
        )


if __name__ == "__main__":  # pragma: no cover - manual invocation
    raise SystemExit(pytest.main([__file__, "-v", "-p", "no:cacheprovider"]))
