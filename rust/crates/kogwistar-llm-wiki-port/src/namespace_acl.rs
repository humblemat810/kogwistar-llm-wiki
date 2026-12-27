//! Workspace RBAC projections into Kogwistar core ACL metadata shapes.
//!
//! Mirrors Python `src/kogwistar_llm_wiki/security/namespace_acl.py`
//! (`workspace_acl_groups`, `workspace_acl_metadata`) and the namespace ACL
//! table in `doc/adr_rbac_acl_layering.md`: curated knowledge shares with
//! workspace readers and editors; source/base/review/policy and unapproved
//! wisdom are editors-only; personal space is private to its owner.

use serde_json::{json, Value};

/// The canonical reader/editor group names for one workspace.
/// Mirrors Python `security/namespace_acl.py::workspace_acl_groups`.
#[must_use]
pub fn workspace_acl_groups(workspace_id: &str) -> (String, String) {
    let workspace = workspace_id.trim();
    (
        format!("workspace:{workspace}:readers"),
        format!("workspace:{workspace}:editors"),
    )
}

/// Return the core-ACL metadata projection for one graph space.
/// Mirrors Python `security/namespace_acl.py::workspace_acl_metadata`.
#[must_use]
pub fn workspace_acl_metadata(
    workspace_id: &str,
    graph_space: &str,
    principal_id: &str,
    approved: bool,
) -> Value {
    let space = graph_space.trim().to_lowercase();
    let (readers, editors) = workspace_acl_groups(workspace_id);
    if space == "personal" {
        return json!({
            "visibility": "private",
            "owner_id": principal_id.trim(),
        });
    }
    let shared_with_groups = if space == "curated_kg" || (space == "wisdom" && approved) {
        vec![readers, editors]
    } else {
        vec![editors]
    };
    json!({
        "visibility": "group",
        "shared_with_groups": shared_with_groups,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curated_space_shares_with_readers_and_editors() {
        let metadata = workspace_acl_metadata("team-a", "curated_kg", "", false);
        assert_eq!(metadata["visibility"], json!("group"));
        assert_eq!(
            metadata["shared_with_groups"],
            json!(["workspace:team-a:readers", "workspace:team-a:editors"])
        );
    }

    #[test]
    fn unknown_and_editor_only_spaces_fail_closed() {
        for space in ["source", "base_kg", "review", "policy", "something_else"] {
            let metadata = workspace_acl_metadata("team-a", space, "", false);
            assert_eq!(
                metadata["shared_with_groups"],
                json!(["workspace:team-a:editors"]),
                "space {space} must be editors-only"
            );
        }
    }

    #[test]
    fn wisdom_requires_approval_for_reader_access() {
        let unapproved = workspace_acl_metadata("team-a", "wisdom", "", false);
        assert_eq!(
            unapproved["shared_with_groups"],
            json!(["workspace:team-a:editors"])
        );
        let approved = workspace_acl_metadata("team-a", "wisdom", "", true);
        assert_eq!(
            approved["shared_with_groups"],
            json!(["workspace:team-a:readers", "workspace:team-a:editors"])
        );
    }

    #[test]
    fn personal_space_is_private_and_never_group_shared() {
        let metadata = workspace_acl_metadata("team-a", "personal", "alice", false);
        assert_eq!(
            metadata,
            json!({"visibility": "private", "owner_id": "alice"})
        );
        assert!(metadata.get("shared_with_groups").is_none());
    }
}
