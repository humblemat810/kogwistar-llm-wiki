from unittest.mock import MagicMock
from unittest.mock import MagicMock, patch

from scope_adapter import ScopeAdapter

def test_scope_adapter_wraps_graph_query():
    mock_gq = MagicMock()
    adapter = ScopeAdapter(mock_gq)
    assert adapter.graph_query is mock_gq

def test_endpoint_incidence_delegates():
    mock_gq = MagicMock()
    mock_gq.endpoint_incidence.return_value = ["a", "b"]
    adapter = ScopeAdapter(mock_gq)
    result = adapter.endpoint_incidence("edge-1", role="src")
    assert result == ["a", "b"]
    mock_gq.endpoint_incidence.assert_called_once_with("edge-1", endpoint_type=None, role="src", doc_id=None)

def test_current_scope_structure():
    mock_gq = MagicMock()
    adapter = ScopeAdapter(mock_gq)
    scope = adapter._current_scope()
    assert "workspace_id" in scope
    assert "graph_space" in scope
    assert "namespaces" in scope
    assert "principal_id" in scope
    assert isinstance(scope["namespaces"], list)

def test_getattr_delegation():
    mock_gq = MagicMock()
    adapter = ScopeAdapter(mock_gq)
    _ = adapter.some_nonexistent_method
    mock_gq.some_nonexistent_method
