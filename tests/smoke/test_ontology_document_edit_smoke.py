"""Smoke tests for ontology-driven page-group ingest and curated topology edits.

Each test doubles as a downstream reference call: it shows the minimal,
provider-free invocation sequence for one capability end to end.

1. ``test_dummy_pdf_ingests_as_pages_and_persists_global_offsets``
   Reference for ingesting a multi-page document (a dummy PDF simulated as
   form-feed-joined extracted page text) through the ``page_index`` lane and
   reading the persisted PAGE nodes back with global, ontology-consistent
   span offsets.

2. ``test_curation_topology_link_with_fuzzy_span_persists``
   Reference for curating knowledge with the page-document-assembler
   ontology: grouping real persisted page nodes, linking them with
   ``next_page`` edges, and asserting a topic link whose cited span is a
   near-miss excerpt that the pointer model fuzzy-repairs and rehydrates
   before the mutation is applied to the graph.
"""

from __future__ import annotations

import hashlib
import json
from pathlib import Path

import pytest
from types import SimpleNamespace

from kogwistar_llm_wiki.agent.document_edit_apply import apply_document_edit
from kogwistar_llm_wiki.agent.document_edit_tools import (
    AgentDocumentEditToolsMixin,
    DocumentEditStore,
    build_document_edit_proposal,
)
from kogwistar_llm_wiki.agent.gateway import AgentGateway
from kogwistar_llm_wiki.configuration.workspace import GraphSpace, WorkspaceNamespaces
from kogwistar_llm_wiki.maintenance.maintenance_patch_apply import (
    apply_maintenance_patch,
)
from kogwistar_llm_wiki.maintenance.maintenance_patches import (
    MaintenanceIntent,
    MaintenanceOperationKind,
    MaintenancePatch,
    MaintenancePatchOperation,
    MaintenanceProvenance,
    MaintenanceScope,
)
from kogwistar_llm_wiki.models import IngestPipelineRequest
from kogwistar_llm_wiki.ontology.config import (
    BUNDLED_ONTOLOGY_PACKAGE_PATH,
    load_ontology_resolver,
)
from kogwistar_llm_wiki.ontology.resolver import (
    CitedSpan,
    OntologyResolver,
    _parse_ontology_package,
)
from kogwistar_llm_wiki.ontology.resolver import (
    _package_content_digest as _resolver_package_content_digest,
)
from kogwistar_llm_wiki.utils import _temporary_namespace
from kogwistar_llm_wiki.workbench.semantic_lens import (
    SemanticLensRequest,
    SemanticLensService,
)
from kogwistar_llm_wiki.workbench.workbench_api import WorkbenchApi
from kogwistar_llm_wiki.worker import MaintenanceWorker

# A dummy PDF simulated as extracted page text: pages joined by the
# form-feed separator, with a short token ("MagicCube") repeated as the
# first line of later pages, mirroring the downstream group-document
# reproduction that motivated the global-offset rebasing fix.
_DUMMY_PDF_PAGES = [
    "Integration Overview\n"
    "This guide covers onboarding the pilot fleet.\n"
    "Review the safety checklist first.",
    "MagicCube\n"
    "MagicCube is the flagship solver module.\n"
    "Tune the tension dial before running.",
    "MagicCube Troubleshooting\n"
    "If MagicCube stalls, reset the hub and retry.\n"
    "Escalate after three failures.",
]
_DUMMY_PDF_RAW_TEXT = "\f".join(_DUMMY_PDF_PAGES)


def _page_global_starts() -> dict[int, int]:
    """Return the 1-indexed page number -> global start offset map."""
    starts: dict[int, int] = {}
    running = 0
    for number, page in enumerate(_DUMMY_PDF_PAGES, start=1):
        starts[number] = running
        running += len(page) + 1  # +1 for the inter-page form feed
    return starts


def _ingest_dummy_pdf(pipeline, workspace_id: str):
    """Ingest the dummy PDF and return (artifacts, revision, source nodes)."""
    request = IngestPipelineRequest(
        workspace_id=workspace_id,
        source_uri=f"file:///smoke/{workspace_id}/dummy.pdf",
        title="Dummy PDF Smoke",
        raw_text=_DUMMY_PDF_RAW_TEXT,
        source_format="text",
        parser_mode="heuristic",
        parser_lane="page_index",
    )
    artifacts = pipeline.run(request)
    assert artifacts.source_document_id
    revision = pipeline.source_revision(
        request=request,
        source_document_id=artifacts.source_document_id,
    )
    namespaces = WorkspaceNamespaces(workspace_id)
    with _temporary_namespace(pipeline.engines.kg, namespaces.source_space):
        source_nodes = pipeline.engines.kg.read.get_nodes(
            where={
                "doc_id": revision.revision_document_id,
                "graph_space": "source",
            }
        )
    return artifacts, revision, source_nodes


