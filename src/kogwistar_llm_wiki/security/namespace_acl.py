"""Project workspace RBAC roles into Kogwistar core ACL metadata shapes.

The graph space decides the ACL record shape that the core write subsystem
records from item metadata (``kogwistar.engine_core.subsystems.acl``
``ACLAwareWriteSubsystem._metadata_acl_defaults`` reads ``visibility`` /
``acl_mode``, owner keys, and ``shared_with_groups``).  Roles remain an
application concern; this module is the single place where their *effects*
are projected, per ``doc/adr_rbac_acl_layering.md``:

* ``curated_kg`` (and approved ``wisdom``) share with workspace readers and
  editors.
* ``source``, ``base_kg``, ``review``, ``policy``, unapproved ``wisdom``,
  and any unrecognized space are editors-only (fail closed).
* ``personal`` is private to its owner and never group-shared.
"""

from __future__ import annotations

from ..configuration.workspace import GraphSpace


def workspace_acl_groups(workspace_id: str) -> tuple[str, str]:
    """Return the canonical reader/editor group names for one workspace."""

    workspace = workspace_id.strip()
    return (
        f"workspace:{workspace}:readers",
        f"workspace:{workspace}:editors",
    )


def workspace_acl_metadata(
    workspace_id: str,
    graph_space: str | GraphSpace,
    *,
    principal_id: str = "",
    approved: bool = False,
) -> dict[str, str | list[str]]:
    """Return the core-ACL metadata projection for one graph space.

    The returned keys are consumed by the core write subsystem when it
    records the default ACL for an item whose metadata carries them.
    """

    space = (
        graph_space.value
        if isinstance(graph_space, GraphSpace)
        else str(graph_space).strip().lower()
    )
    readers, editors = workspace_acl_groups(workspace_id)
    if space == GraphSpace.PERSONAL.value:
        return {
            "visibility": "private",
            "owner_id": principal_id.strip(),
        }
    if space == GraphSpace.CURATED_KG.value or (
        space == GraphSpace.WISDOM.value and approved
    ):
        return {
            "visibility": "group",
            "shared_with_groups": [readers, editors],
        }
    return {
        "visibility": "group",
        "shared_with_groups": [editors],
    }
