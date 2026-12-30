"""Bridge application principals into Kogwistar's explicit write admission."""

from __future__ import annotations

from collections.abc import Sequence
from typing import cast

from kogwistar.acl.graph import ACLDecision
from kogwistar.engine_core.models import Edge, Node


def ensure_acl_write_allowed(
    engine: object,
    item: Node | Edge,
    *,
    principal_id: str,
    principal_write_groups: Sequence[str] = (),
    grain: str = "node",
) -> None:
    """Reject a proposed write when the engine's optional admission fails."""

    decide_acl_write = getattr(engine, "decide_acl_write", None)
    if not callable(decide_acl_write):
        return
    decision = cast(
        ACLDecision,
        decide_acl_write(
            item,
            principal_id=principal_id,
            principal_write_groups=principal_write_groups,
            grain=grain,
        ),
    )
    if not decision.visible:
        raise PermissionError(
            f"acl_write_denied:{decision.reason}:{item.id}"
        )
