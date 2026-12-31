"""App-level graph-space and workspace namespace helpers."""

from __future__ import annotations

from collections.abc import Mapping
from dataclasses import dataclass
from enum import Enum


class GraphSpace(str, Enum):
    SOURCE = "source"
    BASE_KG = "base_kg"
    CURATED_KG = "curated_kg"
    PERSONAL = "personal"
    CONVERSATION = "conversation"
    WORKFLOW = "workflow"
    REVIEW = "review"
    WISDOM = "wisdom"
    POLICY = "policy"
    PROJECTION = "projection"


@dataclass(frozen=True, slots=True)
class GraphSpaceNamespace:
    workspace_id: str
    graph_space: GraphSpace
    lane: str | None = None

    def as_string(self) -> str:
        base = f"ws:{self.workspace_id}:g:{self.graph_space.value}"
        if self.lane:
            return f"{base}:lane:{self.lane}"
        return base

    def metadata(self, *, legacy_namespace: str | None = None) -> dict[str, str]:
        data: dict[str, str] = {
            "workspace_id": self.workspace_id,
            "graph_space": self.graph_space.value,
        }
        if self.lane:
            data["graph_lane"] = self.lane
        if legacy_namespace is not None:
            data["legacy_namespace"] = legacy_namespace
        return data


@dataclass(frozen=True, slots=True)
class WorkspaceNamespaces:
    workspace_id: str

    def space(self, graph_space: GraphSpace, *, lane: str | None = None) -> str:
        return self.space_descriptor(graph_space, lane=lane).as_string()

    def space_descriptor(self, graph_space: GraphSpace, *, lane: str | None = None) -> GraphSpaceNamespace:
        return GraphSpaceNamespace(workspace_id=self.workspace_id, graph_space=graph_space, lane=lane)

    def scan_filter(
        self, graph_space: GraphSpace, *, lane: str | None = None
    ) -> dict[str, str]:
        """Return the metadata filter that pins a graph scan to one graph space.

        ``_temporary_namespace`` binds the engine namespace, and the core read
        path turns that into a namespace equality filter. A bounded ``limit``
        scan still has to name the workspace and graph space explicitly, because
        the namespace is a coarser key than the ``workspace_id``/``graph_space``
        metadata the write path stamps: an under-qualified scan truncates at
        ``limit`` before reaching the rows the caller actually wants, and a later
        in-process filter cannot recover rows that were never returned.

        This reuses :meth:`GraphSpaceNamespace.metadata`, the same builder the
        writers use, so the filter and the stamped metadata cannot drift apart.
        """
        return self.space_descriptor(graph_space, lane=lane).metadata()

    @property
    def conv_fg(self) -> str:
        return f"ws:{self.workspace_id}:conv:fg"

    @property
    def conv_bg(self) -> str:
        return f"ws:{self.workspace_id}:conv:bg"

    @property
    def conversation_fg_space(self) -> str:
        return self.space(GraphSpace.CONVERSATION, lane="foreground")

    @property
    def conversation_bg_space(self) -> str:
        return self.space(GraphSpace.CONVERSATION, lane="background")

    @property
    def workflow_maintenance(self) -> str:
        return f"ws:{self.workspace_id}:wf:maintenance"

    @property
    def workflow_space(self) -> str:
        return self.space(GraphSpace.WORKFLOW)

    @property
    def review(self) -> str:
        return f"ws:{self.workspace_id}:review"

    @property
    def review_space(self) -> str:
        return self.space(GraphSpace.REVIEW)

    @property
    def curated_kg_space(self) -> str:
        return self.space(GraphSpace.CURATED_KG)

    def personal_space(self, principal_id: str) -> str:
        principal = principal_id.strip()
        if not principal:
            raise ValueError("personal namespace requires a principal id")
        return f"ws:{self.workspace_id}:personal:{principal}"

    @property
    def source_space(self) -> str:
        return self.space(GraphSpace.SOURCE)

    @property
    def base_kg_space(self) -> str:
        return self.space(GraphSpace.BASE_KG)

    @property
    def derived_knowledge(self) -> str:
        return f"ws:{self.workspace_id}:derived_knowledge"

    @property
    def wisdom(self) -> str:
        return f"ws:{self.workspace_id}:wisdom"

    @property
    def wisdom_space(self) -> str:
        return self.space(GraphSpace.WISDOM)

    @property
    def policy_space(self) -> str:
        return self.space(GraphSpace.POLICY)

    @property
    def projection_space(self) -> str:
        return self.space(GraphSpace.PROJECTION)

    @property
    def projection_jobs(self) -> str:
        return f"ws:{self.workspace_id}:projection_jobs"

    @property
    def maintenance_jobs(self) -> str:
        return f"ws:{self.workspace_id}:maintenance_jobs"

    @property
    def workbench_jobs(self) -> str:
        return f"ws:{self.workspace_id}:workbench_jobs"

    @property
    def notification_jobs(self) -> str:
        return f"ws:{self.workspace_id}:notification_jobs"

    @property
    def urgent_notification_jobs(self) -> str:
        return f"ws:{self.workspace_id}:urgent_notification_jobs"

    @property
    def projection_state(self) -> str:
        return f"ws:{self.workspace_id}:projection_state"

    @property
    def projection_manifest(self) -> str:
        return f"ws:{self.workspace_id}:projection_manifest"

    @property
    def usage_events(self) -> str:
        return f"ws:{self.workspace_id}:usage_events"

    @property
    def usage_projection(self) -> str:
        return f"ws:{self.workspace_id}:usage_projection"


def parse_personal_namespace(namespace: str) -> tuple[str, str] | None:
    """Return ``(workspace_id, principal_id)`` for a personal namespace."""

    parts = namespace.strip().split(":")
    if len(parts) != 4 or parts[0] != "ws" or parts[2] != "personal":
        return None
    workspace_id, principal_id = parts[1], parts[3]
    if not workspace_id or not principal_id:
        return None
    return workspace_id, principal_id


def namespace_matches_graph_space_metadata(namespace: str, metadata: Mapping[str, object]) -> bool:
    parts = str(namespace or "").split(":")
    if len(parts) < 4 or parts[0] != "ws" or parts[2] != "g":
        return False

    workspace_id = parts[1]
    graph_space = parts[3]
    lane = parts[5] if len(parts) >= 6 and parts[4] == "lane" else None

    meta = dict(metadata or {})
    if str(meta.get("workspace_id") or "") != workspace_id:
        return False
    if str(meta.get("graph_space") or "") != graph_space:
        return False
    return not (lane is not None and str(meta.get("graph_lane") or "") != lane)


__all__ = [
    "GraphSpace",
    "GraphSpaceNamespace",
    "WorkspaceNamespaces",
    "namespace_matches_graph_space_metadata",
]