def _page_nodes_by_number(source_nodes) -> dict[int, object]:
    """Map persisted PAGE node page numbers to their graph nodes."""
    by_number: dict[int, object] = {}
    for node in source_nodes:
        metadata = dict(node.metadata or {})
        if metadata.get("semantic_node_type") != "PAGE":
            continue
        spans = node.mentions[0].spans
        assert len(spans) == 1
        by_number[int(spans[0].page_number)] = node
    return by_number


def test_dummy_pdf_ingests_as_pages_and_persists_global_offsets(pipeline) -> None:
    """A dummy PDF ingests as one PAGE node per form-feed page.

    Downstream reference: build an ``IngestPipelineRequest`` whose
    ``raw_text`` is the PDF's extracted text with pages joined by ``\\f``,
    run the pipeline on the default ``page_index`` lane, then read the
    persisted source nodes back under the workspace ``source`` namespace.
    Every PAGE node carries one span with the real page number, a global
    (not page-local) start offset, an exclusive end, and its source
    cluster id.
    """
    workspace_id = "smoke-pdf-pages"
    artifacts, revision, source_nodes = _ingest_dummy_pdf(pipeline, workspace_id)

    assert source_nodes, "the dummy PDF must persist source nodes"
    assert all(
        node.metadata.get("source_document_id") == artifacts.source_document_id
        for node in source_nodes
    )

    pages = _page_nodes_by_number(source_nodes)
    assert sorted(pages) == [1, 2, 3], "one PAGE node per form-feed page"

    starts = _page_global_starts()
    for page_number, page_text in enumerate(_DUMMY_PDF_PAGES, start=1):
        node = pages[page_number]
        span = node.mentions[0].spans[0]
        assert span.doc_id == revision.revision_document_id
        assert span.page_number == page_number
        # Global offsets, not page-local: page 2 starts at len(page 1) + 1.
        assert span.start_char == starts[page_number]
        # Core Span semantics: end_char is exclusive.
        assert span.end_char == starts[page_number] + len(page_text)
        assert span.excerpt == page_text
        assert span.source_cluster_id

    # Regression guard for the reported page-local-offset bug: the page-2
    # span must not claim start_char 0 (page 1's text) at global offset 0.
    page_two_span = pages[2].mentions[0].spans[0]
    assert page_two_span.start_char > 0
    assert _DUMMY_PDF_RAW_TEXT[page_two_span.start_char : page_two_span.end_char] == (
        _DUMMY_PDF_PAGES[1]
    )


