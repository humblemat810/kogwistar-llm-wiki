from unittest.mock import MagicMock

from graphql_schema import GraphQLSchemaAdapter


def test_graphql_adapter_wraps_graph_query():
    mock_gq = MagicMock()
    adapter = GraphQLSchemaAdapter(mock_gq)
    assert adapter.adapter.graph_query is mock_gq


def test_endpoint_incidence_delegates():
    mock_gq = MagicMock()
    mock_gq.endpoint_incidence.return_value = ["'a'", "'b'"]
    adapter = GraphQLSchemaAdapter(mock_gq)
    result = adapter.endpoint_incidence("edge-1", role="src")
    assert result == ["'a'", "'b'"]
    mock_gq.endpoint_incidence.assert_called_once_with("edge-1", endpoint_type=None, role="src", doc_id=None)


def test_endpoint_incidence_with_filters():
    mock_gq = MagicMock()
    mock_gq.endpoint_incidence.return_value = ["'n1'"]
    adapter = GraphQLSchemaAdapter(mock_gq)
    result = adapter.endpoint_incidence("edge-1", endpoint_type="node", role="src", doc_id="doc-1")
    assert result == ["'n1'"]
    mock_gq.endpoint_incidence.assert_called_once_with("edge-1", endpoint_type="node", role="src", doc_id="doc-1")
