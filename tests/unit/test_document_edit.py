"""Frozen tests for ontology-driven document_edit MCP tool.

These tests verify step 2-4 of the ADR rollout (resolver, store, tool).
Each test is self-contained and documents the expected behavior.
"""

from __future__ import annotations

from pathlib import Path

import pytest

from kogwistar.engine_core.models import Grounding, Node, Span
from kogwistar_llm_wiki.agent.document_edit_apply import apply_document_edit
from kogwistar_llm_wiki.ontology.resolver import (
    EditValidationResult,
    OntologyResolver,
    CitedSpan,
)
from kogwistar_llm_wiki.configuration.workspace import WorkspaceNamespaces
from kogwistar_llm_wiki.utils import _temporary_namespace
from kogwistar_llm_wiki.agent.document_edit_tools import (
    AgentDocumentEditToolsMixin,
    DocumentEditStore,
    build_document_edit_proposal,
    compute_document_edit_digest,
)


class TestDocumentEditTool:
    """Frozen batch of tests for document_edit MCP tool."""

    def test_document_edit_store_write_and_read(self, tmp_path: Path) -> None:
        """DocumentEditStore persists proposals and can read them back."""
        store = DocumentEditStore(tmp_path)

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
        assert read_back["mark_same_document:doc-abc"].validation.valid is True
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
        """mark_same_document creates an append-only document-group topology."""
        result = resolver.validate_edit(
            workspace_id="ws-test",
            operation="mark_same_document",
            document_id="doc-new",
            page_node_ids=("node-x", "node-y"),
            source_cluster_id="cluster-new",
        )

        assert result.valid is True
        assert result.source_cluster_id == "cluster-new"
        operations = {
            str(mutation.get("operation"))
            for mutation in result.proposed_mutations
        }
        assert operations == {"add_node", "add_edge", "document_group"}
        assert not any(
            mutation.get("operation") == "set_source_cluster_id"
            for mutation in result.proposed_mutations
        )
        group_nodes = [
            mutation["node"]
            for mutation in result.proposed_mutations
            if mutation.get("operation") == "add_node"
            and mutation.get("node_class") == "document_group"
        ]
        assert len(group_nodes) == 1
        assert group_nodes[0]["node_id"].startswith("ws:ws-test:node:document_group:")
        membership_edges = [
            mutation
            for mutation in result.proposed_mutations
            if mutation.get("operation") == "add_edge"
            and mutation.get("relation") == "member_of_document"
        ]
        assert [edge["source_id"] for edge in membership_edges] == ["node-x", "node-y"]
        assert all(
            edge["target_id"] == group_nodes[0]["node_id"]
            for edge in membership_edges
        )

    def test_resolver_split_and_recluster_do_not_mutate_pages(
        self, resolver: OntologyResolver
    ) -> None:
        """Split/recluster use append-only groups instead of page edits."""
        for operation, source_cluster_id in (
            ("split_document", None),
            ("recluster", "cluster-next"),
        ):
            result = resolver.validate_edit(
                workspace_id="ws-test",
                operation=operation,
                document_id="doc-split",
                page_node_ids=("page-1", "page-2"),
                source_cluster_id=source_cluster_id,
            )

            assert result.valid is True
            assert not any(
                mutation.get("operation")
                in {"set_source_cluster_id", "clear_source_cluster_id"}
                for mutation in result.proposed_mutations
            )
            assert any(
                mutation.get("operation") == "add_node"
                and mutation.get("node_class") == "document_group"
                for mutation in result.proposed_mutations
            )

    def test_server_wiring_passes_document_edit_dependencies(self) -> None:
        """Both MCP server constructors wire the store and ontology resolver.

        Approved contract change (configurable + composable ontology
        selection): the resolver is now built through
        ``ontology.config.load_ontology_resolver`` instead of the direct
        ``OntologyResolver.load_from_file()`` call, so deployments can select
        or compose ontology packages without code changes.
        """
        import inspect

        from kogwistar_llm_wiki.cli import server_commands

        for function_name in ("serve_combined", "mcp"):
            source = inspect.getsource(getattr(server_commands, function_name))
            assert "document_edit_store=DocumentEditStore(" in source
            assert "ontology_resolver=load_ontology_resolver(" in source


_TOPOLOGY_CONTENT = (
    "Integration Overview\n"
    "The MagicCube marker sentence is unique here.\n"
    "Trailing prose that does not repeat the marker.\n"
)
_TOPOLOGY_EXCERPT = "The MagicCube marker sentence is unique here."
_TOPOLOGY_START = _TOPOLOGY_CONTENT.index(_TOPOLOGY_EXCERPT)


