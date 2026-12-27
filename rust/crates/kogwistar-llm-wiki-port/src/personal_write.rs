//! Authorization and target resolution for personal-knowledge writes.
//!
/// Mirrors Python
/// ``src/kogwistar_llm_wiki/agent/personal_write.py`` and the
/// ``AgentPersonalWriteToolsMixin.personal_write`` payload contract.
use serde_json::{json, Value};

use crate::configuration::identity::{IdentityError, LlmWikiIdentity};
use crate::configuration::workspace::parse_personal_namespace;
use crate::ids::stable_id;

pub fn authorize_personal_write_target(
    identity: &LlmWikiIdentity,
    workspace_id: &str,
) -> Result<String, IdentityError> {
    if identity.storage_ns.is_empty() {
        return Err(IdentityError {
            message: "personal_write requires a storage_ns claim".to_owned(),
            status: 403,
        });
    }
    let Some((namespace_workspace, namespace_principal)) =
        parse_personal_namespace(&identity.storage_ns)
    else {
        return Err(IdentityError {
            message: "personal_write storage_ns is not a personal namespace".to_owned(),
            status: 403,
        });
    };
    if namespace_principal != identity.principal_id {
        return Err(IdentityError {
            message: "personal_write storage_ns does not belong to the caller".to_owned(),
            status: 403,
        });
    }
    if namespace_workspace != workspace_id {
        return Err(IdentityError {
            message: format!("personal_write namespace mismatch for workspace '{workspace_id}'"),
            status: 403,
        });
    }
    Ok(identity.storage_ns.clone())
}

pub struct PersonalWriteIds {
    pub note_document_id: String,
    pub node_id: String,
}

pub fn personal_write_ids(
    workspace_id: &str,
    principal_id: &str,
    content: &str,
) -> PersonalWriteIds {
    PersonalWriteIds {
        note_document_id: stable_id(
            "kogwistar_llm_wiki.personal_note",
            &[workspace_id, principal_id, content],
        )
        .to_string(),
        node_id: stable_id(
            "kogwistar_llm_wiki.personal_knowledge",
            &[workspace_id, principal_id, content],
        )
        .to_string(),
    }
}

pub fn personal_write_payload(
    ids: &PersonalWriteIds,
    workspace_id: &str,
    principal_id: &str,
    storage_namespace: &str,
    content: &str,
    title: &str,
    created_at_ms: i64,
) -> (String, Value) {
    let metadata = json!({
        "workspace_id": workspace_id,
        "artifact_kind": "personal_knowledge",
        "visibility": "private",
        "owner_id": principal_id,
        "title": title,
        "personal_note_document_id": ids.note_document_id,
        "created_at_ms": created_at_ms,
        "storage_namespace": storage_namespace,
    });
    let node = json!({
        "id": ids.node_id,
        "label": title,
        "type": "entity",
        "summary": content,
        "doc_id": ids.note_document_id,
        "metadata": metadata,
        "domain_id": workspace_id,
        "graph_space": "personal",
    });
    (ids.node_id.clone(), node)
}
