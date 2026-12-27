"""Role-based MCP tool gating for curated-read principals."""

from __future__ import annotations

from ..configuration.identity import IdentityError, LlmWikiIdentity


END_USER_ALLOWED_TOOLS = frozenset(
    {"query", "search", "hypergraph_search", "personal_write"}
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