def test_curation_topology_link_with_fuzzy_span_persists(pipeline) -> None:
    """Curate a topic link over real persisted page nodes with fuzzy offsets.

    Downstream reference: after ingesting, use the persisted PAGE node ids
    as ``page_node_ids`` for ``mark_same_document`` and ``link_next_page``,
    then assert a topic link whose cited excerpt is a near miss. The
    ontology resolver resolves it through the kg-doc-parser-borrowed span
    ladder (authoritative offsets -> exact -> fuzzy repair), and the
    resolved span is applied to the graph as a grounded edge through
    ``apply_maintenance_patch``.
    """
    workspace_id = "smoke-curation"
    artifacts, revision, source_nodes = _ingest_dummy_pdf(pipeline, workspace_id)

    pages = _page_nodes_by_number(source_nodes)
    assert sorted(pages) == [1, 2, 3]
    page_node_ids = tuple(pages[number].id for number in (1, 2, 3))
    page_number_map = {
        node_id: number for number, node_id in zip((1, 2, 3), page_node_ids, strict=True)
    }
    doc_id = revision.revision_document_id

    resolver = OntologyResolver.load_from_file()

    # 1. Group the real page nodes into one logical document.
    grouped = resolver.validate_edit(
        workspace_id=workspace_id,
        operation="mark_same_document",
        document_id=doc_id,
        page_node_ids=page_node_ids,
        source_cluster_id="cluster:dummy-pdf-manual",
    )
    assert grouped.valid is True, grouped.errors
    build_document_edit_proposal(
        workspace_id=workspace_id,
        operation="mark_same_document",
        document_id=doc_id,
        page_node_ids=page_node_ids,
        source_cluster_id="cluster:dummy-pdf-manual",
        validation=grouped,
    )

    # 2. Chain the pages with next_page edges in page order.
    chained = resolver.validate_edit(
        workspace_id=workspace_id,
        operation="link_next_page",
        document_id=doc_id,
        page_node_ids=page_node_ids,
        page_number_map=page_number_map,
    )
    assert chained.valid is True, chained.errors
    next_page_edges = [
        mutation
        for mutation in chained.proposed_mutations
        if mutation["operation"] == "add_edge" and mutation["relation"] == "next_page"
    ]
    assert [(edge["source_id"], edge["target_id"]) for edge in next_page_edges] == [
        (page_node_ids[0], page_node_ids[1]),
        (page_node_ids[1], page_node_ids[2]),
    ]

    # 3. Curate a topic link whose cited excerpt is a near miss. The exact
    #    excerpt appears once; the citation substitutes a character
    #    ("solvr"), so only the fuzzy rung of the span ladder can resolve
    #    it. The fuzzy window trims to its non-whitespace extent, so the
    #    rehydrated slice is a true source prefix of the canonical line
    #    anchored at the phrase start (possibly a couple of characters
    #    short of a full-sentence citation); the smoke asserts the
    #    pointer contract, not the scorer's window-width internals.
    page_two_heading = next(
        node
        for node in source_nodes
        if dict(node.metadata or {}).get("semantic_node_type") == "HEADING_TEXT"
        and node.mentions[0].spans[0].page_number == 2
    )
    canonical_excerpt = "MagicCube is the flagship solver module"
    near_miss = "MagicCube is the flagship solvr module"
    assert _DUMMY_PDF_RAW_TEXT.count(canonical_excerpt) == 1
    assert near_miss not in _DUMMY_PDF_RAW_TEXT

    topic_linked = resolver.validate_edit(
        workspace_id=workspace_id,
        operation="assert_topic_link",
        document_id=doc_id,
        source_cluster_id="cluster:dummy-pdf-manual",
        topic_node_id="ws:smoke-curation:node:topic-magiccube",
        topic="magic cube taxonomy",
        cited_spans={
            page_two_heading.id: CitedSpan(
                doc_id=doc_id,
                excerpt=near_miss,
                source_cluster_id=page_two_heading.mentions[0].spans[0].source_cluster_id,
            )
        },
        source_texts={page_two_heading.id: _DUMMY_PDF_RAW_TEXT},
        # Aggregate scope: offsets are global positions in the combined
        # document, anchored at the cited page's global start.
        origin_starts={page_two_heading.id: _page_global_starts()[2]},
    )
    assert topic_linked.valid is True, topic_linked.errors
    cite_edge = next(
        mutation
        for mutation in topic_linked.proposed_mutations
        if mutation["operation"] == "add_edge"
    )
    span = cite_edge["span"]
    assert span["repair_method"] == "fuzzy"
    expected_start = _DUMMY_PDF_RAW_TEXT.index(canonical_excerpt)
    # The fuzzy repair anchored at the true phrase start, not a stray hit.
    assert span["start_char"] == expected_start
    # Pointer model: the excerpt is rehydrated from the source at exactly
    # the returned offsets (end_char exclusive).
    assert span["excerpt"] == _DUMMY_PDF_RAW_TEXT[
        span["start_char"] : span["end_char"]
    ]
    assert canonical_excerpt.startswith(span["excerpt"])
    assert len(span["excerpt"]) >= len(canonical_excerpt) - 2
    assert span["pointer_scope"] == "aggregate"
    assert span["doc_id"] == doc_id

    # 4. Apply the curated topology to the graph through the canonical
    #    maintenance patch applier and read it back.
    engine = pipeline.engines.kg
    namespaces = WorkspaceNamespaces(workspace_id)
    resolved_excerpt = span["excerpt"]
    resolved_start = span["start_char"]
    resolved_end = span["end_char"]
    provenance = MaintenanceProvenance(
        source_document_id=doc_id,
        source_pointers=[
            {
                "doc_id": doc_id,
                "start_char": resolved_start,
                "end_char": resolved_end,
                "excerpt": resolved_excerpt,
                "source_cluster_id": span["source_cluster_id"],
            }
        ],
        maintenance_run_id="smoke-curation-run",
        confidence=0.9,
    )
    # A curated topology edge grounds a derived analytic node in one source
    # document, so it uses the DERIVE_ENTITY intent; the cross-link intents
    # would additionally demand two-sided multi-document evidence.
    patch = MaintenancePatch(
        patch_id="patch-smoke-curation",
        intent=MaintenanceIntent.DERIVE_ENTITY,
        scope=MaintenanceScope(workspace_id=workspace_id),
        operations=[
            MaintenancePatchOperation(
                operation_id="op-topic-node",
                kind=MaintenanceOperationKind.ADD_NODE,
                node_id=cite_edge["source_id"],
                label="magic cube taxonomy",
                node_type="topic_node",
                properties={"topic": "magic cube taxonomy"},
                provenance=provenance,
            ),
            MaintenancePatchOperation(
                operation_id="op-cites-span",
                kind=MaintenanceOperationKind.ADD_EDGE,
                edge_id="ws:smoke-curation:edge:cites-magiccube",
                from_node_id=cite_edge["source_id"],
                to_node_id=cite_edge["target_id"],
                relation=cite_edge["relation"],
                provenance=provenance,
            ),
        ],
    )
    # The applier writes under the ambient namespace by design; production
    # reaches it through apply_maintenance_patch_for_scope, which opens the
    # workspace's curated space first. Mirror that here so the write and the
    # read-back below land in the same graph space.
    with _temporary_namespace(engine, namespaces.curated_kg_space):
        result = apply_maintenance_patch(
            engine,
            patch,
            namespace_prefix=f"ws:{workspace_id}:",
        )
        assert result.status.value == "applied", result.validation.model_dump()
        persisted_edges = engine.read.get_edges(
            ids=["ws:smoke-curation:edge:cites-magiccube"]
        )
        persisted_topic = engine.read.get_nodes(ids=[cite_edge["source_id"]])
    assert len(persisted_edges) == 1
    assert len(persisted_topic) == 1
    persisted_edge = persisted_edges[0]
    persisted_spans = list(persisted_edge.iter_span())
    assert len(persisted_spans) == 1
    # The grounded edge carries the resolver's span verbatim.
    assert persisted_spans[0].excerpt == resolved_excerpt
    assert persisted_spans[0].start_char == resolved_start
    assert persisted_spans[0].end_char == resolved_end
    assert (
        persisted_spans[0].source_cluster_id
        == page_two_heading.mentions[0].spans[0].source_cluster_id
    )


