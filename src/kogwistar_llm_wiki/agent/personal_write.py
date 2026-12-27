"""Authorization and target resolution for personal-knowledge writes."""

from __future__ import annotations

from ..configuration.identity import IdentityError, LlmWikiIdentity
from ..configuration.workspace import parse_personal_namespace


def authorize_personal_write_target(
    identity: LlmWikiIdentity,
    workspace_id: str,
) -> str:
    """Resolve and authorize the caller's personal storage namespace."""

    if not identity.storage_ns:
        raise IdentityError(
            "personal_write requires a storage_ns claim",
            status=403,
        )
    parsed = parse_personal_namespace(identity.storage_ns)
    if parsed is None:
        raise IdentityError(
            "personal_write storage_ns is not a personal namespace",
            status=403,
        )
    namespace_workspace, namespace_principal = parsed
    if namespace_principal != identity.principal_id:
        raise IdentityError(
            "personal_write storage_ns does not belong to the caller",
            status=403,
        )
    if namespace_workspace != workspace_id:
        raise IdentityError(
            f"personal_write namespace mismatch for workspace '{workspace_id}'",
            status=403,
        )
    return identity.storage_ns
