from __future__ import annotations

import pytest
from kogwistar.engine_core import GraphKnowledgeEngine
from kogwistar.engine_core.in_memory_backend import build_in_memory_backend
from kogwistar.engine_core.models import Edge, Grounding, Node, Span
from kogwistar.engine_core.engine import GraphQuery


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
        Node(id="src-node-1", label="SrcNode1", summary="src", type="entity", doc_id="doc-directed-test", mentions=[Grounding(spans=[_span("doc-directed-test")])], metadata={}),
        Node(id="src-node-2", label="SrcNode2", summary="src", type="entity", doc_id="doc-directed-test", mentions=[Grounding(spans=[_span("doc-directed-test")])], metadata={}),
        Node(id="tgt-node-1", label="TgtNode1", summary="tgt", type="entity", doc_id="doc-directed-test", mentions=[Grounding(spans=[_span("doc-directed-test")])], metadata={}),
    ]
    for node in nodes:
        engine.write.add_node(node, doc_id="doc-directed-test")
    edge = Edge(
        id="test-edge-1",
        source_ids=["src-node-1", "src-node-2"],
        target_ids=["tgt-node-1"],
        source_edge_ids=[],
        target_edge_ids=[],
        label="mentions", type="entity", summary="test edge", relation="mentions",
        doc_id="doc-directed-test",
        mentions=[Grounding(spans=[_span("doc-directed-test")])],
        metadata={"doc_id": "doc-directed-test"},
    )
    engine.write.add_edge(edge, doc_id="doc-directed-test")
    return engine


@pytest.fixture
def engine(tmp_path):
    return _make_engine(tmp_path)


def test_endpoint_incidence_src_node(engine):
    q = GraphQuery(engine)
    result = q.endpoint_incidence("test-edge-1", endpoint_type="node", role="src")
    assert result == ["src-node-1", "src-node-2"]


def test_endpoint_incidence_tgt_node(engine):
    q = GraphQuery(engine)
    result = q.endpoint_incidence("test-edge-1", endpoint_type="node", role="tgt")
    assert result == ["tgt-node-1"]


def test_endpoint_incidence_all(engine):
    q = GraphQuery(engine)
    result = q.endpoint_incidence("test-edge-1")
    assert result == ["src-node-1", "src-node-2", "tgt-node-1"]


def test_endpoint_incidence_doc_filter(engine):
    q = GraphQuery(engine)
    result = q.endpoint_incidence("test-edge-1", endpoint_type="node", role="src", doc_id="doc-directed-test")
    assert result == ["src-node-1", "src-node-2"]


def test_endpoint_incidence_wrong_doc(engine):
    q = GraphQuery(engine)
    result = q.endpoint_incidence("test-edge-1", endpoint_type="node", role="src", doc_id="other-doc")
    assert result == []


def test_endpoint_incidence_missing_edge(engine):
    q = GraphQuery(engine)
    result = q.endpoint_incidence("nonexistent-edge", endpoint_type="node", role="src")
    assert result == []