class TestTopologyOntologySpanResolution:
    """Frozen batch for the topology ontology fix: curated topic/claim
    edits must resolve cited spans through the borrowed kg-doc-parser
    resolution pipeline (authoritative offsets -> exact -> fuzzy) with
    core Span offset semantics (exclusive end_char, rehydrated excerpt).
    """

    @pytest.fixture
    def resolver(self) -> OntologyResolver:
        return OntologyResolver.load_from_file()

    def _topic_link(self, resolver: OntologyResolver, **overrides: object) -> EditValidationResult:
        kwargs: dict[str, object] = {
            "workspace_id": "ws-topology",
            "operation": "assert_topic_link",
            "topic_node_id": "topic-1",
            "topic": "magic cube taxonomy",
            "source_cluster_id": "cluster-topology",
            "cited_spans": {
                "page-1": CitedSpan(doc_id="doc-1", excerpt=_TOPOLOGY_EXCERPT)
            },
            "source_texts": {"page-1": _TOPOLOGY_CONTENT},
        }
        kwargs.update(overrides)
        return resolver.validate_edit(**kwargs)  # type: ignore[arg-type]

    def test_apply_topic_link_grounds_created_node(
        self, resolver: OntologyResolver, pipeline
    ) -> None:
        """Canonical apply writes the cited span onto the created node."""
        workspace_id = "ws-apply-topic"
        topic_node_id = f"ws:{workspace_id}:node:topic-1"
        result = self._topic_link(resolver, topic_node_id=topic_node_id)
        proposal = build_document_edit_proposal(
            workspace_id=workspace_id,
            operation="assert_topic_link",
            document_id="doc-1",
            page_node_ids=("page-1",),
            source_cluster_id="cluster-topology",
            topic_node_id=topic_node_id,
            validation=result,
        )
        namespaces = WorkspaceNamespaces(workspace_id)
        page_node = Node(
            id="page-1",
            label="Page 1",
            type="entity",
            summary="source page",
            mentions=[Grounding(spans=[Span(
                doc_id="doc-1",
                start_char=0,
                end_char=1,
                excerpt="<",
                document_page_url="",
                collection_page_url="",
                insertion_method="test",
            )])],
            metadata={"workspace_id": workspace_id},
        )
        with _temporary_namespace(pipeline.engines.kg, namespaces.source_space):
            pipeline.engines.kg.write.add_node(page_node)

        apply_result = apply_document_edit(pipeline.engines, proposal)
        assert apply_result["applied"] is True, apply_result
        with _temporary_namespace(pipeline.engines.kg, namespaces.curated_kg_space):
            persisted = pipeline.engines.kg.read.get_nodes(ids=[topic_node_id], limit=1)
        assert len(persisted) == 1
        span = persisted[0].mentions[0].spans[0]
        assert span.doc_id == "doc-1"
        assert span.start_char == _TOPOLOGY_START
        assert span.end_char == _TOPOLOGY_START + len(_TOPOLOGY_EXCERPT)
        assert span.excerpt == _TOPOLOGY_EXCERPT
        assert span.verification is not None
        assert span.verification.is_verified is True

    def test_topic_link_resolves_exact_span(self, resolver: OntologyResolver) -> None:
        """A unique exact excerpt resolves without offsets and rehydrates."""
        result = self._topic_link(resolver)

        assert result.valid is True, result.errors
        add_nodes = [m for m in result.proposed_mutations if m["operation"] == "add_node"]
        add_edges = [m for m in result.proposed_mutations if m["operation"] == "add_edge"]
        assert len(add_nodes) == 1
        assert add_nodes[0]["node_class"] == "topic_node"
        assert len(add_edges) == 1
        edge = add_edges[0]
        assert edge["relation"] == "cites_span"
        assert edge["source_id"] == "topic-1"
        assert edge["target_id"] == "page-1"
        assert edge["source_role"] == "topic_node"
        assert edge["target_role"] == "src"
        span = edge["span"]
        assert span["excerpt"] == _TOPOLOGY_EXCERPT
        assert span["start_char"] == _TOPOLOGY_START
        # Core Span semantics: end_char is exclusive.
        assert span["end_char"] == _TOPOLOGY_START + len(_TOPOLOGY_EXCERPT)
        assert span["doc_id"] == "doc-1"
        assert span["pointer_scope"] == "aggregate"
        assert span["repair_method"] == "exact"

    def test_topic_node_mutation_carries_resolved_span(
        self, resolver: OntologyResolver
    ) -> None:
        """A created topic node has its own real grounding span."""
        result = self._topic_link(resolver)

        assert result.valid is True, result.errors
        node_mutation = next(
            mutation
            for mutation in result.proposed_mutations
            if mutation["operation"] == "add_node"
        )
        assert node_mutation["spans"][0]["doc_id"] == "doc-1"
        assert node_mutation["spans"][0]["excerpt"] == _TOPOLOGY_EXCERPT
        assert node_mutation["spans"][0]["start_char"] == _TOPOLOGY_START
        assert node_mutation["spans"][0]["end_char"] == _TOPOLOGY_START + len(
            _TOPOLOGY_EXCERPT
        )

    def test_claim_node_mutation_carries_multiple_resolved_spans(
        self, resolver: OntologyResolver
    ) -> None:
        """A contradiction claim preserves every cited evidence span."""
        first = "The first unique claim is present here."
        second = "The second unique claim is present here."
        content = f"{first}\n{second}"
        result = self._topic_link(
            resolver,
            operation="assert_contradiction",
            topic_node_id=None,
            topic=None,
            claim_node_id="claim-1",
            claim_type="contradiction",
            cited_spans={
                "page-1": CitedSpan(doc_id="doc-1", excerpt=first),
                "page-2": CitedSpan(doc_id="doc-1", excerpt=second),
            },
            source_texts={"page-1": content, "page-2": content},
        )

        assert result.valid is True, result.errors
        node_mutation = next(
            mutation
            for mutation in result.proposed_mutations
            if mutation["operation"] == "add_node"
        )
        spans = node_mutation["spans"]
        assert [span["excerpt"] for span in spans] == [first, second]
        assert [span["start_char"] for span in spans] == [0, len(first) + 1]

    def test_topic_link_accepts_authoritative_offsets(
        self, resolver: OntologyResolver
    ) -> None:
        """Caller offsets that agree with the source slice are authoritative."""
        result = self._topic_link(
            resolver,
            cited_spans={
                "page-1": CitedSpan(
                    doc_id="doc-1",
                    excerpt=_TOPOLOGY_EXCERPT,
                    start_char=_TOPOLOGY_START,
                    end_char=_TOPOLOGY_START + len(_TOPOLOGY_EXCERPT),
                )
            },
        )

        assert result.valid is True, result.errors
        edge = next(
            m for m in result.proposed_mutations if m["operation"] == "add_edge"
        )
        assert edge["span"]["repair_method"] == "authoritative"

    def test_topic_link_rejects_ambiguous_excerpt(
        self, resolver: OntologyResolver
    ) -> None:
        """An excerpt occurring multiple times without offsets fails closed."""
        doubled = _TOPOLOGY_CONTENT + _TOPOLOGY_CONTENT
        result = self._topic_link(
            resolver,
            source_texts={"page-1": doubled},
        )

        assert result.valid is False
        assert "span_ambiguous:page-1" in result.errors

    def test_topic_link_rejects_out_of_bounds_offsets(
        self, resolver: OntologyResolver
    ) -> None:
        """Offsets beyond the source with no relocatable excerpt fail closed."""
        result = self._topic_link(
            resolver,
            cited_spans={
                "page-1": CitedSpan(
                    doc_id="doc-1",
                    excerpt="needle that does not exist",
                    start_char=9999,
                    end_char=10020,
                )
            },
        )

        assert result.valid is False
        assert "span_offsets_out_of_bounds:page-1" in result.errors

    def test_topic_link_rejects_excerpt_mismatch(
        self, resolver: OntologyResolver
    ) -> None:
        """In-bounds offsets whose slice disagrees with the excerpt fail closed
        when the excerpt cannot be relocated uniquely (strict final gate,
        mirroring kg-doc-parser pointer_source_validation_error)."""
        result = self._topic_link(
            resolver,
            cited_spans={
                "page-1": CitedSpan(
                    doc_id="doc-1",
                    excerpt=_TOPOLOGY_EXCERPT,
                    start_char=0,
                    end_char=5,
                )
            },
        )

        assert result.valid is False
        assert "span_excerpt_mismatch:page-1" in result.errors

    def test_topic_link_fuzzy_repairs_near_miss(
        self, resolver: OntologyResolver
    ) -> None:
        """A near-miss excerpt fuzzy-repairs and rehydrates the canonical slice."""
        typo = _TOPOLOGY_EXCERPT.replace("sentence", "sentance")
        result = self._topic_link(
            resolver,
            cited_spans={"page-1": CitedSpan(doc_id="doc-1", excerpt=typo)},
        )

        assert result.valid is True, result.errors
        edge = next(
            m for m in result.proposed_mutations if m["operation"] == "add_edge"
        )
        span = edge["span"]
        assert span["repair_method"] == "fuzzy"
        assert span["excerpt"] == _TOPOLOGY_EXCERPT
        assert span["start_char"] == _TOPOLOGY_START

    def test_topic_link_missing_source_text(self, resolver: OntologyResolver) -> None:
        """Citations without the owning source text fail closed."""
        result = self._topic_link(resolver, source_texts={})

        assert result.valid is False
        assert "span_source_text_missing:page-1" in result.errors

    def test_topic_link_required_fields(self, resolver: OntologyResolver) -> None:
        """Topic link requires topic_node_id, topic, and source_cluster_id."""
        result = self._topic_link(resolver, topic=None, source_cluster_id=None)

        assert result.valid is False
        assert "topic_required_for_topic_link" in result.errors
        assert "source_cluster_id_required_for_topic_link" in result.errors

    def test_contradiction_requires_two_targets(
        self, resolver: OntologyResolver
    ) -> None:
        """A contradiction claim needs at least two cited targets."""
        result = resolver.validate_edit(
            workspace_id="ws-topology",
            operation="assert_contradiction",
            claim_node_id="claim-1",
            claim_type="contradiction",
            source_cluster_id="cluster-topology",
            cited_spans={
                "page-1": CitedSpan(doc_id="doc-1", excerpt=_TOPOLOGY_EXCERPT)
            },
            source_texts={"page-1": _TOPOLOGY_CONTENT},
        )

        assert result.valid is False
        assert "contradiction_requires_at_least_two_targets" in result.errors

    def test_supports_emits_claim_node_and_edge(
        self, resolver: OntologyResolver
    ) -> None:
        """A support claim emits an analytic_claim node plus a supports edge."""
        result = resolver.validate_edit(
            workspace_id="ws-topology",
            operation="assert_supports",
            claim_node_id="claim-1",
            source_cluster_id="cluster-topology",
            cited_spans={
                "page-1": CitedSpan(doc_id="doc-1", excerpt=_TOPOLOGY_EXCERPT)
            },
            source_texts={"page-1": _TOPOLOGY_CONTENT},
        )

        assert result.valid is True, result.errors
        add_nodes = [m for m in result.proposed_mutations if m["operation"] == "add_node"]
        add_edges = [m for m in result.proposed_mutations if m["operation"] == "add_edge"]
        assert len(add_nodes) == 1
        assert add_nodes[0]["node_class"] == "analytic_claim"
        assert add_nodes[0]["node"]["claim_type"] == "support"
        assert len(add_edges) == 1
        assert add_edges[0]["relation"] == "supports"
        assert add_edges[0]["source_role"] == "analytic_claim"
        assert add_edges[0]["target_role"] == "src"
        assert add_edges[0]["span"]["repair_method"] == "exact"


