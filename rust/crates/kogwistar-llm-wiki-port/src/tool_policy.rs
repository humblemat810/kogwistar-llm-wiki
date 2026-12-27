//! Role-based MCP tool gating for curated-read principals.
//!
//! Mirrors Python `src/kogwistar_llm_wiki/agent/tool_policy.py`
//! (`END_USER_ALLOWED_TOOLS`, `END_USER_CURATED_ONLY_LENS_TOOLS`,
//! `authorize_tool`, `curated_only_lens_arguments`).

use crate::configuration::identity::{IdentityError, LlmWikiIdentity};
use serde_json::{Map, Value};

/// Tools the `end_user` role may call. Mirrors Python
/// `agent/tool_policy.py::END_USER_ALLOWED_TOOLS`.
pub const END_USER_ALLOWED_TOOLS: &[&str] =
    &["query", "search", "hypergraph_search", "personal_write"];

/// Lens tools whose read scope is pinned to the curated graph for `end_user`.
/// Mirrors Python `agent/tool_policy.py::END_USER_CURATED_ONLY_LENS_TOOLS`.
pub const END_USER_CURATED_ONLY_LENS_TOOLS: &[&str] =
    &["query", "search", "hypergraph_search"];

/// The curated graph space name. Mirrors Python
/// `configuration/workspace.py::GraphSpace.CURATED_KG`.
pub const CURATED_KG_SPACE: &str = "curated_kg";

/// Reject tools outside the end-user curated-read surface.
/// Mirrors Python `agent/tool_policy.py::authorize_tool`.
pub fn authorize_tool(
    identity: Option<&LlmWikiIdentity>,
    tool_name: &str,
) -> Result<(), IdentityError> {
    let Some(identity) = identity else {
        return Ok(());
    };
    if identity.role != "end_user" {
        return Ok(());
    }
    if END_USER_ALLOWED_TOOLS.contains(&tool_name) {
        return Ok(());
    }
    Err(IdentityError {
        message: format!(
            "forbidden: tool '{tool_name}' is not available to end_user role"
        ),
        status: 403,
    })
}

/// Pin the read-only lens for end users before any downstream handler runs.
/// Mirrors Python `agent/tool_policy.py::curated_only_lens_arguments`.
#[must_use]
pub fn curated_only_lens_arguments(
    identity: Option<&LlmWikiIdentity>,
    tool_name: &str,
    arguments: &Value,
) -> Value {
    let mut normalized = match arguments {
        Value::Object(map) => Value::Object(map.clone()),
        other => other.clone(),
    };
    let Some(identity) = identity else {
        return normalized;
    };
    if identity.role != "end_user" {
        return normalized;
    }
    if !END_USER_CURATED_ONLY_LENS_TOOLS.contains(&tool_name) {
        return normalized;
    }
    if let Value::Object(map) = &mut normalized {
        map.insert(
            "graph_spaces".to_owned(),
            Value::Array(vec![Value::String(CURATED_KG_SPACE.to_owned())]),
        );
    }
    normalized
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn identity(role: &str) -> LlmWikiIdentity {
        LlmWikiIdentity::new(
            "alice",
            ["read"],
            role,
            "tenant-a",
            &["team-a"],
            json!({"sub": "alice", "role": role}),
            "kogwistar_jwt",
        )
    }

    #[test]
    fn end_user_is_limited_to_curated_read_tools() {
        let end_user = identity("end_user");
        for tool in END_USER_ALLOWED_TOOLS {
            assert!(authorize_tool(Some(&end_user), tool).is_ok());
        }
        let error = authorize_tool(Some(&end_user), "document_edit").unwrap_err();
        assert_eq!(error.status, 403);
        assert!(error.message.contains("end_user"));
    }

    #[test]
    fn curator_and_absent_identities_pass_the_gate() {
        let curator = identity("curator");
        authorize_tool(Some(&curator), "document_edit").unwrap();
        assert!(authorize_tool(None, "document_edit").is_ok());
    }

    #[test]
    fn lens_pinning_applies_only_to_end_user_lens_tools() {
        let end_user = identity("end_user");
        let arguments = json!({"workspace_id": "team-a", "graph_spaces": ["source"]});
        let pinned = curated_only_lens_arguments(Some(&end_user), "search", &arguments);
        assert_eq!(pinned["graph_spaces"], json!(["curated_kg"]));
        let untouched =
            curated_only_lens_arguments(Some(&end_user), "personal_write", &arguments);
        assert_eq!(untouched["graph_spaces"], json!(["source"]));
        let curator = identity("curator");
        let unpinned = curated_only_lens_arguments(Some(&curator), "search", &arguments);
        assert_eq!(unpinned["graph_spaces"], json!(["source"]));
    }

    #[test]
    fn lens_pinning_preserves_other_arguments() {
        let end_user = identity("end_user");
        let arguments = json!({"workspace_id": "team-a", "query_text": "hello"});
        let pinned = curated_only_lens_arguments(Some(&end_user), "query", &arguments);
        assert_eq!(pinned["workspace_id"], json!("team-a"));
        assert_eq!(pinned["query_text"], json!("hello"));
        let _: &Map<String, Value> = pinned.as_object().unwrap();
    }
}
