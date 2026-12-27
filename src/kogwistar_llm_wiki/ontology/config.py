"""Configurable + composable ontology package selection for document_edit.

Selection priority (highest first), mirrored by the Rust port
``DocumentEditResolver::load_with_selection``:

1. ``explicit_path`` argument (a package JSON or a selection config JSON)
2. Per-workspace config ``<data_dir>/ontology/<workspace_id>.json``
3. ``LLM_WIKI_ONTOLOGY_PATHS`` environment variable (``os.pathsep``
   separated; multiple entries compose)
4. Bundled ``page_document_assembler.json``

A *selection config* is a JSON object ``{"packages": ["a.json", ...]}``
(or ``{"path": "a.json"}``); relative entries resolve against the config
file's directory. A plain package JSON (carrying ``classes``) is accepted
anywhere a path is expected.

Composition note (core-reuse decision, per AGENTS.md): kogwistar core
provides ``kogwistar.ontology.composition.compose_ontology_packages`` for
the core v1 Pydantic schema (``ontology_id``, string versions, descriptor
unions with ``descriptor_id``, edge roles with ``allowed_class_ids``).
The app-level flat package format used here is deliberately
schema-incompatible with core v1 (int version, ``content_digest``
tamper-gate, ``allowed_source_roles``/``allowed_target_roles`` edge
shapes) and is kept self-contained so the ontology package stays
vendorable into a separate repo. Bridging the two schemas would add a
translation layer in both Python and Rust while putting the frozen
digest contract at risk, so composition is implemented at the app level
over the flat format.
"""

from __future__ import annotations

import json
import logging
import os
from collections.abc import Mapping, Sequence
from pathlib import Path
from typing import Any

from .resolver import (
    _ONTOLOGY_PATH,
    _package_content_digest,
    _parse_ontology_package,
    OntologyClassDescriptor,
    OntologyEdgeShapeDescriptor,
    OntologyEndpointResolution,
    OntologyPackage,
    OntologyRelationDescriptor,
    OntologyResolver,
)

logger = logging.getLogger(__name__)

#: Environment variable naming ontology package / selection config paths.
ONTOLOGY_PATHS_ENV_VAR = "LLM_WIKI_ONTOLOGY_PATHS"

#: The bundled default package shipped with the wheel.
BUNDLED_ONTOLOGY_PACKAGE_PATH: Path = _ONTOLOGY_PATH


def _read_json_object(path: Path) -> dict[str, Any]:
    if not path.is_file():
        raise FileNotFoundError(f"ontology_package_missing:{path}")
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        raise ValueError(f"invalid_ontology_package:{path}") from exc
    if not isinstance(raw, dict):
        raise ValueError(f"invalid_ontology_package:{path}")
    return raw


def _is_selection_config(raw: Mapping[str, Any]) -> bool:
    return "packages" in raw or "path" in raw


def _selection_config_package_paths(
    raw: Mapping[str, Any], config_path: Path
) -> list[Path]:
    entries: Any = raw.get("packages")
    if entries is None:
        entries = [raw.get("path")]
    if (
        not isinstance(entries, list)
        or not entries
        or not all(isinstance(entry, str) and entry.strip() for entry in entries)
    ):
        raise ValueError(f"invalid_ontology_selection_config:{config_path}")
    base = config_path.parent
    paths: list[Path] = []
    for entry in entries:
        candidate = Path(entry)
        paths.append(candidate if candidate.is_absolute() else base / candidate)
    return paths


def expand_selection_path(path: Path) -> list[Path]:
    """Expand one path into package paths (selection configs expand)."""
    raw = _read_json_object(path)
    if _is_selection_config(raw):
        return _selection_config_package_paths(raw, path)
    return [path]


def load_ontology_packages(paths: Sequence[Path | str]) -> list[OntologyPackage]:
    """Load and digest-verify each package JSON at ``paths``."""
    packages: list[OntologyPackage] = []
    for entry in paths:
        path = Path(entry)
        raw = _read_json_object(path)
        package = _parse_ontology_package(raw)
        if not package.verify_digest():
            raise ValueError(
                f"ontology_package_digest_mismatch:{package.name}:{path}"
            )
        packages.append(package)
    return packages


