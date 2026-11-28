// T10.4 durable backend seam: file-backed runtime store + vector/postgres classification.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::backends::BackendClassification;
use crate::cli_runtime::IngestedDocument;

/// A report persisted by the runtime store.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredReport {
    pub workspace_id: String,
    pub report_scope: String,
    pub dump_mode: String,
    pub report: Value,
    pub stored_at: u64,
}

#[derive(Debug)]
pub enum RuntimeStoreError {
    Io(String),
    Serialize(String),
}

impl std::fmt::Display for RuntimeStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(msg) => write!(f, "io error: {msg}"),
            Self::Serialize(msg) => write!(f, "serialize error: {msg}"),
        }
    }
}

impl std::error::Error for RuntimeStoreError {}

/// File-backed durable runtime store: persists ingest documents and reports per workspace.
#[derive(Debug, Default, Clone)]
pub struct RuntimeStore {
    data_dir: PathBuf,
    documents: HashMap<String, Vec<IngestedDocument>>,
    reports: HashMap<String, Vec<StoredReport>>,
}

impl RuntimeStore {
    pub fn new(data_dir: PathBuf) -> Result<Self, RuntimeStoreError> {
        fs::create_dir_all(&data_dir).map_err(|e| RuntimeStoreError::Io(e.to_string()))?;
        let mut store = Self {
            data_dir,
            ..Default::default()
        };
        store.reload_from_disk()?;
        Ok(store)
    }

    fn reload_from_disk(&mut self) -> Result<(), RuntimeStoreError> {
        if !self.data_dir.is_dir() {
            return Ok(());
        }
        for entry in
            fs::read_dir(&self.data_dir).map_err(|e| RuntimeStoreError::Io(e.to_string()))?
        {
            let entry = entry.map_err(|e| RuntimeStoreError::Io(e.to_string()))?;
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let workspace_id = match path.file_name() {
                Some(name) => name.to_string_lossy().to_string(),
                None => continue,
            };
            let docs_path = path.join("documents.json");
            if docs_path.is_file() {
                let docs_json = fs::read_to_string(&docs_path)
                    .map_err(|e| RuntimeStoreError::Io(e.to_string()))?;
                let docs: Vec<IngestedDocument> = serde_json::from_str(&docs_json)
                    .map_err(|e| RuntimeStoreError::Serialize(e.to_string()))?;
                self.documents.insert(workspace_id.clone(), docs);
            }
            let reports_path = path.join("reports.json");
            if reports_path.is_file() {
                let reports_json = fs::read_to_string(&reports_path)
                    .map_err(|e| RuntimeStoreError::Io(e.to_string()))?;
                let reports: Vec<StoredReport> = serde_json::from_str(&reports_json)
                    .map_err(|e| RuntimeStoreError::Serialize(e.to_string()))?;
                self.reports.insert(workspace_id, reports);
            }
        }
        Ok(())
    }

    pub fn store_ingested_document(
        &mut self,
        doc: IngestedDocument,
    ) -> Result<(), RuntimeStoreError> {
        let workspace_id = doc.source_unit.workspace_id.clone();
        self.documents
            .entry(workspace_id.clone())
            .or_default()
            .push(doc.clone());
        self.persist_workspace(&workspace_id)?;
        Ok(())
    }

