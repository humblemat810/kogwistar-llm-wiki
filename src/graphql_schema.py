from __future__ import annotations

from typing import Optional

from kogwistar.graph_query import GraphQuery
from kogwistar.server.auth_middleware import get_current_acl_principal_id, get_current_graph_space, get_current_namespaces, get_current_workspace_id
from scope_adapter import ScopeAdapter


class GraphQLSchemaAdapter:
    """Wrap ScopeAdapter with GraphQL query exposure."""

    def __init__(self, graph_query: GraphQuery):
        self._adapter = ScopeAdapter(graph_query)

    @property
    def adapter(self) -> ScopeAdapter:
        return self._adapter

    def endpoint_incidence(self, edge_id: str, endpoint_type: Optional[str] = None, role: Optional[str] = None, doc_id: Optional[str] = None):
        """Resolve endpoint IDs for an edge (Gremlin outE/inE/bothE equivalent)."""
        return self._adapter.endpoint_incidence(
            edge_id, endpoint_type=endpoint_type, role=role, doc_id=doc_id
        )
