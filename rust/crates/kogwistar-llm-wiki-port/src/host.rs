use serde_json::Value;

use crate::models::{IngestPipelineRequest, JsonObject};

/// Typed source-map record shared by gateway and source tools.
///
/// Mirrors Python `SourceDocumentRecord` in `src/kogwistar_llm_wiki/agent/host.py`.
#[derive(Clone, Debug, PartialEq)]
pub struct SourceDocumentRecord {
    pub id: String,
    pub metadata: JsonObject,
    pub content: String,
    pub revision_document_id: String,
}

impl SourceDocumentRecord {
    #[must_use]
    pub fn from_json(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        let id = object.get("id")?.as_str()?.to_owned();
        let metadata = object
            .get("metadata")
            .and_then(Value::as_object)
            .map(|meta| {
                meta.iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let content = object
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let revision_document_id = object
            .get("revision_document_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        Some(Self {
            id,
            metadata,
            content,
            revision_document_id,
        })
    }
}

/// Attributes and handlers supplied by the composed gateway facade.
///
/// Mirrors Python `AgentGatewayHost` Protocol in `agent/host.py`. The
/// production class implements these members across several mixins; the
/// trait keeps each mixin type-checkable without a second runtime base.
pub trait AgentGatewayHost {
    fn answer(&self, payload: &JsonObject) -> Result<JsonObject, String>;
    fn source_documents(&self, workspace_id: &str) -> Vec<SourceDocumentRecord>;
    fn source_ids_for_topic(
        &self,
        workspace_id: &str,
        topic: &str,
        candidates: Option<&[SourceDocumentRecord]>,
    ) -> Vec<String>;
    fn load_source_request(
        &self,
        workspace_id: &str,
        source_uri: &str,
        source_document_id: &str,
        candidates: Option<&[SourceDocumentRecord]>,
    ) -> Option<IngestPipelineRequest>;
    fn load_source_request_by_id(
        &self,
        workspace_id: &str,
        source_document_id: &str,
    ) -> Option<IngestPipelineRequest>;

    fn query(&self, arguments: &JsonObject) -> Result<JsonObject, String>;
    fn search(&self, arguments: &JsonObject) -> Result<JsonObject, String>;
    fn ingest(&self, arguments: &JsonObject) -> Result<JsonObject, String>;
    fn source(&self, arguments: &JsonObject) -> Result<JsonObject, String>;
    fn reingest(&self, arguments: &JsonObject) -> Result<JsonObject, String>;
    fn maintain(&self, arguments: &JsonObject) -> Result<JsonObject, String>;
    fn status(&self, arguments: &JsonObject) -> Result<JsonObject, String>;
    fn hypergraph_search(&self, arguments: &JsonObject) -> Result<JsonObject, String>;
    fn history(&self, arguments: &JsonObject) -> Result<JsonObject, String>;
    fn memory_recall(&self, arguments: &JsonObject) -> Result<JsonObject, String>;
    fn memory_capture(&self, arguments: &JsonObject) -> Result<JsonObject, String>;
    fn memory_review(&self, arguments: &JsonObject) -> Result<JsonObject, String>;
    fn multimodal_capture(&self, arguments: &JsonObject) -> Result<JsonObject, String>;
    fn multimodal_index(&self, arguments: &JsonObject) -> Result<JsonObject, String>;
    fn multimodal_search(&self, arguments: &JsonObject) -> Result<JsonObject, String>;
    fn multimodal_status(&self, arguments: &JsonObject) -> Result<JsonObject, String>;
    fn propose(&self, arguments: &JsonObject) -> Result<JsonObject, String>;
    fn confirm(&self, arguments: &JsonObject) -> Result<JsonObject, String>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn source_document_record_from_json_round_trips_python_keys() {
        let raw = json!({
            "id": "src-1",
            "metadata": {"workspace_id": "ws-a"},
            "content": "body",
            "revision_document_id": "rev-1"
        });
        let record = SourceDocumentRecord::from_json(&raw).expect("record parses");
        assert_eq!(record.id, "src-1");
        assert_eq!(record.content, "body");
        assert_eq!(record.revision_document_id, "rev-1");
        assert_eq!(record.metadata.get("workspace_id"), Some(&json!("ws-a")));
    }

    #[test]
    fn source_document_record_rejects_missing_id() {
        let raw = json!({"metadata": {}, "content": "body"});
        assert!(SourceDocumentRecord::from_json(&raw).is_none());
    }
}