    pub fn ingested_documents(&self, workspace_id: &str) -> Vec<IngestedDocument> {
        self.documents
            .get(workspace_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn store_report(
        &mut self,
        workspace_id: &str,
        report_scope: &str,
        dump_mode: &str,
        report: Value,
    ) -> Result<(), RuntimeStoreError> {
        let stored = StoredReport {
            workspace_id: workspace_id.to_owned(),
            report_scope: report_scope.to_owned(),
            dump_mode: dump_mode.to_owned(),
            report,
            stored_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
        };
        self.reports
            .entry(workspace_id.to_owned())
            .or_default()
            .push(stored.clone());
        self.persist_workspace(workspace_id)?;
        Ok(())
    }

    pub fn reports(&self, workspace_id: &str) -> Vec<StoredReport> {
        self.reports.get(workspace_id).cloned().unwrap_or_default()
    }

    /// Classify the configured vector backend (chroma/postgres ? durable seam, etc.).
    pub fn classify_backend(&self, name: &str, dimension: u32) -> BackendClassification {
        crate::backends::classify_backend(name, dimension)
    }

    fn persist_workspace(&self, workspace_id: &str) -> Result<(), RuntimeStoreError> {
        let dir = self.data_dir.join(workspace_id);
        fs::create_dir_all(&dir).map_err(|e| RuntimeStoreError::Io(e.to_string()))?;

        let docs = self.ingested_documents(workspace_id);
        let docs_json = serde_json::to_string_pretty(&docs)
            .map_err(|e| RuntimeStoreError::Serialize(e.to_string()))?;
        fs::write(dir.join("documents.json"), docs_json)
            .map_err(|e| RuntimeStoreError::Io(e.to_string()))?;

        let reports = self.reports(workspace_id);
        let reports_json = serde_json::to_string_pretty(&reports)
            .map_err(|e| RuntimeStoreError::Serialize(e.to_string()))?;
        fs::write(dir.join("reports.json"), reports_json)
            .map_err(|e| RuntimeStoreError::Io(e.to_string()))?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backends::BackendClassification;
    use crate::models::{IngestPipelineRequest, ProvenancePolicy};
    use serde_json::json;
    use std::collections::BTreeMap;

    fn test_request() -> IngestPipelineRequest {
        IngestPipelineRequest {
            workspace_id: "ws-1".to_owned(),
            source_uri: "file:///source.md".to_owned(),
            title: "Source".to_owned(),
            raw_text: "alpha beta gamma".to_owned(),
            source_format: "markdown".to_owned(),
            operation_mode: "parse_first".to_owned(),
            parser_mode: "heuristic".to_owned(),
            parser_lane: "page_index".to_owned(),
            promotion_mode: "sync".to_owned(),
            auto_accept_threshold: 0.85,
            llm_provider: None,
            llm_model: None,
            provenance_policy: ProvenancePolicy::Optional,
            provenance: None,
            parse_limits: BTreeMap::new(),
        }
    }

    fn build_document(_request: &IngestPipelineRequest) -> IngestedDocument {
        use crate::ids::stable_id;
        use crate::ingest::artifacts::artifact_node;
        use crate::ingest::run::ingest_run_plan;
        use crate::models::IngestPipelineArtifacts;
        use crate::source_unit::SourceUnit;

        let source_document_id = stable_id(
            "kogwistar_llm_wiki.source_document",
            &["ws-1", "file:///source.md"],
        )
        .to_string();
        let _plan = ingest_run_plan(&test_request(), &source_document_id).unwrap();
        let source_unit = SourceUnit::new("ws-1", source_document_id.as_str(), "alpha beta gamma");
        let node_id = stable_id(
            "kogwistar_llm_wiki.graph_node",
            &["ws-1", source_unit.revision_id.as_str()],
        )
        .to_string();
        let node = artifact_node(
            &test_request(),
            source_unit.source_document_id.as_str(),
            "base_kg",
            Some(node_id.as_str()),
            "document",
            "page_index",
            "shared",
            "Source",
            "alpha beta gamma",
            None,
        );
        IngestedDocument {
            source_unit,
            artifacts: IngestPipelineArtifacts {
                source_document_id,
                maintenance_job_id: String::new(),
                candidate_link_id: String::new(),
                promotion_candidate_id: String::new(),
                promoted_entity_id: None,
                operation_mode: "parse_first".to_owned(),
                graph_status: "expanding".to_owned(),
            },
            node,
        }
    }

    #[test]
    fn store_and_retrieve_ingested_document() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = RuntimeStore::new(temp.path().to_path_buf()).unwrap();
        let doc = build_document(&test_request());
        store.store_ingested_document(doc.clone()).unwrap();

        let retrieved = store.ingested_documents("ws-1");
        assert_eq!(retrieved.len(), 1);
        assert_eq!(retrieved[0].source_unit.workspace_id, "ws-1");
        assert_eq!(
            retrieved[0].source_unit.source_document_id,
            doc.source_unit.source_document_id
        );
    }

    #[test]
    fn store_and_retrieve_report() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = RuntimeStore::new(temp.path().to_path_buf()).unwrap();
        let report = json!({"nodes": 1, "edges": 0});
        store
            .store_report("ws-1", "all", "summary", report.clone())
            .unwrap();

        let reports = store.reports("ws-1");
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].workspace_id, "ws-1");
        assert_eq!(reports[0].report_scope, "all");
        assert_eq!(reports[0].report, report);
    }

    #[test]
    fn persistence_survives_reload() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path().to_path_buf();
        {
            let mut store = RuntimeStore::new(data_dir.clone()).unwrap();
            let doc = build_document(&test_request());
            store.store_ingested_document(doc).unwrap();
            store
                .store_report("ws-1", "all", "summary", json!({"nodes": 1}))
                .unwrap();
        }
        // Reload from disk.
        let store = RuntimeStore::new(data_dir).unwrap();
        let docs = store.ingested_documents("ws-1");
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].source_unit.workspace_id, "ws-1");
        let reports = store.reports("ws-1");
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].report, json!({"nodes": 1}));
    }

    #[test]
    fn classify_chroma_and_postgres_are_durable_seams() {
        let store = RuntimeStore::default();
        assert_eq!(
            store.classify_backend("chroma", 384),
            BackendClassification::DurableSeam
        );
        assert_eq!(
            store.classify_backend("postgres", 384),
            BackendClassification::DurableSeam
        );
    }

    #[test]
    fn classify_pinecone_is_external_factory() {
        let store = RuntimeStore::default();
        assert_eq!(
            store.classify_backend("pinecone", 384),
            BackendClassification::ExternalFactory
        );
    }

    #[test]
    fn classify_unknown_is_unsupported() {
        let store = RuntimeStore::default();
        assert_eq!(
            store.classify_backend("nonexistent", 384),
            BackendClassification::Unsupported
        );
    }
}
