from __future__ import annotations

from dataclasses import dataclass, field
from typing import Optional

from kogwistar.graph_query import GraphQuery

SUPPORTED_VERTEX_STEPS = frozenset({"out", "in", "both"})
SUPPORTED_EDGE_STEPS = frozenset({"outE", "inE", "bothE"})
SUPPORTED_STEPS = SUPPORTED_VERTEX_STEPS | SUPPORTED_EDGE_STEPS

UNSUPPORTED_STEPS = frozenset({"repeat", "until", "times"})


class GremlinParseError(ValueError):
    """Raised for unsupported or malformed Gremlin traversals."""


@dataclass
class GremlinStep:
    step: str
    args: list = field(default_factory=list)


@dataclass
class GremlinTraversal:
    start_id: str
    steps: list = field(default_factory=list)


def _parse_vertex_id(raw: str) -> str:
    raw = raw.strip()
    if (raw.startswith('"""') and raw.endswith('"""')) or (raw.startswith("'''") and raw.endswith("'''")):
        raise GremlinParseError(f"unsupported vertex id quoting: {raw!r}")
    if len(raw) >= 2 and raw[0] in ('"', "'") and raw[-1] == raw[0]:
        return raw[1:-1]
    return raw


def parse_gremlin(query: str) -> GremlinTraversal:
    """Parse a bounded Gremlin traversal into a GremlinTraversal.

    Supports g.V("id").step1().step2() where step in {out, in, both, outE, inE, bothE}.
    Fail-closed: any unsupported step raises GremlinParseError.
    """
    if not isinstance(query, str):
        raise GremlinParseError("query must be a string")
    q = query.strip()
    if not q:
        raise GremlinParseError("empty gremlin query")
    if not q.startswith("g."):
        raise GremlinParseError("query must start with g.")
    rest = q[2:]
    import re

    m_vertex = re.match(r'^V\(([^)]*)\)(.*)$', rest)
    if not m_vertex:
        raise GremlinParseError('expected g.V("id") start')
    start_id = _parse_vertex_id(m_vertex.group(1))
    tail = m_vertex.group(2)
    steps = []
    i = 0
    while i < len(tail):
        if tail[i] != ".":
            raise GremlinParseError(f"expected '.' at position {i}")
        j = tail.find("(", i + 1)
        if j == -1:
            raise GremlinParseError("unterminated step")
        k = tail.find(")", j + 1)
        if k == -1:
            raise GremlinParseError("unterminated step args")
        step_name = tail[i + 1 : j].strip()
        args_raw = tail[j + 1 : k].strip()
        args = [a.strip() for a in args_raw.split(",") if a.strip()] if args_raw else []
        if step_name in UNSUPPORTED_STEPS:
            raise GremlinParseError(f"unsupported gremlin step: {step_name}")
        if step_name not in SUPPORTED_STEPS:
            raise GremlinParseError(f"unknown gremlin step: {step_name}")
        steps.append(GremlinStep(step=step_name, args=args))
        i = k + 1
    if not steps:
        raise GremlinParseError('no traversal steps after g.V("id")')
    return GremlinTraversal(start_id=start_id, steps=steps)


class GremlinExecutor:
    """Execute a bounded Gremlin traversal against GraphQuery.

    Directional semantics are derived from endpoint_incidence rows:
      - role="src"  => the start id is a source (outbound) endpoint
      - role="tgt"  => the start id is a target (inbound) endpoint
    """

    def __init__(self, graph_query: GraphQuery):
        self._gq = graph_query

    def _incident_edges(self, node_id: str) -> list[str]:
        """Return edge ids incident to a node (undirected)."""
        nb = self._gq.neighbors(node_id, doc_id=None, allow_jump_edge=False)
        if isinstance(nb, dict):
            return list(nb.get("edges", []) or [])
        return []

    def _edge_src(self, edge_id: str) -> list[str]:
        return self._gq.endpoint_incidence(edge_id, endpoint_type="node", role="src")

    def _edge_tgt(self, edge_id: str) -> list[str]:
        return self._gq.endpoint_incidence(edge_id, endpoint_type="node", role="tgt")

    def execute(self, query: str) -> list[str]:
        tr = parse_gremlin(query)
        current_nodes = [tr.start_id]
        current_edges: list[str] = []

        for step in tr.steps:
            if step.step in ("outE", "inE", "bothE"):
                roles = ["src"] if step.step == "outE" else (["tgt"] if step.step == "inE" else ["src", "tgt"])
                found: list[str] = []
                for nid in current_nodes:
                    for eid in self._incident_edges(nid):
                        if eid in found:
                            continue
                        for role in roles:
                            endpoints = self._gq.endpoint_incidence(eid, endpoint_type="node", role=role)
                            if nid in endpoints:
                                found.append(eid)
                                break
                current_edges = found
                current_nodes = []

            elif step.step in ("out", "in", "both"):
                if current_edges:
                    found: list[str] = []
                    for eid in current_edges:
                        srcs = self._edge_src(eid)
                        tgts = self._edge_tgt(eid)
                        if step.step == "out":
                            found.extend(tgts)
                        elif step.step == "in":
                            found.extend(srcs)
                        else:
                            found.extend(srcs)
                            found.extend(tgts)
                    seen = set()
                    deduped: list[str] = []
                    for nid in found:
                        if nid not in seen:
                            seen.add(nid)
                            deduped.append(nid)
                    current_nodes = deduped
                    current_edges = []
                else:
                    found: list[str] = []
                    for nid in current_nodes:
                        for eid in self._incident_edges(nid):
                            srcs = self._edge_src(eid)
                            tgts = self._edge_tgt(eid)
                            if step.step == "out":
                                if nid in srcs:
                                    found.extend(tgts)
                            elif step.step == "in":
                                if nid in tgts:
                                    found.extend(srcs)
                            else:
                                found.extend(srcs)
                                found.extend(tgts)
                    start_set = set(current_nodes)
                    seen = set()
                    deduped: list[str] = []
                    for nid in found:
                        if nid in start_set:
                            continue
                        if nid not in seen:
                            seen.add(nid)
                            deduped.append(nid)
                    current_nodes = deduped
                    current_edges = []

        if current_edges:
            return current_edges
        return current_nodes


__all__ = ["parse_gremlin", "GremlinExecutor", "GremlinParseError", "GremlinTraversal", "GremlinStep"]
