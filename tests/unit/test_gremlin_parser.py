from __future__ import annotations

from typing import Optional

import pytest

from kogwistar.engine_core import GraphKnowledgeEngine
from kogwistar.engine_core.in_memory_backend import build_in_memory_backend
from kogwistar.engine_core.models import Edge, Grounding, Node, Span
from kogwistar.engine_core.engine import GraphQuery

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
def exec(gq):
    return GremlinExecutor(gq)


# ---- parsing ----


def test_parse_outE_step(exec):
    tr = parse_gremlin('g.V("src-node-1").outE()')
    assert tr.start_id == "src-node-1"
    assert [s.step for s in tr.steps] == ["outE"]


def test_parse_inE_step(exec):
    tr = parse_gremlin('g.V("tgt-node-1").inE()')
    assert tr.start_id == "tgt-node-1"
    assert [s.step for s in tr.steps] == ["inE"]


def test_parse_out_step(exec):
    tr = parse_gremlin('g.V("src-node-1").out()')
    assert [s.step for s in tr.steps] == ["out"]


def test_parse_in_step(exec):
    tr = parse_gremlin('g.V("tgt-node-1").in()')
    assert [s.step for s in tr.steps] == ["in"]


def test_parse_bothE_and_both_steps(exec):
    tr = parse_gremlin('g.V("src-node-1").bothE().both()')
    assert [s.step for s in tr.steps] == ["bothE", "both"]


def test_parse_unsupported_step_raises(exec):
    with pytest.raises(GremlinParseError):
        parse_gremlin('g.V("src-node-1").repeat()')


def test_parse_unsupported_times_raises(exec):
    with pytest.raises(GremlinParseError):
        parse_gremlin('g.V("src-node-1").times(2).out()')


def test_parse_unsupported_until_raises(exec):
    with pytest.raises(GremlinParseError):
        parse_gremlin('g.V("src-node-1").out().until()')


# ---- execution against golden fixture ----


def test_outE_from_src_node_returns_incident_edge(exec):
    result = exec.execute('g.V("src-node-1").outE()')
    assert result == ["test-edge-1"]


def test_inE_from_tgt_node_returns_incident_edge(exec):
    result = exec.execute('g.V("tgt-node-1").inE()')
    assert result == ["test-edge-1"]


def test_bothE_from_src_node_returns_incident_edge(exec):
    result = exec.execute('g.V("src-node-1").bothE()')
    assert result == ["test-edge-1"]


def test_out_from_src_node_returns_target_node(exec):
    result = exec.execute('g.V("src-node-1").out()')
    assert result == ["tgt-node-1"]


def test_in_from_tgt_node_returns_source_nodes(exec):
    result = sorted(exec.execute('g.V("tgt-node-1").in()'))
    assert result == ["src-node-1", "src-node-2"]


def test_both_from_tgt_node_returns_source_nodes(exec):
    result = sorted(exec.execute('g.V("tgt-node-1").both()'))
    assert result == ["src-node-1", "src-node-2"]


def test_out_from_tgt_node_returns_empty(exec):
    result = exec.execute('g.V("tgt-node-1").out()')
    assert result == []


def test_in_from_src_node_returns_empty(exec):
    result = exec.execute('g.V("src-node-1").in()')
    assert result == []


def test_missing_vertex_returns_empty(exec):
    result = exec.execute('g.V("nonexistent-node").outE()')
    assert result == []


def test_traversal_without_start_raises(exec):
    with pytest.raises(GremlinParseError):
        parse_gremlin('g.outE()')


# ---- fail-closed execution ----


def test_execute_repeat_raises(exec):
    with pytest.raises(GremlinParseError):
        exec.execute('g.V("src-node-1").repeat().out()')


def test_execute_unsupported_step_raises(exec):
    with pytest.raises(GremlinParseError):
        exec.execute('g.V("src-node-1").drop()')
