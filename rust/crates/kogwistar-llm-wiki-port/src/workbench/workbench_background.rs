//! Workbench background worker mirroring Python .

use crate::models::JsonObject;
use crate::workbench::workbench_api::SemanticLensRequest;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

/// Mirrors Python `WorkbenchInteraction`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkbenchInteraction {
    pub interaction_id: String,
    pub workspace_id: String,
    pub session_id: String,
    pub request: JsonObject,
    pub proposal: Option<JsonObject>,
    pub confirmation: Option<JsonObject>,
    pub status: InteractionStatus,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Interaction status.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InteractionStatus {
    Pending,
    Proposed,
    Confirmed,
    Rejected,
    Completed,
}

/// Mirrors Python `WorkbenchInteractionStore`.
pub trait WorkbenchInteractionStore: Send + Sync {
    fn persist_request(
        &self,
        workspace_id: &str,
        interaction_id: &str,
        session_id: &str,
        request: JsonObject,
    ) -> Result<WorkbenchInteraction, BackgroundError>;

    fn persist_proposal(
        &self,
        workspace_id: &str,
        interaction_id: &str,
        proposal: JsonObject,
    ) -> Result<WorkbenchInteraction, BackgroundError>;

    fn persist_confirmation(
        &self,
        workspace_id: &str,
        interaction_id: &str,
        confirmation: JsonObject,
    ) -> Result<(WorkbenchInteraction, bool), BackgroundError>;

    fn get(&self, workspace_id: &str, interaction_id: &str) -> Option<WorkbenchInteraction>;
}

/// Mirrors Python `ProgressCallback`.
pub type ProgressCallback = Box<dyn Fn(String) + Send + Sync>;

/// Mirrors Python `CodexWorkbenchDispatcher`.
pub trait CodexWorkbenchDispatcher: Send + Sync {
    fn dispatch(&self, interaction: WorkbenchInteraction) -> Result<(), BackgroundError>;
}

/// Mirrors Python `CodexWorkbenchWorker`.
pub struct CodexWorkbenchWorker {
    pub dispatcher: Arc<dyn CodexWorkbenchDispatcher>,
    pub store: Arc<dyn WorkbenchInteractionStore>,
}

impl CodexWorkbenchWorker {
    pub fn new(
        dispatcher: Arc<dyn CodexWorkbenchDispatcher>,
        store: Arc<dyn WorkbenchInteractionStore>,
    ) -> Self {
        Self { dispatcher, store }
    }

    pub fn enqueue_semantic_lens(
        &self,
        workspace_id: String,
        session_id: String,
        request: SemanticLensRequest,
    ) -> Result<WorkbenchInteraction, BackgroundError> {
        let interaction_id = format!("interaction-{}", uuid::Uuid::new_v4().simple());
        let _ = current_time_ms();

        let request_obj: JsonObject = serde_json::to_value(&request)
            .unwrap()
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        let interaction =
            self.store
                .persist_request(&workspace_id, &interaction_id, &session_id, request_obj)?;

        self.dispatcher.dispatch(interaction.clone())?;
        Ok(interaction)
    }
}

/// Background error.
#[derive(Debug, thiserror::Error)]
pub enum BackgroundError {
    #[error("store error: {0}")]
    Store(String),
    #[error("dispatch error: {0}")]
    Dispatch(String),
    #[error("not found: {0}")]
    NotFound(String),
}

/// Helper: current time in milliseconds.
fn current_time_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// In-memory interaction store for testing.
pub struct InMemoryInteractionStore {
    interactions: Mutex<HashMap<String, WorkbenchInteraction>>,
}

impl InMemoryInteractionStore {
    pub fn new() -> Self {
        Self {
            interactions: Mutex::new(HashMap::new()),
        }
    }
}

impl Default for InMemoryInteractionStore {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkbenchInteractionStore for InMemoryInteractionStore {
    fn persist_request(
        &self,
        workspace_id: &str,
        interaction_id: &str,
        session_id: &str,
        request: JsonObject,
    ) -> Result<WorkbenchInteraction, BackgroundError> {
        let now = current_time_ms();
        let interaction = WorkbenchInteraction {
            interaction_id: interaction_id.to_string(),
            workspace_id: workspace_id.to_string(),
            session_id: session_id.to_string(),
            request,
            proposal: None,
            confirmation: None,
            status: InteractionStatus::Pending,
            created_at_ms: now,
            updated_at_ms: now,
        };
        let mut map = self.interactions.lock().unwrap();
        map.insert(
            format!("{}:{}", workspace_id, interaction_id),
            interaction.clone(),
        );
        Ok(interaction)
    }

