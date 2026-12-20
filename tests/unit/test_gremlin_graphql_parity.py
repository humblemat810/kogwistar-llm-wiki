from __future__ import annotations

from typing import Optional

import pytest

from kogwistar.engine_core import GraphKnowledgeEngine
from kogwistar.engine_core.in_memory_backend import build_in_memory_backend
from kogwistar.engine_core.models import Edge, Grounding, Node, Span
from kogwistar.engine_core.engine import GraphQuery

from graphql_schema import GraphQLSchemaAdapter
from gremlin_parser import GremlinExecutor, GremlinParseError, parse_gremlin


def _span(doc_id: str) -> Span:
    return Span(
        collection_page_url=f"document_collection/{doc_id}",
        document_page_url=f"document/{doc_id}",
        doc_id=doc_id,
        insertion_method="manual",
        page_number=1,
        start_char=0,
        end_char=1,
        excerpt="A",
        context_before="",
        context_after="B",
        chunk_id=None,
        source_cluster_id=None,
    )


def _build_engine(tmp_path: str) -> GraphKnowledgeEngine:
    return GraphKnowledgeEngine(
        persist_directory=tmp_path,
        kg_graph_type="knowledge",
        embedding_function=None,
        backend_factory=build_in_memory_backend,
        namespace="test",
    )


def _make_engine(tmp_path) -> GraphKnowledgeEngine:
    engine = _build_engine(str(tmp_path / "kg"))
    nodes = [
        Node(
            id="src-node-1",
            label="SrcNode1",
            summary="src",
            type="entity",
            doc_id="doc-directed-test",
            mentions=[Grounding(spans=[_span("doc-directed-test")])],
            metadata={},
        ),
        Node(
            id="src-node-2",
            label="SrcNode2",
            summary="src",
            type="entity",
            doc_id="doc-directed-test",
            mentions=[Grounding(spans=[_span("doc-directed-test")])],
            metadata={},
        ),
        Node(
            id="tgt-node-1",
            label="TgtNode1",
            summary="tgt",
            type="entity",
            doc_id="doc-directed-test",
            mentions=[Grounding(spans=[_span("doc-directed-test")])],
            metadata={},
        ),
    ]
    for node in nodes:
        engine.write.add_node(node, doc_id="doc-directed-test")
    edge = Edge(
        id="test-edge-1",
        source_ids=["src-node-1", "src-node-2"],
        target_ids=["tgt-node-1"],
        source_edge_ids=[],
        target_edge_ids=[],
        label="mentions",
        type="entity",
        summary="test edge",
        relation="mentions",
        doc_id="doc-directed-test",
        mentions=[Grounding(spans=[_span("doc-directed-test")])],
        metadata={"doc_id": "doc-directed-test"},
    )
    engine.write.add_edge(edge, doc_id="doc-directed-test")
    return engine


@pytest.fixture
def engine(tmp_path):
    return _make_engine(tmp_path)


@pytest.fixture
def gq(engine):
    return GraphQuery(engine)


@pytest.fixture
def graphql_adapter(gq):
    return GraphQLSchemaAdapter(gq)


@pytest.fixture
def gremlin(gq):
    return GremlinExecutor(gq)


# ---- Cross-facade parity: core vs GraphQL vs Gremlin on same fixture ----


def test_core_endpoint_incidence_src_node(gq):
    result = gq.endpoint_incidence("test-edge-1", endpoint_type="node", role="src")
    assert sorted(result) == ["src-node-1", "src-node-2"]


def test_core_endpoint_incidence_tgt_node(gq):
    result = gq.endpoint_incidence("test-edge-1", endpoint_type="node", role="tgt")
    assert result == ["tgt-node-1"]


def test_graphql_endpoint_incidence_matches_core_src(graphql_adapter, gq):
    core = gq.endpoint_incidence("test-edge-1", endpoint_type="node", role="src")
    gql = graphql_adapter.endpoint_incidence(
        "test-edge-1", endpoint_type="node", role="src"
    )
    assert sorted(gql) == sorted(core)