def _package_content_digest(package: dict) -> str:
    """Mirror of the frozen ontology digest normalization (see resolver)."""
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


def _write_stratum_package(path: Path) -> Path:
    """Write the test-only 'building strata' mini package to ``path``."""
    package = {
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
    package["content_digest"] = _package_content_digest(package)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(package, indent=2), encoding="utf-8")
    return path


def test_document_edit_applies_from_composed_ontology(pipeline, tmp_path) -> None:
    """Reference: compose a deployment-specific ontology package.

    Downstream reference: a selection config listing the bundled
    page-document-assembler package plus a deployment-specific package
    (here a test-only 'building strata' mini package) loads as one
    composed ontology, and ``document_edit`` applies page grouping
    through the composed package unchanged.
    """
    workspace_id = "smoke-composed-ontology"
    artifacts, revision, source_nodes = _ingest_dummy_pdf(pipeline, workspace_id)
    pages = _page_nodes_by_number(source_nodes)
    page_node_ids = tuple(pages[number].id for number in (1, 2, 3))
    document_id = revision.revision_document_id

    stratum_path = _write_stratum_package(tmp_path / "building_strata_mini.json")
    selection_path = tmp_path / "ontology-selection.json"
    selection_path.write_text(
        json.dumps(
            {
                "packages": [
                    str(BUNDLED_ONTOLOGY_PACKAGE_PATH),
                    str(stratum_path),
                ]
            }
        ),
        encoding="utf-8",
    )
    resolver = load_ontology_resolver(explicit_path=str(selection_path))
    assert resolver.package is not None
    class_names = {c.name for c in resolver.package.classes}
    assert {"source_document", "stratum"} <= class_names

    document_edit = SimpleNamespace(
        api=SimpleNamespace(pipeline=pipeline),
        document_edit_store=DocumentEditStore(tmp_path / "edits"),
        ontology_resolver=resolver,
    )
    grouped = AgentDocumentEditToolsMixin.document_edit(
        document_edit,
        {
            "workspace_id": workspace_id,
            "operation": "mark_same_document",
            "document_id": document_id,
            "page_node_ids": page_node_ids,
            "source_cluster_id": f"cluster:{workspace_id}",
        },
    )
    assert grouped["valid"] is True, grouped["errors"]
    assert grouped["apply"]["applied"] is True, grouped["apply"]


