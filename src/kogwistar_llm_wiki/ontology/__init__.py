"""Workspace-scoped ontology resolution for page-group document assembly.

This package provides the page-document-assembler ontology for grouping
source document pages into one logical document. It implements the
ADR_ontology_driven_document_edit.md specification.

The ontology is vendorable: the package can be extracted into a separate
repo with no API breakage.
"""

from __future__ import annotations

from .resolver import (
    CitedSpan,
    EditValidationResult,
    OntologyPackage,
    OntologyResolver,
    ResolvedSpan,
)


def load_page_document_assembler_ontology() -> OntologyPackage:
    """Load the page-document-assembler ontology from its JSON file.

    Returns an OntologyPackage that validates document edit proposals
    against the page-group semantics.
    """
    return OntologyResolver.load_from_file().package


__all__ = [
    "CitedSpan",
    "EditValidationResult",
    "OntologyPackage",
    "OntologyResolver",
    "ResolvedSpan",
    "load_page_document_assembler_ontology",
]