def compose_ontology_packages(
    packages: Sequence[OntologyPackage],
) -> OntologyPackage:
    """Deterministically merge ontology packages into one composed package.

    Mirrored by the Rust port ``compose_packages``. Identical duplicate
    class/relation/edge-shape definitions dedupe; the same name with a
    conflicting definition raises
    ``ValueError("ontology_composition_conflict:<kind>:<name>")``.
    The composed package carries a fresh self-consistent ``content_digest``
    (each member was digest-verified at load time).
    """
    if not packages:
        raise ValueError("ontology_composition_requires_at_least_one_package")
    if len(packages) == 1:
        return packages[0]

    classes: list[OntologyClassDescriptor] = []
    class_index: dict[str, OntologyClassDescriptor] = {}
    relations: list[OntologyRelationDescriptor] = []
    relation_index: dict[str, OntologyRelationDescriptor] = {}
    edge_shapes: list[OntologyEdgeShapeDescriptor] = []
    edge_shape_index: dict[str, OntologyEdgeShapeDescriptor] = {}
    endpoint_resolution: OntologyEndpointResolution | None = None
    for package in packages:
        if package.endpoint_resolution is not None:
            if endpoint_resolution is None:
                endpoint_resolution = package.endpoint_resolution
            elif endpoint_resolution != package.endpoint_resolution:
                raise ValueError(
                    "ontology_composition_conflict:endpoint_resolution"
                )
        for descriptor in package.classes:
            existing = class_index.get(descriptor.name)
            if existing is None:
                class_index[descriptor.name] = descriptor
                classes.append(descriptor)
            elif existing != descriptor:
                raise ValueError(
                    f"ontology_composition_conflict:class:{descriptor.name}"
                )
        for descriptor in package.relations:
            existing = relation_index.get(descriptor.name)
            if existing is None:
                relation_index[descriptor.name] = descriptor
                relations.append(descriptor)
            elif existing != descriptor:
                raise ValueError(
                    f"ontology_composition_conflict:relation:{descriptor.name}"
                )
        for descriptor in package.edge_shapes:
            existing = edge_shape_index.get(descriptor.relation)
            if existing is None:
                edge_shape_index[descriptor.relation] = descriptor
                edge_shapes.append(descriptor)
            elif existing != descriptor:
                if (
                    existing.allowed_source_roles == descriptor.allowed_source_roles
                    and existing.allowed_target_roles == descriptor.allowed_target_roles
                ):
                    # Same roles, differing endpoint cardinality bounds: the
                    # typed code from ADR
                    # doc/adr_cross_namespace_document_edit.md D5 so callers
                    # can distinguish cardinality conflicts from role
                    # conflicts. Mirrored by the Rust port ``compose_packages``.
                    raise ValueError(
                        f"edge_cardinality_conflict:{descriptor.relation}"
                    )
                raise ValueError(
                    f"ontology_composition_conflict:edge_shape:{descriptor.relation}"
                )

    kwargs: dict[str, Any] = {
        "version": max(package.version for package in packages),
        "name": "+".join(
            sorted({package.name for package in packages if package.name})
        ),
        "description": " | ".join(
            package.description for package in packages if package.description
        ),
        "classes": tuple(classes),
        "relations": tuple(relations),
        "edge_shapes": tuple(edge_shapes),
        "endpoint_resolution": endpoint_resolution,
    }
    draft = OntologyPackage(**kwargs, content_digest="")
    return OntologyPackage(**kwargs, content_digest=_package_content_digest(draft))


def _resolve_selection_paths(
    workspace_id: str | None,
    data_dir: str | None,
    explicit_path: str | Path | None,
) -> list[Path] | None:
    """Return the selected package paths, or None for the bundled default."""
    if explicit_path:
        return expand_selection_path(Path(explicit_path))
    if workspace_id and data_dir:
        config_path = Path(data_dir) / "ontology" / f"{workspace_id}.json"
        if config_path.is_file():
            return expand_selection_path(config_path)
    env_value = os.environ.get(ONTOLOGY_PATHS_ENV_VAR, "")
    entries = [
        entry.strip() for entry in env_value.split(os.pathsep) if entry.strip()
    ]
    if entries:
        paths: list[Path] = []
        for entry in entries:
            paths.extend(expand_selection_path(Path(entry)))
        return paths
    return None


def load_ontology_resolver(
    workspace_id: str | None = None,
    data_dir: str | None = None,
    explicit_path: str | Path | None = None,
) -> OntologyResolver:
    """Build an :class:`OntologyResolver` from the selection priority chain.

    With no configuration this loads the bundled page-document-assembler
    package exactly as ``OntologyResolver.load_from_file()`` did, so all
    existing deployments are unchanged.
    """
    paths = _resolve_selection_paths(workspace_id, data_dir, explicit_path)
    if paths is None:
        logger.info("ontology selection: bundled default package")
        return OntologyResolver.load_from_file()
    packages = load_ontology_packages(paths)
    package = compose_ontology_packages(packages)
    logger.info(
        "ontology selection: %d package(s) -> %s", len(packages), package.name
    )
    return OntologyResolver(package=package)


__all__ = [
    "BUNDLED_ONTOLOGY_PACKAGE_PATH",
    "ONTOLOGY_PATHS_ENV_VAR",
    "compose_ontology_packages",
    "expand_selection_path",
    "load_ontology_packages",
    "load_ontology_resolver",
]