def test_document_edit_applies_append_only_page_grouping(pipeline, tmp_path) -> None:
    """MCP document_edit persists grouping without editing raw page nodes.

    Downstream reference: the stock tool now wires a resolver and store, so a
    normal ``mark_same_document`` call creates a logical ``document_group``
    node and append-only ``member_of_document`` edges.  ``link_next_page``
    then creates ordered curated edges.  This also asserts that raw source
    PAGE nodes remain semantically unchanged.
    """
    workspace_id = "smoke-document-edit-apply"
    artifacts, revision, source_nodes = _ingest_dummy_pdf(pipeline, workspace_id)
    pages = _page_nodes_by_number(source_nodes)
    page_node_ids = tuple(pages[number].id for number in (1, 2, 3))
    page_nodes_before = {
        node_id: node.model_dump() for node_id, node in pages.items()
    }
    document_id = revision.revision_document_id
    source_cluster_id = "cluster:smoke-document-edit-apply"

    document_edit = SimpleNamespace(
        api=SimpleNamespace(pipeline=pipeline),
        document_edit_store=DocumentEditStore(tmp_path),
        ontology_resolver=OntologyResolver.load_from_file(),
    )
    grouped = AgentDocumentEditToolsMixin.document_edit(
        document_edit,
        {
            "workspace_id": workspace_id,
            "operation": "mark_same_document",
            "document_id": document_id,
            "page_node_ids": page_node_ids,
            "source_cluster_id": source_cluster_id,
        },
    )
    assert grouped["valid"] is True, grouped["errors"]
    assert grouped["apply"]["applied"] is True, grouped["apply"]

    group_nodes = [
        mutation["node"]
        for mutation in grouped["proposed_mutations"]
        if mutation.get("operation") == "add_node"
        and mutation.get("node_class") == "document_group"
    ]
    membership_edges = [
        mutation
        for mutation in grouped["proposed_mutations"]
        if mutation.get("operation") == "add_edge"
        and mutation.get("relation") == "member_of_document"
    ]
    assert len(group_nodes) == 1
    group_id = group_nodes[0]["node_id"]
    member_edge_ids = [mutation["edge_id"] for mutation in membership_edges]

    page_number_map = {
        node_id: number for number, node_id in zip((1, 2, 3), page_node_ids, strict=True)
    }
    chained = AgentDocumentEditToolsMixin.document_edit(
        document_edit,
        {
            "workspace_id": workspace_id,
            "operation": "link_next_page",
            "document_id": document_id,
            "page_node_ids": page_node_ids,
            "page_number_map": page_number_map,
        },
    )
    assert chained["valid"] is True, chained["errors"]
    assert chained["apply"]["applied"] is True, chained["apply"]
    next_edge_ids = [
        mutation["edge_id"]
        for mutation in chained["proposed_mutations"]
        if mutation.get("operation") == "add_edge"
        and mutation.get("relation") == "next_page"
    ]

    namespaces = WorkspaceNamespaces(workspace_id)
    with _temporary_namespace(pipeline.engines.kg, namespaces.curated_kg_space):
        persisted_group = pipeline.engines.kg.read.get_nodes(ids=[group_id])
        persisted_edges = pipeline.engines.kg.read.get_edges(
            ids=[*member_edge_ids, *next_edge_ids]
        )
    assert len(persisted_group) == 1
    assert persisted_group[0].properties["source_cluster_id"] == source_cluster_id
    assert persisted_group[0].properties["page_count"] == 3
    assert {edge.relation for edge in persisted_edges} == {
        "member_of_document",
        "next_page",
    }
    assert len(persisted_edges) == len(member_edge_ids) + len(next_edge_ids)

    with _temporary_namespace(pipeline.engines.kg, namespaces.source_space):
        source_nodes_after = pipeline.engines.kg.read.get_nodes(
            where={
                "doc_id": document_id,
                "graph_space": "source",
            }
        )
    pages_after = _page_nodes_by_number(source_nodes_after)
    assert {
        node_id: node.model_dump() for node_id, node in pages_after.items()
    } == page_nodes_before