def test_graphql_endpoint_incidence_matches_core_tgt(graphql_adapter, gq):
    core = gq.endpoint_incidence("test-edge-1", endpoint_type="node", role="tgt")
    gql = graphql_adapter.endpoint_incidence(
        "test-edge-1", endpoint_type="node", role="tgt"
    )
    assert gql == core


def test_gremlin_outE_matches_core_incident_edges(gremlin, gq):
    # outE from src-node-1 -> edges where src-node-1 is a source
    core_edges = []
    for eid in gq.neighbors("src-node-1", doc_id=None, allow_jump_edge=False).get(
        "edges", []
    ):
        srcs = gq.endpoint_incidence(eid, endpoint_type="node", role="src")
        if "src-node-1" in srcs:
            core_edges.append(eid)
    gremlin_edges = gremlin.execute('g.V("src-node-1").outE()')
    assert sorted(gremlin_edges) == sorted(core_edges) == ["test-edge-1"]


def test_gremlin_inE_matches_core_incident_edges(gremlin, gq):
    # inE from tgt-node-1 -> edges where tgt-node-1 is a target
    core_edges = []
    for eid in gq.neighbors("tgt-node-1", doc_id=None, allow_jump_edge=False).get(
        "edges", []
    ):
        tgts = gq.endpoint_incidence(eid, endpoint_type="node", role="tgt")
        if "tgt-node-1" in tgts:
            core_edges.append(eid)
    gremlin_edges = gremlin.execute('g.V("tgt-node-1").inE()')
    assert sorted(gremlin_edges) == sorted(core_edges) == ["test-edge-1"]


def test_gremlin_out_matches_core_targets(gremlin, gq):
    core_targets = set()
    for eid in gq.neighbors("src-node-1", doc_id=None, allow_jump_edge=False).get(
        "edges", []
    ):
        srcs = gq.endpoint_incidence(eid, endpoint_type="node", role="src")
        if "src-node-1" in srcs:
            core_targets.update(
                gq.endpoint_incidence(eid, endpoint_type="node", role="tgt")
            )
    gremlin_targets = set(gremlin.execute('g.V("src-node-1").out()'))
    assert gremlin_targets == core_targets == {"tgt-node-1"}


def test_gremlin_in_matches_core_sources(gremlin, gq):
    core_sources = set()
    for eid in gq.neighbors("tgt-node-1", doc_id=None, allow_jump_edge=False).get(
        "edges", []
    ):
        tgts = gq.endpoint_incidence(eid, endpoint_type="node", role="tgt")
        if "tgt-node-1" in tgts:
            core_sources.update(
                gq.endpoint_incidence(eid, endpoint_type="node", role="src")
            )
    gremlin_sources = set(gremlin.execute('g.V("tgt-node-1").in()'))
    assert gremlin_sources == core_sources == {"src-node-1", "src-node-2"}


def test_all_three_facades_equivalent_on_golden_fixture(gq, graphql_adapter, gremlin):
    """Cross-facade parity on same fixture:
    core endpoint_incidence == GraphQL endpoint_incidence;
    Gremlin outE returns incident edges consistent with core.
    """
    # Core endpoint_incidence (edge -> source nodes)
    core_src_nodes = gq.endpoint_incidence("test-edge-1", endpoint_type="node", role="src")
    # GraphQL derives from same GraphQuery
    gql_src_nodes = graphql_adapter.endpoint_incidence(
        "test-edge-1", endpoint_type="node", role="src"
    )
    # Gremlin traversal (node -> incident edges)
    gremlin_edges = gremlin.execute('g.V("src-node-1").outE()')
    assert sorted(gremlin_edges) == ["test-edge-1"]
    assert sorted(gql_src_nodes) == sorted(core_src_nodes) == ["src-node-1", "src-node-2"]


def test_gremlin_fail_closed_unsupported(gremlin):
    with pytest.raises(GremlinParseError):
        gremlin.execute('g.V("src-node-1").repeat().out()')


def test_gremlin_fail_closed_unknown_step(gremlin):
    with pytest.raises(GremlinParseError):
        gremlin.execute('g.V("src-node-1").drop()')
