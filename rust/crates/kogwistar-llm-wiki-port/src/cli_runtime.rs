use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::cli::CliInvocation;
use crate::configuration::identity::{authorize, LlmWikiIdentity};
use crate::daemon_loop::{MaintenanceDaemon, ProjectionDaemon};
use crate::ids::stable_id;
use crate::ingest::artifacts::{artifact_node, ArtifactNode};
use crate::ingest::run::{ingest_run_plan, parsed_artifacts};
use crate::lens_projection::LensEdge;
use crate::models::{IngestPipelineArtifacts, IngestPipelineRequest};
use crate::source_unit::SourceUnit;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CliRuntimeError {
    MissingArgument(&'static str),
    InvalidChoice(&'static str, String),
    Io(String),
    IngestRun,
    UnsupportedCommand,
    Forbidden(String),
}

impl std::fmt::Display for CliRuntimeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingArgument(name) => write!(formatter, "missing required argument: {name}"),
            Self::InvalidChoice(name, value) => {
                write!(formatter, "invalid choice for {name}: {value}")
            }
            Self::Io(value) => write!(formatter, "{value}"),
            Self::IngestRun => write!(formatter, "invalid ingest request"),
            Self::UnsupportedCommand => write!(formatter, "unsupported CLI runtime command"),
            Self::Forbidden(message) => write!(formatter, "forbidden: {message}"),
        }
    }
}