def test_pending_pages_group_via_hyperedge_and_surface_in_hypergraph_search(
    pipeline,
) -> None:
    """Reference: N pages -> one document_group node via ONE N-ary edge.

    Downstream reference: ``group_pages`` validates a single
    ``member_of_document`` edge carrying every page in ``source_ids`` (a
    true multi-endpoint edge), applies it cross-namespace (page endpoints
    resolve in ``source`` while the write lands in ``curated_kg``), and the
    semantic lens surfaces the grouping as a hyperedge with no read-path
    rewrite. Raw PAGE nodes stay untouched.
    """
    workspace_id = "smoke-cross-namespace-group"
    artifacts, revision, source_nodes = _ingest_dummy_pdf(pipeline, workspace_id)
    pages = _page_nodes_by_number(source_nodes)
    page_node_ids = tuple(pages[number].id for number in (1, 2, 3))
    page_number_map = {
        node_id: number for number, node_id in zip((1, 2, 3), page_node_ids, strict=True)
    }
    document_id = revision.revision_document_id
    source_cluster_id = f"cluster:{workspace_id}"
    pages_before = {node_id: node.model_dump() for node_id, node in pages.items()}

    resolver = OntologyResolver.load_from_file()
    grouped = resolver.validate_edit(
        workspace_id=workspace_id,
        operation="group_pages",
        document_id=document_id,
        page_node_ids=page_node_ids,
        source_cluster_id=source_cluster_id,
        page_number_map=page_number_map,
    )
    assert grouped.valid is True, grouped.errors
    membership = [
        mutation
        for mutation in grouped.proposed_mutations
        if mutation["operation"] == "add_edge"
        and mutation["relation"] == "member_of_document"
    ]
    assert len(membership) == 1
    assert membership[0]["hyperedge"] is True
    assert sorted(membership[0]["source_ids"]) == sorted(page_node_ids)
    group_id = next(
        mutation["node"]["node_id"]
        for mutation in grouped.proposed_mutations
        if mutation["operation"] == "add_node"
    )

    proposal = build_document_edit_proposal(
        workspace_id=workspace_id,
        operation="group_pages",
        document_id=document_id,
        page_node_ids=page_node_ids,
        source_cluster_id=source_cluster_id,
        validation=grouped,
    )
    result = apply_document_edit(pipeline.engines, proposal)
    assert result["applied"] is True, result
    # ADR D1: pending source-page endpoints resolve cross-namespace;
    # nothing is reported missing.
    assert result["endpoint_resolution"]["missing_node_ids"] == []

    namespaces = WorkspaceNamespaces(workspace_id)
    with _temporary_namespace(pipeline.engines.kg, namespaces.curated_kg_space):
        persisted_group = pipeline.engines.kg.read.get_nodes(ids=[group_id])
        persisted_edges = pipeline.engines.kg.read.get_edges(
            where={"workspace_id": workspace_id}
        )
    assert len(persisted_group) == 1
    assert persisted_group[0].properties["page_count"] == 3
    assert persisted_group[0].properties["source_cluster_id"] == source_cluster_id

    member_edges = [
        edge for edge in persisted_edges if edge.relation == "member_of_document"
    ]
    next_edges = [edge for edge in persisted_edges if edge.relation == "next_page"]
    assert len(member_edges) == 1
    assert sorted(member_edges[0].source_ids) == sorted(page_node_ids)
    assert list(member_edges[0].target_ids) == [group_id]
    ordered_next = sorted(
        next_edges, key=lambda edge: page_number_map[str(edge.source_ids[0])]
    )
    assert [(edge.source_ids[0], edge.target_ids[0]) for edge in ordered_next] == [
        (page_node_ids[0], page_node_ids[1]),
        (page_node_ids[1], page_node_ids[2]),
    ]

    # Raw source pages are append-only protected: unchanged after the edit.
    with _temporary_namespace(pipeline.engines.kg, namespaces.source_space):
        source_nodes_after = pipeline.engines.kg.read.get_nodes(
            where={
                "doc_id": document_id,
                "graph_space": "source",
            }
        )
    pages_after = _page_nodes_by_number(source_nodes_after)
    assert {
        node_id: node.model_dump() for node_id, node in pages_after.items()
    } == pages_before

    # The semantic lens surfaces the stored N-ary edge as a hyperedge.
    snapshot = SemanticLensService(pipeline.engines).resolve(
        SemanticLensRequest(
            workspace_id=workspace_id,
            graph_spaces=(GraphSpace.SOURCE, GraphSpace.CURATED_KG),
            pinned_node_ids=(group_id, *page_node_ids),
            max_nodes=8,
            max_edges=16,
            hop_limit=1,
        )
    )
    surfaced = [
        edge
        for edge in snapshot.hyperedges
        if edge.relation == "member_of_document"
    ]
    assert len(surfaced) == 1
    assert surfaced[0].is_hyperedge is True
    assert sorted(surfaced[0].source_ids) == sorted(page_node_ids)
    assert list(surfaced[0].target_ids) == [group_id]
    node_ids = {node.id for node in snapshot.nodes}
    assert group_id in node_ids
    assert all(page_id in node_ids for page_id in page_node_ids)