    fn persist_proposal(
        &self,
        workspace_id: &str,
        interaction_id: &str,
        proposal: JsonObject,
    ) -> Result<WorkbenchInteraction, BackgroundError> {
        let mut map = self.interactions.lock().unwrap();
        let key = format!("{}:{}", workspace_id, interaction_id);
        let interaction = map.get_mut(&key).ok_or(BackgroundError::NotFound(key))?;
        interaction.proposal = Some(proposal);
        interaction.status = InteractionStatus::Proposed;
        interaction.updated_at_ms = current_time_ms();
        Ok(interaction.clone())
    }

    fn persist_confirmation(
        &self,
        workspace_id: &str,
        interaction_id: &str,
        confirmation: JsonObject,
    ) -> Result<(WorkbenchInteraction, bool), BackgroundError> {
        let mut map = self.interactions.lock().unwrap();
        let key = format!("{}:{}", workspace_id, interaction_id);
        let interaction = map.get_mut(&key).ok_or(BackgroundError::NotFound(key))?;
        let created = interaction.confirmation.is_none();
        interaction.confirmation = Some(confirmation);
        interaction.status = if interaction
            .confirmation
            .as_ref()
            .unwrap()
            .get("confirmed")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            InteractionStatus::Confirmed
        } else {
            InteractionStatus::Rejected
        };
        interaction.updated_at_ms = current_time_ms();
        Ok((interaction.clone(), created))
    }

    fn get(&self, workspace_id: &str, interaction_id: &str) -> Option<WorkbenchInteraction> {
        let map = self.interactions.lock().unwrap();
        map.get(&format!("{}:{}", workspace_id, interaction_id))
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workbench::workbench_api::{RetrievalMode, SemanticLensRequest};

    #[test]
    fn in_memory_store_persists_request() {
        let store = InMemoryInteractionStore::new();
        let request = JsonObject::new();
        let interaction = store
            .persist_request("ws1", "int1", "sess1", request)
            .unwrap();
        assert_eq!(interaction.interaction_id, "int1");
        assert_eq!(interaction.workspace_id, "ws1");
        assert_eq!(interaction.session_id, "sess1");
        assert_eq!(interaction.status, InteractionStatus::Pending);
    }

    #[test]
    fn in_memory_store_persists_proposal() {
        let store = InMemoryInteractionStore::new();
        store
            .persist_request("ws1", "int1", "sess1", JsonObject::new())
            .unwrap();
        let proposal = JsonObject::from([("proposed".to_string(), serde_json::json!(true))]);
        let interaction = store.persist_proposal("ws1", "int1", proposal).unwrap();
        assert_eq!(interaction.status, InteractionStatus::Proposed);
        assert!(interaction.proposal.is_some());
    }

    #[test]
    fn in_memory_store_persists_confirmation() {
        let store = InMemoryInteractionStore::new();
        store
            .persist_request("ws1", "int1", "sess1", JsonObject::new())
            .unwrap();
        store
            .persist_proposal("ws1", "int1", JsonObject::new())
            .unwrap();
        let confirmation = JsonObject::from([("confirmed".to_string(), serde_json::json!(true))]);
        let (interaction, created) = store
            .persist_confirmation("ws1", "int1", confirmation)
            .unwrap();
        assert!(created);
        assert_eq!(interaction.status, InteractionStatus::Confirmed);
    }

    #[test]
    fn in_memory_store_get() {
        let store = InMemoryInteractionStore::new();
        store
            .persist_request("ws1", "int1", "sess1", JsonObject::new())
            .unwrap();
        let interaction = store.get("ws1", "int1").unwrap();
        assert_eq!(interaction.interaction_id, "int1");

        let missing = store.get("ws1", "int2");
        assert!(missing.is_none());
    }

    #[test]
    fn worker_enqueues_semantic_lens() {
        struct MockDispatcher;
        impl CodexWorkbenchDispatcher for MockDispatcher {
            fn dispatch(&self, _interaction: WorkbenchInteraction) -> Result<(), BackgroundError> {
                Ok(())
            }
        }

        let store = Arc::new(InMemoryInteractionStore::new());
        let dispatcher = Arc::new(MockDispatcher);
        let worker = CodexWorkbenchWorker::new(dispatcher, store.clone());

        let request = SemanticLensRequest {
            workspace_id: "ws1".to_string(),
            graph_spaces: vec!["curated_kg".to_string()],
            query_text: "test".to_string(),
            semantic_retrieval: true,
            retrieval_mode: RetrievalMode::Auto,
            retrieval_required: false,
            similarity_threshold: None,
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

        let interaction = worker
            .enqueue_semantic_lens("ws1".to_string(), "sess1".to_string(), request)
            .unwrap();
        assert_eq!(interaction.workspace_id, "ws1");
        assert_eq!(interaction.status, InteractionStatus::Pending);
    }
}
