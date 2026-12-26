"""Frozen tests for ontology-driven document_edit MCP tool.

These tests verify step 2-4 of the ADR rollout (resolver, store, tool).
Each test is self-contained and documents the expected behavior.
"""

from __future__ import annotations

import tempfile
from pathlib import Path
from typing import cast

import pytest

from kogwistar_llm_wiki.ontology.resolver import (
    EditValidationResult,
    OntologyResolver,
)
from kogwistar_llm_wiki.agent.document_edit_tools import (
    AgentDocumentEditToolsMixin,
    DocumentEditProposal,
    DocumentEditStore,
    build_document_edit_proposal,
    compute_document_edit_digest,
)


class TestDocumentEditTool:
    """Frozen batch of tests for document_edit MCP tool."""

    def test_document_edit_store_write_and_read(self, tmp_path: Path) -> None:
        """DocumentEditStore persists proposals and can read them back."""
        store = DocumentEditStore(tmp_path)
        resolver = OntologyResolver.load_from_file()

        validation = EditValidationResult(
            valid=True,
            errors=(),
            proposed_mutations=(),
            source_cluster_id="cluster-123",
        )

        proposal = build_document_edit_proposal(
            workspace_id="ws-test",
            operation="mark_same_document",
            document_id="doc-abc",
            page_node_ids=("node-1", "node-2", "node-3"),
            source_cluster_id="cluster-123",
            validation=validation,
        )

        store.write(proposal)
        read_back = store.read("ws-test")

        assert read_back is not None
        assert "mark_same_document:doc-abc" in read_back
        assert read_back["mark_same_document:doc-abc"].valid is True
        assert read_back["mark_same_document:doc-abc"].source_cluster_id == "cluster-123"

    def test_document_edit_store_clear(self, tmp_path: Path) -> None:
        """DocumentEditStore clear removes workspace data."""
        store = DocumentEditStore(tmp_path)

        validation = EditValidationResult(valid=True, errors=(), proposed_mutations=(), source_cluster_id="c1")
        proposal = build_document_edit_proposal(
            workspace_id="ws-clear",
            operation="mark_same_document",
            document_id="doc-x",
            page_node_ids=("n1",),
            source_cluster_id="c1",
            validation=validation,
        )

        store.write(proposal)
        assert store.read("ws-clear") is not None

        store.clear("ws-clear")
        assert store.read("ws-clear") is None

    def test_document_edit_validation_valid_operation(
        self, tmp_path: Path
    ) -> None:
        """Valid operations pass validation."""
        resolver = OntologyResolver.load_from_file()

        result = resolver.validate_edit(
            workspace_id="ws-test",
            operation="mark_same_document",
            document_id="doc-123",
            page_node_ids=("node-a", "node-b"),
            source_cluster_id="cluster-xyz",
            page_number_map={"node-a": 1, "node-b": 2},
        )

        assert result.valid is True
        assert result.errors == ()

    def test_document_edit_validation_unknown_operation(
        self, tmp_path: Path
    ) -> None:
        """Unknown operations are rejected."""
        resolver = OntologyResolver.load_from_file()

        result = resolver.validate_edit(
            workspace_id="ws-test",
            operation="invalid_op",
            document_id="doc-123",
            page_node_ids=("node-a",),
            source_cluster_id="cluster-xyz",
        )

        assert result.valid is False
        assert "unknown_operation:invalid_op" in result.errors

    def test_document_edit_validation_empty_page_node_ids(
        self, tmp_path: Path
    ) -> None:
        """Empty page_node_ids are rejected."""
        resolver = OntologyResolver.load_from_file()

        result = resolver.validate_edit(
            workspace_id="ws-test",
            operation="mark_same_document",
            document_id="doc-123",
            page_node_ids=(),
            source_cluster_id="cluster-xyz",
        )

        assert result.valid is False
        assert "empty_page_node_ids" in result.errors

    def test_document_edit_proposal_digest(
        self, tmp_path: Path
    ) -> None:
        """Proposal digest is stable and unique per content."""
        digest1 = compute_document_edit_digest(
            workspace_id="ws-1",
            operation="mark_same_document",
            document_id="doc-a",
            page_node_ids=("n1", "n2"),
            source_cluster_id="c-1",
        )

        digest2 = compute_document_edit_digest(
            workspace_id="ws-1",
            operation="mark_same_document",
            document_id="doc-a",
            page_node_ids=("n1", "n2"),
            source_cluster_id="c-1",
        )

        assert digest1 == digest2
        assert digest1.startswith("sha256:")


class TestDocumentEditToolWithResolver:
    """Tests that require OntologyResolver from file."""

    @pytest.fixture
    def resolver(self) -> OntologyResolver:
        return OntologyResolver.load_from_file()

    def test_resolver_validates_page_number_linking(
        self, resolver: OntologyResolver
    ) -> None:
        """next_page operation creates proper edge mutations."""
        result = resolver.validate_edit(
            workspace_id="ws-test",
            operation="link_next_page",
            document_id="doc-multi",
            page_node_ids=("page-1", "page-2", "page-3"),
            source_cluster_id="cluster-multi",
            page_number_map={"page-1": 1, "page-2": 2, "page-3": 3},
        )

        assert result.valid is True
        assert len(result.proposed_mutations) == 2
        assert result.proposed_mutations[0]["relation"] == "next_page"
        assert result.proposed_mutations[1]["relation"] == "next_page"

    def test_resolver_next_page_requires_multiple_nodes(
        self, resolver: OntologyResolver
    ) -> None:
        """next_page with single node is rejected."""
        result = resolver.validate_edit(
            workspace_id="ws-test",
            operation="link_next_page",
            document_id="doc-single",
            page_node_ids=("page-1",),
        )

        assert result.valid is False
        assert "next_page_requires_at_least_two_nodes" in result.errors

    def test_resolver_document_group_creation(
        self, resolver: OntologyResolver
    ) -> None:
        """mark_same_document creates valid mutations."""
        result = resolver.validate_edit(
            workspace_id="ws-test",
            operation="mark_same_document",
            document_id="doc-new",
            page_node_ids=("node-x", "node-y"),
            source_cluster_id="cluster-new",
        )

        assert result.valid is True
        assert result.source_cluster_id == "cluster-new"