def test_custom_json_ontology_enables_cross_namespace_resolution(
    pipeline, tmp_path
) -> None:
    """Reference: a deployment JSON ontology may narrow endpoint resolution.

    Downstream reference: copy the bundled page-document-assembler package,
    narrow ``endpoint_resolution.namespaces`` to the source space only,
    recompute the frozen content digest, and load it with
    ``OntologyResolver.load_from_file``. ``document_edit`` then resolves
    pending page endpoints in that narrowed set while the grouping write
    still lands in ``curated_kg`` (ADR D1/D5).
    """
    workspace_id = "smoke-custom-endpoint-ontology"
    artifacts, revision, source_nodes = _ingest_dummy_pdf(pipeline, workspace_id)
    pages = _page_nodes_by_number(source_nodes)
    page_node_ids = tuple(pages[number].id for number in (1, 2, 3))
    document_id = revision.revision_document_id
    source_cluster_id = f"cluster:{workspace_id}"

    raw = json.loads(BUNDLED_ONTOLOGY_PACKAGE_PATH.read_text(encoding="utf-8"))
    raw["endpoint_resolution"]["namespaces"] = ["source"]
    package = _parse_ontology_package(raw)
    raw["content_digest"] = _resolver_package_content_digest(package)
    ontology_path = tmp_path / "source_only_endpoint_resolution.json"
    ontology_path.write_text(json.dumps(raw, indent=2) + "\n", encoding="utf-8")

    resolver = OntologyResolver.load_from_file(ontology_path)
    assert resolver.package is not None
    assert resolver.package.endpoint_resolution is not None
    assert resolver.package.endpoint_resolution.namespaces == ("source",)

    grouped = resolver.validate_edit(
        workspace_id=workspace_id,
        operation="group_pages",
        document_id=document_id,
        page_node_ids=page_node_ids,
        source_cluster_id=source_cluster_id,
    )
    assert grouped.valid is True, grouped.errors
    proposal = build_document_edit_proposal(
        workspace_id=workspace_id,
        operation="group_pages",
        document_id=document_id,
        page_node_ids=page_node_ids,
        source_cluster_id=source_cluster_id,
        validation=grouped,
    )
    result = apply_document_edit(
        pipeline.engines,
        proposal,
        endpoint_namespaces=resolver.package.endpoint_resolution.namespaces,
    )
    assert result["applied"] is True, result
    assert result["endpoint_resolution"]["missing_node_ids"] == []

    group_id = next(
        mutation["node"]["node_id"]
        for mutation in grouped.proposed_mutations
        if mutation["operation"] == "add_node"
    )
    namespaces = WorkspaceNamespaces(workspace_id)
    with _temporary_namespace(pipeline.engines.kg, namespaces.curated_kg_space):
        persisted_group = pipeline.engines.kg.read.get_nodes(ids=[group_id])
    assert len(persisted_group) == 1
    assert persisted_group[0].properties["page_count"] == 3


