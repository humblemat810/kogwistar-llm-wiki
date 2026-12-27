"""Role-based MCP tool gating for curated-read principals."""

from __future__ import annotations

from collections.abc import Mapping

from ..configuration.workspace import GraphSpace
from ..configuration.identity import IdentityError, LlmWikiIdentity


END_USER_ALLOWED_TOOLS = frozenset(
    {"query", "search", "hypergraph_search", "personal_write"}
)

END_USER_CURATED_ONLY_LENS_TOOLS = frozenset(
    {"query", "search", "hypergraph_search"}
)


def authorize_tool(
    identity: LlmWikiIdentity | None,
    tool_name: str,
) -> None:
    """Reject tools outside the end-user curated-read surface."""

    if identity is None or identity.role != "end_user":
        return
    if tool_name not in END_USER_ALLOWED_TOOLS:
        raise IdentityError(
            f"forbidden: tool '{tool_name}' is not available to end_user role",
            status=403,
        )


def curated_only_lens_arguments(
    identity: LlmWikiIdentity | None,
    tool_name: str,
    arguments: Mapping[str, object],
) -> dict[str, object]:
    """Pin the read-only lens for end users before any downstream handler runs."""

    normalized = dict(arguments)
    if identity is None or identity.role != "end_user":
        return normalized
    if tool_name in END_USER_CURATED_ONLY_LENS_TOOLS:
        normalized["graph_spaces"] = [GraphSpace.CURATED_KG.value]
    return normalized