impl std::error::Error for CliRuntimeError {}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IngestedDocument {
    pub source_unit: SourceUnit,
    pub artifacts: IngestPipelineArtifacts,
    pub node: ArtifactNode,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct RuntimeSnapshot {
    version: u32,
    documents: BTreeMap<String, Vec<IngestedDocument>>,
    #[serde(default)]
    lens_edges: BTreeMap<String, Vec<LensEdge>>,
    maintenance_jobs: Vec<Value>,
    interactions: Vec<Value>,
    events: Vec<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RuntimeSnapshotFormat {
    State(RuntimeSnapshot),
    Legacy(BTreeMap<String, Vec<IngestedDocument>>),
}

#[derive(Debug, Default)]
pub struct InMemoryCliRuntime {
    documents: HashMap<String, Vec<IngestedDocument>>,
    lens_edges: HashMap<String, Vec<LensEdge>>,
    maintenance_jobs: Vec<Value>,
    interactions: Vec<Value>,
    events: Vec<Value>,
}

impl InMemoryCliRuntime {
    pub fn ingest(
        &mut self,
        request: IngestPipelineRequest,
    ) -> Result<IngestedDocument, CliRuntimeError> {
        let source_document_id = stable_id(
            "kogwistar_llm_wiki.source_document",
            &[request.workspace_id.as_str(), request.source_uri.as_str()],
        )
        .to_string();
        let plan = ingest_run_plan(&request, &source_document_id)
            .map_err(|_| CliRuntimeError::IngestRun)?;
        let source_unit = SourceUnit::new(
            request.workspace_id.as_str(),
            source_document_id.as_str(),
            request.raw_text.as_str(),
        );
        let node_id = stable_id(
            "kogwistar_llm_wiki.graph_node",
            &[
                request.workspace_id.as_str(),
                source_unit.revision_id.as_str(),
            ],
        )
        .to_string();
        let node = artifact_node(
            &request,
            source_unit.source_document_id.as_str(),
            "base_kg",
            Some(node_id.as_str()),
            "document",
            request.parser_lane.as_str(),
            "shared",
            request.title.as_str(),
            request.raw_text.as_str(),
            None,
        );
        let maintenance_job_id = stable_id(
            "kogwistar_llm_wiki.maintenance_job",
            &[
                request.workspace_id.as_str(),
                source_unit.revision_id.as_str(),
            ],
        )
        .to_string();
        let candidate_link_id = stable_id(
            "kogwistar_llm_wiki.candidate_link",
            &[
                request.workspace_id.as_str(),
                source_unit.revision_id.as_str(),
            ],
        )
        .to_string();
        let promotion_candidate_id = stable_id(
            "kogwistar_llm_wiki.promotion_candidate",
            &[
                request.workspace_id.as_str(),
                source_unit.revision_id.as_str(),
            ],
        )
        .to_string();
        let document = IngestedDocument {
            source_unit,
            artifacts: parsed_artifacts(
                &plan,
                maintenance_job_id.as_str(),
                candidate_link_id.as_str(),
                promotion_candidate_id.as_str(),
                None,
            ),
            node,
        };
        self.documents
            .entry(request.workspace_id.clone())
            .or_default()
            .push(document.clone());
        Ok(document)
    }

    pub fn reingest(
        &mut self,
        request: IngestPipelineRequest,
    ) -> Result<IngestedDocument, CliRuntimeError> {
        let source_document_id = stable_id(
            "kogwistar_llm_wiki.source_document",
            &[request.workspace_id.as_str(), request.source_uri.as_str()],
        )
        .to_string();
        let document = self.ingest(request)?;
        let documents = self
            .documents
            .entry(document.source_unit.workspace_id.clone())
            .or_default();
        documents.retain(|existing| {
            existing.source_unit.source_document_id != source_document_id
                || existing.source_unit.revision_id == document.source_unit.revision_id
        });
        Ok(document)
    }

    pub fn queue_maintenance(
        &mut self,
        workspace_id: &str,
        topic: &str,
        objective: &str,
        max_rounds: Option<usize>,
        identity: Option<&LlmWikiIdentity>,
        acl: &Value,
    ) -> Result<Value, CliRuntimeError> {
        // Workspace ACL: enforce workspace membership before queuing maintenance jobs.
        if let Err(error) = authorize(identity, Some(workspace_id), "write", acl) {
            return Err(CliRuntimeError::Forbidden(error.message));
        }
        let job_id = stable_id(
            "kogwistar_llm_wiki.maintenance_job",
            &[workspace_id, topic, objective],
        )
        .to_string();
        let job = json!({
            "job_id": job_id,
            "workspace_id": workspace_id,
            "topic": topic,
            "objective": objective,
            "max_rounds": max_rounds,
            "status": "queued",
        });
        self.maintenance_jobs.push(job.clone());
        self.events.push(json!({
            "event": "maintenance_queued",
            "workspace_id": workspace_id,
            "job_id": job_id,
            "status": "queued",
        }));
        Ok(job)
    }

    pub fn history(&self, workspace_id: &str, session_id: Option<&str>, limit: usize) -> Value {
        let mut events = self
            .events
            .iter()
            .filter(|event| {
                event.get("workspace_id").and_then(Value::as_str) == Some(workspace_id)
                    && session_id
                        .filter(|session| !session.is_empty())
                        .is_none_or(|session| {
                            event.get("session_id").and_then(Value::as_str) == Some(session)
                        })
            })
            .rev()
            .take(limit)
            .cloned()
            .collect::<Vec<_>>();
        events.reverse();
        json!({
            "workspace_id": workspace_id,
            "session_id": session_id,
            "events": events,
            "count": events.len(),
        })
    }

    pub fn propose(
        &mut self,
        workspace_id: &str,
        request: &Value,
        proposal: &Value,
    ) -> Result<Value, CliRuntimeError> {
        if !request.is_object() || !proposal.is_object() {
            return Err(CliRuntimeError::Io(
                "propose requires object request and proposal".to_owned(),
            ));
        }
        let request_json = serde_json::to_string(request)
            .map_err(|error| CliRuntimeError::Io(error.to_string()))?;
        let proposal_json = serde_json::to_string(proposal)
            .map_err(|error| CliRuntimeError::Io(error.to_string()))?;
        let interaction_id = stable_id(
            "kogwistar_llm_wiki.interaction",
            &[workspace_id, request_json.as_str(), proposal_json.as_str()],
        )
        .to_string();
        let interaction = json!({
            "interaction_id": interaction_id,
            "workspace_id": workspace_id,
            "request": request,
            "proposal": proposal,
            "status": "proposed",
        });
        self.interactions.push(interaction.clone());
        self.events.push(json!({
            "event": "proposal_created",
            "workspace_id": workspace_id,
            "interaction_id": interaction_id,
            "status": "proposed",
        }));
        Ok(interaction)
    }

    pub fn confirm(
        &mut self,
        workspace_id: &str,
        interaction_id: &str,
        confirmed: bool,
    ) -> Result<Value, CliRuntimeError> {
        let interaction = self
            .interactions
            .iter_mut()
            .find(|interaction| {
                interaction.get("workspace_id").and_then(Value::as_str) == Some(workspace_id)
                    && interaction.get("interaction_id").and_then(Value::as_str)
                        == Some(interaction_id)
            })
            .ok_or_else(|| {
                CliRuntimeError::Io(format!(
                    "interaction '{interaction_id}' does not exist in workspace '{workspace_id}'"
                ))
            })?;
        let status = if confirmed { "confirmed" } else { "declined" };
        if let Some(object) = interaction.as_object_mut() {
            object.insert("confirmed".to_owned(), Value::Bool(confirmed));
            object.insert("status".to_owned(), Value::String(status.to_owned()));
        }
        self.events.push(json!({
            "event": "proposal_confirmed",
            "workspace_id": workspace_id,
            "interaction_id": interaction_id,
            "status": status,
        }));
        Ok(interaction.clone())
    }

    /// Get one stored interaction by workspace and interaction id.
    pub fn get_interaction(&self, workspace_id: &str, interaction_id: &str) -> Option<Value> {
        self.interactions
            .iter()
            .find(|interaction| {
                interaction.get("workspace_id").and_then(Value::as_str) == Some(workspace_id)
                    && interaction.get("interaction_id").and_then(Value::as_str)
                        == Some(interaction_id)
            })
            .cloned()
    }

    /// Enqueue one pending interaction for a bounded Codex-mode turn.
    pub fn submit_interaction(&mut self, request: &Value) -> Result<Value, CliRuntimeError> {
        if !request.is_object() {
            return Err(CliRuntimeError::Io(
                "interaction request must be an object".to_owned(),
            ));
        }
        let workspace_id = request
            .get("workspace_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if workspace_id.is_empty() {
            return Err(CliRuntimeError::Io("workspace_id is required".to_owned()));
        }
        let session_id = request
            .get("session_id")
            .and_then(Value::as_str)
            .unwrap_or("default")
            .trim()
            .to_owned();
        let request_json = serde_json::to_string(request)
            .map_err(|error| CliRuntimeError::Io(error.to_string()))?;
        let now_ms = Self::current_time_ms();
        let now_text = now_ms.to_string();
        let interaction_id = stable_id(
            "kogwistar_llm_wiki.interaction",
            &[
                workspace_id.as_str(),
                session_id.as_str(),
                request_json.as_str(),
                now_text.as_str(),
            ],
        )
        .to_string();
        let interaction = json!({
            "interaction_id": interaction_id,
            "workspace_id": workspace_id,
            "session_id": session_id,
            "request": request.clone(),
            "proposal": Value::Null,
            "confirmation": Value::Null,
            "status": "pending",
            "created_at_ms": now_ms,
            "updated_at_ms": now_ms,
        });
        self.interactions.push(interaction.clone());
        self.events.push(json!({
            "event": "interaction_enqueued",
            "workspace_id": workspace_id,
            "interaction_id": interaction_id,
            "status": "pending",
        }));
        Ok(interaction)
    }

    /// Expose the ingested documents for one workspace.
    pub fn workspace_documents(&self, workspace_id: &str) -> Vec<IngestedDocument> {
        self.documents
            .get(workspace_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn ingest_lens_edge(&mut self, workspace_id: &str, edge: LensEdge) {
        self.lens_edges
            .entry(workspace_id.to_owned())
            .or_default()
            .push(edge);
    }

    pub fn workspace_lens_edges(&self, workspace_id: &str) -> Vec<LensEdge> {
        self.lens_edges
            .get(workspace_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Current wall-clock time in milliseconds since the Unix epoch.
    pub fn current_time_ms() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64
    }

    pub fn source(
        &self,
        workspace_id: &str,
        source_uri: &str,
        source_document_id: &str,
    ) -> Result<Value, CliRuntimeError> {
        let documents = self
            .documents
            .get(workspace_id)
            .cloned()
            .unwrap_or_default();
        let source_document_id = source_document_id.trim();
        let source_uri = source_uri.trim();
        let document = documents.iter().find(|document| {
            (!source_document_id.is_empty()
                && document.source_unit.source_document_id == source_document_id)
                || (!source_uri.is_empty()
                    && document
                        .node
                        .metadata
                        .get("source_uri")
                        .and_then(|value| value.as_str())
                        == Some(source_uri))
        });
        if let Some(document) = document {
            return Ok(json!({
                "found": true,
                "workspace_id": workspace_id,
                "source_document_id": document.source_unit.source_document_id,
                "source_uri": document.node.metadata.get("source_uri"),
                "title": document.node.metadata.get("title"),
                "revision_id": document.source_unit.revision_id,
                "source_digest": document.source_unit.source_digest,
                "node": document.node,
            }));
        }
        Ok(json!({
            "found": false,
            "workspace_id": workspace_id,
            "source_document_id": if source_document_id.is_empty() { Value::Null } else { Value::String(source_document_id.to_owned()) },
            "source_uri": if source_uri.is_empty() { Value::Null } else { Value::String(source_uri.to_owned()) },
        }))
    }

    pub fn search(&self, workspace_id: &str, query_text: &str) -> Result<Value, CliRuntimeError> {
        let documents = self
            .documents
            .get(workspace_id)
            .cloned()
            .unwrap_or_default();
        let query_lower = query_text.to_lowercase();
        let nodes: Vec<Value> = documents
            .iter()
            .filter(|doc| {
                let label = doc.node.label.to_lowercase();
                let summary = doc.node.summary.to_lowercase();
                label.contains(&query_lower) || summary.contains(&query_lower)
            })
            .map(|doc| {
                json!({
                    "id": doc.node.id,
                    "label": doc.node.label,
                    "payload": {
                        "summary": doc.node.summary.clone(),
                        "doc_id": doc.source_unit.source_document_id.clone(),
                    },
                    "doc_id": doc.source_unit.source_document_id.clone(),
                })
            })
            .collect();
        Ok(json!({ "nodes": nodes }))
    }

    pub fn report(
        &self,
        workspace_id: &str,
        report_scope: &str,
        dump_mode: &str,
        dump_limit_per_space: usize,
    ) -> Result<Value, CliRuntimeError> {
        let documents = self
            .documents
            .get(workspace_id)
            .cloned()
            .unwrap_or_default();
        let nodes: Vec<Value> = documents.iter().map(|doc| json!(doc.node)).collect();
        let score = 100.0_f64.min(nodes.len() as f64 * 100.0);
        let quality = if score >= 70.0 {
            "good"
        } else if score >= 40.0 {
            "mixed"
        } else {
            "weak"
        };
        let sample_nodes: Vec<Value> = documents
            .iter()
            .take(dump_limit_per_space)
            .map(|document| {
                json!({
                    "graph_space": "base_kg",
                    "id": document.node.id,
                    "label": document.node.label,
                    "node_type": document.node.kind,
                    "artifact_kind": document.node.metadata.get("artifact_kind"),
                    "status": document.node.metadata.get("lifecycle_status"),
                })
            })
            .collect();
        Ok(json!({
            "workspace_id": workspace_id,
            "report_scope": report_scope,
            "dump_mode": dump_mode,
            "graph_quality": quality,
            "graph_health_score": score,
            "graph_spaces": [{
                "graph_space": "base_kg",
                "node_count": nodes.len(),
                "edge_count": 0,
            }],
            "review_artifact_counts": {},
            "maintenance_patch_report": {
                "patch_count": 0,
                "proposed_operations": 0,
                "applied_operations": 0,
                "rejected_operations": 0,
                "retracted_operations": 0,
                "skipped_operations": 0,
                "failed_operations": 0,
            },
            "sample_nodes": sample_nodes,
            "sample_edges": [],
            "notes": ["in-memory CLI runtime"],
        }))
    }
}

impl InMemoryCliRuntime {
    /// Serialize all documents to a JSON file for durable reopen.
    pub fn save_to_path(&self, path: &str) -> Result<(), CliRuntimeError> {
        let snapshot = RuntimeSnapshot {
            version: 1,
            documents: self
                .documents
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            lens_edges: self
                .lens_edges
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            maintenance_jobs: self.maintenance_jobs.clone(),
            interactions: self.interactions.clone(),
            events: self.events.clone(),
        };
        let encoded = serde_json::to_string_pretty(&snapshot)
            .map_err(|error| CliRuntimeError::Io(error.to_string()))?;
        // Write to a temp file then atomically rename so partial writes
        // never become visible to readers.
        let temp_path = format!("{path}.tmp");
        std::fs::write(&temp_path, encoded.as_bytes())
            .map_err(|error| CliRuntimeError::Io(error.to_string()))?;
        std::fs::rename(&temp_path, path)
            .map_err(|error| CliRuntimeError::Io(error.to_string()))?;
        Ok(())
    }

    /// Load documents from a JSON file previously written by save_to_path.
    pub fn load_from_path(path: &str) -> Result<Self, CliRuntimeError> {
        let raw = std::fs::read_to_string(path)
            .map_err(|error| CliRuntimeError::Io(error.to_string()))?;
        let snapshot: RuntimeSnapshotFormat =
            serde_json::from_str(&raw).map_err(|error| CliRuntimeError::Io(error.to_string()))?;
        let mut runtime = Self::default();
        match snapshot {
            RuntimeSnapshotFormat::State(state) => {
                runtime.documents = state.documents.into_iter().collect();
                runtime.lens_edges = state.lens_edges.into_iter().collect();
                runtime.maintenance_jobs = state.maintenance_jobs;
                runtime.interactions = state.interactions;
                runtime.events = state.events;
            }
            RuntimeSnapshotFormat::Legacy(documents) => {
                for (workspace_id, workspace_documents) in documents {
                    runtime
                        .documents
                        .entry(workspace_id)
                        .or_default()
                        .extend(workspace_documents);
                }
            }
        }
        Ok(runtime)
    }
}

pub trait CliRuntime {
    fn ingest(
        &mut self,
        request: IngestPipelineRequest,
    ) -> Result<IngestedDocument, CliRuntimeError>;
    fn report(
        &self,
        workspace_id: &str,
        report_scope: &str,
        dump_mode: &str,
        dump_limit_per_space: usize,
    ) -> Result<Value, CliRuntimeError>;
}

impl CliRuntime for InMemoryCliRuntime {
    fn ingest(
        &mut self,
        request: IngestPipelineRequest,
    ) -> Result<IngestedDocument, CliRuntimeError> {
        InMemoryCliRuntime::ingest(self, request)
    }

    fn report(
        &self,
        workspace_id: &str,
        report_scope: &str,
        dump_mode: &str,
        dump_limit_per_space: usize,
    ) -> Result<Value, CliRuntimeError> {
        InMemoryCliRuntime::report(
            self,
            workspace_id,
            report_scope,
            dump_mode,
            dump_limit_per_space,
        )
    }
}

pub fn run_cli<R: CliRuntime>(
    invocation: &CliInvocation,
    runtime: &mut R,
) -> Result<Value, CliRuntimeError> {
    match invocation.command {
        crate::cli::CliCommand::Demo => run_content_command(invocation, runtime, true),
        crate::cli::CliCommand::Ingest => run_content_command(invocation, runtime, false),
        crate::cli::CliCommand::Report => run_report_command(invocation, runtime),
        crate::cli::CliCommand::Daemon => run_daemon_command(invocation),
        crate::cli::CliCommand::Workbench => Ok(run_server_contract(invocation, "workbench", 8765)),
        crate::cli::CliCommand::Mcp => Ok(run_server_contract(invocation, "mcp", 8780)),
        crate::cli::CliCommand::Serve => Ok(run_server_contract(invocation, "serve", 8765)),
        crate::cli::CliCommand::EmbeddingService => {
            Ok(run_server_contract(invocation, "embedding-service", 8781))
        }
        crate::cli::CliCommand::SeedBundle => run_seed_bundle_command(invocation),
        crate::cli::CliCommand::Archive => run_named_subcommand(invocation, "archive"),
        crate::cli::CliCommand::Embeddings => run_named_subcommand(invocation, "embeddings"),
        crate::cli::CliCommand::CodexMemory => Ok(run_named_command(invocation, "codex-memory")),
        crate::cli::CliCommand::CodexBridge => Ok(run_named_command(invocation, "codex-bridge")),
        crate::cli::CliCommand::CodexCompose => Ok(run_named_command(invocation, "codex-compose")),
        crate::cli::CliCommand::Compose => run_named_subcommand(invocation, "compose"),
    }
}

fn run_server_contract(
    invocation: &CliInvocation,
    command: &'static str,
    default_port: u16,
) -> Value {
    json!({
        "command": command,
        "status": "configured",
        "workspace_id": invocation.first_argument("workspace").unwrap_or_default(),
        "host": invocation.first_argument("host").unwrap_or("127.0.0.1"),
        "port": invocation
            .first_argument("port")
            .or_else(|| invocation.first_argument("mcp_port"))
            .unwrap_or(""),
        "default_port": default_port,
        "transport": invocation.first_argument("transport").unwrap_or("stdio"),
        "path": invocation.first_argument("path").unwrap_or("/mcp"),
    })
}

fn run_seed_bundle_command(invocation: &CliInvocation) -> Result<Value, CliRuntimeError> {
    let workspace_id = required_string(invocation, "workspace")?;
    let bundle = required_string(invocation, "bundle")?;
    let output = required_string(invocation, "output")?;
    if bundle.trim().is_empty() || output.trim().is_empty() {
        return Err(CliRuntimeError::Io(
            "seed bundle and output paths must not be blank".to_owned(),
        ));
    }
    Ok(json!({
        "command": "seed-bundle",
        "status": "configured",
        "workspace_id": workspace_id,
        "bundle": bundle,
        "output": output,
        "cockpit_question": invocation.first_argument("cockpit_question").unwrap_or_default(),
        "cockpit_session": invocation.first_argument("cockpit_session").unwrap_or("seed-review"),
    }))
}

fn run_named_subcommand(
    invocation: &CliInvocation,
    command: &'static str,
) -> Result<Value, CliRuntimeError> {
    let subcommand = invocation.subcommand.as_deref().unwrap_or_default();
    if subcommand.is_empty() {
        return Err(CliRuntimeError::MissingArgument("subcommand"));
    }
    Ok(run_named_command_with_subcommand(
        invocation, command, subcommand,
    ))
}

fn run_named_command(invocation: &CliInvocation, command: &'static str) -> Value {
    run_named_command_with_subcommand(invocation, command, "")
}

fn run_named_command_with_subcommand(
    invocation: &CliInvocation,
    command: &'static str,
    subcommand: &str,
) -> Value {
    let arguments = invocation
        .arguments
        .iter()
        .map(|(name, values)| (name.clone(), values.first().cloned().unwrap_or_default()))
        .collect::<std::collections::BTreeMap<_, _>>();
    json!({
        "command": command,
        "subcommand": subcommand,
        "status": "configured",
        "arguments": arguments,
    })
}

fn run_content_command<R: CliRuntime>(
    invocation: &CliInvocation,
    runtime: &mut R,
    demo: bool,
) -> Result<Value, CliRuntimeError> {
    let workspace_id = required_string(invocation, "workspace")?;
    let source = required_string(invocation, "source")?;
    let path = Path::new(&source);
    if !path.exists() {
        return Err(CliRuntimeError::Io(format!(
            "source file not found: {source}"
        )));
    }
    let raw_text =
        std::fs::read_to_string(path).map_err(|error| CliRuntimeError::Io(error.to_string()))?;
    let request = request_from_source(invocation, &workspace_id, &source, raw_text)?;
    let document = runtime.ingest(request)?;
    let artifact_value = json!(document.artifacts);
    if demo {
        let vault = required_string(invocation, "vault")?;
        Ok(json!({
            "workspace_id": workspace_id,
            "source": source,
            "vault": vault,
            "mode": "demo-memory-single-process",
            "corpus_mode": "single-file",
            "corpus_count": 1,
            "artifacts": artifact_value,
            "artifacts_by_source": [{"source": source, "artifacts": artifact_value}],
            "vault_result": {"vault_root": vault, "notes": 1, "canvases": 0, "dangling_links": 0},
        }))
    } else {
        Ok(json!({"workspace_id": workspace_id, "source": source, "artifacts": artifact_value}))
    }
}

fn run_daemon_command(invocation: &CliInvocation) -> Result<Value, CliRuntimeError> {
    let Some(subcommand) = invocation.subcommand.as_deref() else {
        return Err(CliRuntimeError::MissingArgument("daemon_type"));
    };
    match subcommand {
        "projection" => {
            let workspace_id = required_string(invocation, "workspace")?;
            let vault = required_string(invocation, "vault")?;
            let interval = interval_value(invocation, "interval", 5.0)?;
            let daemon = ProjectionDaemon::new(interval);
            let iterations = daemon.inner.with_max_iterations(1).run_pass(|| true);
            Ok(json!({
                "command": "daemon",
                "subcommand": "projection",
                "workspace_id": workspace_id,
                "vault": vault,
                "interval": interval,
                "iterations": iterations,
                "status": "stopped",
            }))
        }
        "maintenance" => {
            let workspace_id = required_string(invocation, "workspace")?;
            let interval = interval_value(invocation, "interval", 10.0)?;
            let background_interval = interval_value(invocation, "background_interval", 600.0)?;
            let daemon = MaintenanceDaemon::new(interval);
            let iterations = daemon.inner.with_max_iterations(1).run_pass(|| true);
            Ok(json!({
                "command": "daemon",
                "subcommand": "maintenance",
                "workspace_id": workspace_id,
                "interval": interval,
                "background_interval": background_interval,
                "iterations": iterations,
                "status": "stopped",
            }))
        }
        "maintenance-control" => Ok(json!({
            "command": "daemon",
            "subcommand": "maintenance-control",
            "request_enabled": invocation.first_argument("request_enabled"),
            "background_enabled": invocation.first_argument("background_enabled"),
            "enabled": invocation.first_argument("enabled"),
            "profile": invocation.first_argument("profile"),
            "status": invocation.first_argument("status").unwrap_or("false"),
        })),
        _ => Err(CliRuntimeError::UnsupportedCommand),
    }
}

fn interval_value(
    invocation: &CliInvocation,
    name: &'static str,
    default: f64,
) -> Result<f64, CliRuntimeError> {
    let Some(value) = invocation.first_argument(name) else {
        return Ok(default);
    };
    value
        .parse::<f64>()
        .map_err(|_| CliRuntimeError::InvalidChoice(name, value.to_owned()))
}

fn run_report_command<R: CliRuntime>(
    invocation: &CliInvocation,
    runtime: &R,
) -> Result<Value, CliRuntimeError> {
    let workspace_id = required_string(invocation, "workspace")?;
    let data_dir = required_string(invocation, "data_dir")?;
    if data_dir.trim().is_empty() {
        return Err(CliRuntimeError::Io("data_dir must not be blank".to_owned()));
    }
    let report_scope = invocation.first_argument("report_scope").unwrap_or("all");
    let dump_mode = invocation.first_argument("dump_mode").unwrap_or("summary");
    let dump_limit_per_space = invocation
        .first_argument("dump_limit_per_space")
        .map(|value| value.parse::<usize>())
        .transpose()
        .map_err(|_| {
            CliRuntimeError::InvalidChoice(
                "--dump-limit-per-space",
                value_string(invocation, "dump_limit_per_space"),
            )
        })?;
    runtime.report(
        &workspace_id,
        report_scope,
        dump_mode,
        dump_limit_per_space.unwrap_or(20),
    )
}

fn request_from_source(
    invocation: &CliInvocation,
    workspace_id: &str,
    source: &str,
    raw_text: String,
) -> Result<IngestPipelineRequest, CliRuntimeError> {
    let title = invocation
        .first_argument("title")
        .unwrap_or_else(|| {
            Path::new(source)
                .file_stem()
                .and_then(std::ffi::OsStr::to_str)
                .unwrap_or(source)
        })
        .to_owned();
    let source_uri = format!(
        "file://{}",
        Path::new(source)
            .canonicalize()
            .unwrap_or_else(|_| Path::new(source).to_path_buf())
            .to_string_lossy()
            .replace('\\', "/")
    );
    Ok(IngestPipelineRequest {
        workspace_id: workspace_id.to_owned(),
        source_uri,
        title,
        raw_text,
        source_format: choice(invocation, "source_format", &["text", "markdown"], "text")?,
        operation_mode: choice(
            invocation,
            "operation_mode",
            &["parse_first", "maintenance_first", "hybrid"],
            "parse_first",
        )?,
        parser_mode: choice(
            invocation,
            "parser_mode",
            &["heuristic", "ollama", "gemini", "openai", "azure_openai"],
            "heuristic",
        )?,
        parser_lane: choice(
            invocation,
            "parser_lane",
            &["page_index", "workflow_layered"],
            "page_index",
        )?,
        promotion_mode: choice(invocation, "promotion_mode", &["pending", "sync"], "sync")?,
        auto_accept_threshold: 0.85,
        llm_provider: invocation.first_argument("llm_provider").map(str::to_owned),
        llm_model: invocation.first_argument("llm_model").map(str::to_owned),
        provenance_policy: crate::models::ProvenancePolicy::Optional,
        provenance: None,
        parse_limits: Default::default(),
    })
}

fn required_string(
    invocation: &CliInvocation,
    name: &'static str,
) -> Result<String, CliRuntimeError> {
    invocation
        .first_argument(name)
        .map(str::to_owned)
        .ok_or(CliRuntimeError::MissingArgument(name))
}

fn choice(
    invocation: &CliInvocation,
    name: &'static str,
    allowed: &[&str],
    default: &str,
) -> Result<String, CliRuntimeError> {
    let value = invocation.first_argument(name).unwrap_or(default);
    if allowed.contains(&value) {
        Ok(value.to_owned())
    } else {
        Err(CliRuntimeError::InvalidChoice(name, value.to_owned()))
    }
}

fn value_string(invocation: &CliInvocation, name: &str) -> String {
    invocation
        .first_argument(name)
        .unwrap_or_default()
        .to_owned()
}