def test_raw_maintenance_first_mcp_ingest_then_document_edit_curates(
    pipeline,
    tmp_path,
) -> None:
    """Reference: provider-free raw pages become curatable graph nodes.

    Downstream reference: inject form-feed page text through the real
    MCP ``ingest`` contract with ``maintenance_first`` and the heuristic
    ``page_index`` lane. Let the default maintenance worker parse that
    pending revision, then use the real ``document_edit`` contract to
    group the pending pages and add ordered ``next_page`` links. No LLM
    provider or direct graph write is involved.
    """
    workspace_id = "smoke-raw-maintenance-mcp"
    gateway = AgentGateway(
        WorkbenchApi(pipeline),
        document_edit_store=DocumentEditStore(tmp_path),
        ontology_resolver=OntologyResolver.load_from_file(),
    )
    ingest = gateway.call_mcp_tool(
        "ingest",
        {
            "workspace_id": workspace_id,
            "source_uri": f"https://smoke.invalid/{workspace_id}/raw-pages.md",
            "title": "Raw Maintenance Pages",
            "raw_text": _DUMMY_PDF_RAW_TEXT,
            "source_format": "text",
            "operation_mode": "maintenance_first",
            "parser_mode": "heuristic",
            "parser_lane": "page_index",
            "promotion_mode": "pending",
        },
    )
    assert ingest["status"] == "ingested"
    assert ingest["artifacts"]["operation_mode"] == "maintenance_first"
    assert ingest["artifacts"]["graph_status"] == "seeded"

    source_document_id = ingest["artifacts"]["source_document_id"]
    source = gateway.call_mcp_tool(
        "source",
        {
            "workspace_id": workspace_id,
            "source_document_id": source_document_id,
        },
    )
    document_id = str(source["metadata"]["revision_document_id"])

    worker = MaintenanceWorker(
        pipeline.engines,
        fair_scheduling=True,
    )
    worker_traces: list[dict[str, object]] = []
    worker.trace_sink = worker_traces.append
    for _ in range(8):
        worker.process_pending_jobs(workspace_id)
        source = gateway.call_mcp_tool(
            "source",
            {
                "workspace_id": workspace_id,
                "source_document_id": source_document_id,
            },
        )
        if any(
            row["metadata"].get("readiness_stage") == "parsed_graph_persisted"
            for row in source.get("readiness", [])
        ):
            break
    else:
        pytest.fail(
            "maintenance worker never persisted the provider-free parse: "
            + json.dumps(
                [
                    {
                        key: value
                        for key, value in event.items()
                        if key in {"event", "maintenance_kind", "reason", "error", "source_document_id", "next_kind"}
                    }
                    for event in worker_traces
                ],
                default=str,
            )
        )

    namespaces = WorkspaceNamespaces(workspace_id)
    with _temporary_namespace(pipeline.engines.kg, namespaces.source_space):
        source_nodes = pipeline.engines.kg.read.get_nodes(
            where={
                "doc_id": document_id,
                "graph_space": "source",
            }
        )
    pages = _page_nodes_by_number(source_nodes)
    assert sorted(pages) == [1, 2, 3]
    page_node_ids = tuple(pages[number].id for number in (1, 2, 3))
    page_number_map = {
        node_id: number for number, node_id in zip((1, 2, 3), page_node_ids, strict=True)
    }
    source_cluster_id = f"cluster:{workspace_id}"

    grouped = gateway.call_mcp_tool(
        "document_edit",
        {
            "workspace_id": workspace_id,
            "operation": "group_pages",
            "document_id": document_id,
            "page_node_ids": page_node_ids,
            "source_cluster_id": source_cluster_id,
            "page_number_map": page_number_map,
        },
    )
    assert grouped["valid"] is True, grouped["errors"]
    assert grouped["apply"]["applied"] is True, grouped["apply"]
    assert grouped["apply"]["endpoint_resolution"]["missing_node_ids"] == []

    chained = gateway.call_mcp_tool(
        "document_edit",
        {
            "workspace_id": workspace_id,
            "operation": "link_next_page",
            "document_id": document_id,
            "page_node_ids": page_node_ids,
            "page_number_map": page_number_map,
        },
    )
    assert chained["valid"] is True, chained["errors"]
    assert chained["apply"]["applied"] is True, chained["apply"]

    group_id = next(
        mutation["node"]["node_id"]
        for mutation in grouped["proposed_mutations"]
        if mutation.get("operation") == "add_node"
    )
    with _temporary_namespace(pipeline.engines.kg, namespaces.curated_kg_space):
        persisted_group = pipeline.engines.kg.read.get_nodes(ids=[group_id])
        persisted_edges = pipeline.engines.kg.read.get_edges(
            where={"workspace_id": workspace_id}
        )
    assert persisted_group[0].properties["page_count"] == 3
    member_edges = [
        edge for edge in persisted_edges if edge.relation == "member_of_document"
    ]
    next_edges = [edge for edge in persisted_edges if edge.relation == "next_page"]
    assert len(member_edges) == 1
    assert sorted(member_edges[0].source_ids) == sorted(page_node_ids)
    assert list(member_edges[0].target_ids) == [group_id]
    assert sorted(next_edges, key=lambda edge: page_number_map[str(edge.source_ids[0])]) and [
        (edge.source_ids[0], edge.target_ids[0])
        for edge in sorted(next_edges, key=lambda edge: page_number_map[str(edge.source_ids[0])])
    ] == [
        (page_node_ids[0], page_node_ids[1]),
        (page_node_ids[1], page_node_ids[2]),
    ]


if __name__ == "__main__":  # pragma: no cover - manual smoke invocation
    raise SystemExit(pytest.main([__file__, "-v", "-p", "no:cacheprovider"]))