class TestDocumentEditMixinSpanForwarding:
    """The MCP mixin must forward span-bearing arguments to the resolver."""

    def test_mixin_forwards_span_arguments(self, tmp_path: Path) -> None:
        import types

        store = DocumentEditStore(tmp_path)
        stub = types.SimpleNamespace(
            document_edit_store=store,
            ontology_resolver=OntologyResolver.load_from_file(),
        )
        response = AgentDocumentEditToolsMixin.document_edit(
            stub,
            {
                "workspace_id": "ws-mixin",
                "operation": "assert_topic_link",
                "topic_node_id": "topic-9",
                "topic": "span forwarding",
                "source_cluster_id": "cluster-mixin",
                "target_spans": {
                    "page-1": {
                        "doc_id": "doc-1",
                        "excerpt": _TOPOLOGY_EXCERPT,
                    }
                },
                "source_texts": {"page-1": _TOPOLOGY_CONTENT},
                "apply": False,
            },
        )

        assert response["valid"] is True, response["errors"]
        relations = {
            m.get("relation")
            for m in response["proposed_mutations"]
            if m["operation"] == "add_edge"
        }
        assert relations == {"cites_span"}
        saved = store.read("ws-mixin")
        assert saved is not None
        assert "assert_topic_link:all" in saved

    def test_legacy_digest_stable_with_optional_span_params(self) -> None:
        """Adding optional topic/claim identifiers must not shift legacy digests."""
        baseline = compute_document_edit_digest(
            workspace_id="ws-1",
            operation="mark_same_document",
            document_id="doc-a",
            page_node_ids=("n1",),
            source_cluster_id="c-1",
        )
        unchanged = compute_document_edit_digest(
            workspace_id="ws-1",
            operation="mark_same_document",
            document_id="doc-a",
            page_node_ids=("n1",),
            source_cluster_id="c-1",
            topic_node_id=None,
            claim_node_id=None,
        )
        assert baseline == unchanged

    def test_cross_language_digest_constant(self) -> None:
        """The proposal digest is byte-identical to the Rust port; the
        constant is frozen against
        ``rust/crates/kogwistar-llm-wiki-port/src/document_edit.rs``."""
        digest = compute_document_edit_digest(
            workspace_id="ws-1",
            operation="mark_same_document",
            document_id="doc-a",
            page_node_ids=("n1",),
            source_cluster_id="c-1",
        )
        assert (
            digest
            == "sha256:c4f8bdcbf83c74173190e566da08d0e2ae4f737d56ae58aff0a4e799262ec36f"
        )
