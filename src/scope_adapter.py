from __future__ import annotations
from typing import Literal, Optional
from kogwistar.graph_query import GraphQuery
from kogwistar.server.auth_middleware import get_current_acl_principal_id, get_current_graph_space, get_current_namespaces, get_current_workspace_id


class ScopeAdapter:
    def __init__(self, graph_query: GraphQuery): self._gq = graph_query

    @property
    def graph_query(self): return self._gq

    def _current_scope(self):
        ws = get_current_workspace_id()
        gs = get_current_graph_space()
        ns = get_current_namespaces()
        pid = get_current_acl_principal_id()
        return {"workspace_id": ws, "graph_space": gs, "namespaces": sorted(ns), "principal_id": pid}

    def endpoint_incidence(self, edge_id: str, *, endpoint_type=None, role=None, doc_id=None):
        self._current_scope()
        return self._gq.endpoint_incidence(edge_id, endpoint_type=endpoint_type, role=role, doc_id=doc_id)

    def __getattr__(self, name): return getattr(self._gq, name)

__all__ = ["ScopeAdapter"]
