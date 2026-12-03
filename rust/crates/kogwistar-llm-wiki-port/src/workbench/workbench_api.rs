//! Workbench API adapter mirroring Python .

use crate::models::JsonObject;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Mirrors Python `AgentResponder` protocol.
pub trait AgentResponder: Send + Sync {
    fn respond(&self, request: SemanticLensRequest, snapshot: SemanticLensSnapshot) -> String;
}

/// Mirrors Python `ProgressAgentResponder` protocol.
pub trait ProgressAgentResponder: Send + Sync {
    fn respond(
        &self,
        request: SemanticLensRequest,
        snapshot: SemanticLensSnapshot,
        progress: ProgressCallback,
    ) -> String;
}

/// Mirrors Python `TraceSink` protocol.
pub trait TraceSink: Send + Sync {
    fn trace(&self, event: JsonObject);
}

/// Mirrors Python `MultimodalNamespaceResolver` protocol.
pub trait MultimodalNamespaceResolver: Send + Sync {
    fn resolve(&self, workspace_id: &str) -> Vec<String>;
}

/// Mirrors Python `MultimodalSourceMapResolver` protocol.
pub trait MultimodalSourceMapResolver: Send + Sync {
    fn resolve(&self, unit: MultimodalSourceUnit) -> Option<JsonObject>;
}

/// Mirrors Python `ProgressCallback`.
pub type ProgressCallback = Box<dyn Fn(String) + Send + Sync>;

/// Mirrors Python `SemanticLensRequest`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SemanticLensRequest {
    pub workspace_id: String,
    pub graph_spaces: Vec<String>,
    pub query_text: String,
    pub semantic_retrieval: bool,
    pub retrieval_mode: RetrievalMode,
    pub retrieval_required: bool,
    pub similarity_threshold: Option<f64>,
    pub source_evidence_required: bool,
    pub explicit_anchor_ids: Vec<String>,
    pub hop_limit: i64,
    pub max_nodes: i64,
    pub max_edges: i64,
    pub max_hyperedges: i64,
    pub pinned_node_ids: Vec<String>,
    pub source_watermark: Option<String>,
    pub include_tombstones: bool,
}

/// Mirrors Python `RetrievalMode`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RetrievalMode {
    Auto,
    Graph,
    Semantic,
    Flat,
}

/// Mirrors Python `WorkbenchMode`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WorkbenchMode {
    Deterministic,
    Codex,
}

/// Mirrors Python `SemanticLensSnapshot`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SemanticLensSnapshot {
    pub lens_id: String,
    pub source_watermark: Option<String>,
    pub nodes: Vec<JsonObject>,
    pub edges: Vec<JsonObject>,
    pub hyperedges: Vec<JsonObject>,
}

/// Mirrors Python `InvestigationOutcome`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InvestigationOutcome {
    pub outcome: String,
    pub session_id: String,
    pub lens_id: String,
    pub source_watermark: Option<String>,
    pub cited_entity_ids: Vec<String>,
    pub proposal: Option<JsonObject>,
}

/// Mirrors Python `InvestigationHistoryRecord`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InvestigationHistoryRecord {
    pub id: String,
    pub session_id: String,
    pub lens_id: String,
    pub outcome: String,
    pub created_at_ms: i64,
}

/// Mirrors Python `MultimodalSearchHit`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MultimodalSearchHit {
    pub view_id: String,
    pub score: f64,
    pub source_id: String,
    pub modality: String,
    pub metadata: JsonObject,
}

/// Mirrors Python `MultimodalSourceUnit`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MultimodalSourceUnit {
    pub source_id: String,
    pub modality: String,
    pub data: JsonObject,
}

/// Mirrors Python `WorkbenchApi` contract.
pub trait WorkbenchApi: Send + Sync {
    /// Execute semantic lens query.
    fn semantic_lens(
        &self,
        request: SemanticLensRequest,
        responder: Arc<dyn AgentResponder>,
        trace_sink: Option<Arc<dyn TraceSink>>,
    ) -> Result<SemanticLensSnapshot, WorkbenchError>;

    /// Execute Codex cockpit proposal.
    fn cockpit_propose(
        &self,
        request: SemanticLensRequest,
        responder: Arc<dyn ProgressAgentResponder>,
        trace_sink: Option<Arc<dyn TraceSink>>,
    ) -> Result<JsonObject, WorkbenchError>;

    /// Confirm cockpit proposal.
    fn cockpit_confirm(
        &self,
        workspace_id: &str,
        interaction_id: &str,
        confirmation: ConfirmationPayload,
    ) -> Result<JsonObject, WorkbenchError>;

    /// Get investigation history.
    fn investigation_history(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<InvestigationHistoryRecord>, WorkbenchError>;

    /// Multimodal search.
    fn multimodal_search(
        &self,
        workspace_id: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<MultimodalSearchHit>, WorkbenchError>;

    /// Readiness check.
    fn readiness(&self) -> JsonObject;

    /// Close resources.
    fn close(&self);
}

/// Confirmation payload for cockpit.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConfirmationPayload {
    pub confirmed: bool,
    pub feedback: Option<String>,
}

/// Workbench error.
#[derive(Debug, thiserror::Error)]
pub enum WorkbenchError {
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("internal error: {0}")]
    Internal(String),
    #[error("unauthorized: {0}")]
    Unauthorized(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retrieval_mode_serializes() {
        let mode = RetrievalMode::Auto;
        let json = serde_json::to_string(&mode).unwrap();
        assert_eq!(json, "\"auto\"");
    }

    #[test]
    fn workbench_mode_serializes() {
        let mode = WorkbenchMode::Deterministic;
        let json = serde_json::to_string(&mode).unwrap();
        assert_eq!(json, "\"deterministic\"");
    }

    #[test]
    fn semantic_lens_request_serializes() {
        let req = SemanticLensRequest {
            workspace_id: "ws1".to_string(),
            graph_spaces: vec!["curated_kg".to_string()],
            query_text: "test query".to_string(),
            semantic_retrieval: true,
            retrieval_mode: RetrievalMode::Auto,
            retrieval_required: false,
            similarity_threshold: Some(0.8),
            source_evidence_required: false,
            explicit_anchor_ids: vec![],
            hop_limit: 1,
            max_nodes: 40,
            max_edges: 80,
            max_hyperedges: 12,
            pinned_node_ids: vec![],
            source_watermark: None,
            include_tombstones: false,
        };
        let json = serde_json::to_string(&req).unwrap();
        assert!(json.contains("\"query_text\":\"test query\""));
    }

    #[test]
    fn investigation_history_record_serializes() {
        let record = InvestigationHistoryRecord {
            id: "hist1".to_string(),
            session_id: "sess1".to_string(),
            lens_id: "lens1".to_string(),
            outcome: "completed".to_string(),
            created_at_ms: 1234567890,
        };
        let json = serde_json::to_string(&record).unwrap();
        assert!(json.contains("\"id\":\"hist1\""));
    }

    #[test]
    fn multimodal_search_hit_serializes() {
        let hit = MultimodalSearchHit {
            view_id: "view1".to_string(),
            score: 0.95,
            source_id: "src1".to_string(),
            modality: "text".to_string(),
            metadata: JsonObject::new(),
        };
        let json = serde_json::to_string(&hit).unwrap();
        assert!(json.contains("\"score\":0.95"));
    }

    #[test]
    fn confirmation_payload_serializes() {
        let payload = ConfirmationPayload {
            confirmed: true,
            feedback: Some("looks good".to_string()),
        };
        let json = serde_json::to_string(&payload).unwrap();
        assert!(json.contains("\"confirmed\":true"));
    }
}
