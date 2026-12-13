use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::compose::{check_compose_text, validate_options, ComposeOptions};
use crate::crosslink_proposals::{validate_crosslink_review_decision, CrosslinkReviewDecision};
use crate::crosslink_reviews::review_event;
use crate::ids::stable_id;
use crate::models::JsonObject;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ManagementError {
    Invalid(String),
    Unavailable(String),
}

impl std::fmt::Display for ManagementError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) | Self::Unavailable(message) => write!(formatter, "{message}"),
        }
    }
}

impl std::error::Error for ManagementError {}

fn invalid(message: impl Into<String>) -> ManagementError {
    ManagementError::Invalid(message.into())
}

fn object(value: Value) -> JsonObject {
    value
        .as_object()
        .map(|items| {
            items
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default()
}

fn value(items: &JsonObject) -> Value {
    Value::Object(
        items
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    )
}

fn string<'a>(payload: &'a JsonObject, key: &str, default: &'a str) -> &'a str {
    payload.get(key).and_then(Value::as_str).unwrap_or(default)
}

fn integer(payload: &JsonObject, key: &str, default: i64) -> i64 {
    payload
        .get(key)
        .and_then(|value| value.as_i64().or_else(|| value.as_str()?.parse().ok()))
        .unwrap_or(default)
}

fn boolean(payload: &JsonObject, key: &str, default: bool) -> bool {
    payload
        .get(key)
        .and_then(|value| {
            value
                .as_bool()
                .or_else(|| match value.as_str()?.to_lowercase().as_str() {
                    "1" | "true" | "yes" => Some(true),
                    "0" | "false" | "no" => Some(false),
                    _ => None,
                })
        })
        .unwrap_or(default)
}

#[derive(Debug, Default)]
pub struct InMemoryWorkbenchManagement {
    desired: JsonObject,
    settings_path: Option<PathBuf>,
    model_catalog: Option<Value>,
    environment: BTreeMap<String, String>,
    runtime_multimodal_enabled: Option<bool>,
    runtime_otel_enabled: Option<bool>,
    contact_candidates: Vec<JsonObject>,
    contact_decisions: BTreeMap<String, JsonObject>,
    address_entries: Vec<JsonObject>,
    crosslink_groups: Vec<JsonObject>,
    crosslink_decisions: BTreeMap<String, JsonObject>,
    persistent_loaded: bool,
}

impl InMemoryWorkbenchManagement {
    pub fn configure(&mut self, settings_path: Option<PathBuf>, model_catalog: Option<Value>) {
        self.settings_path = settings_path;
        self.model_catalog = model_catalog;
    }

    pub fn configure_environment(&mut self, environment: BTreeMap<String, String>) {
        self.environment = environment;
    }

    pub fn seed(&mut self, operation: &str, payload: JsonObject) -> Result<(), ManagementError> {
        self.ensure_loaded()?;
        match operation {
            "address_entry" => self.address_entries.push(payload),
            "contact_candidate" => self.contact_candidates.push(payload),
            "crosslink_group" => self.crosslink_groups.push(payload),
            _ => {}
        }
        self.save_persistent_state()
    }

    pub fn dispatch(
        &mut self,
        operation: &str,
        payload: &JsonObject,
    ) -> Result<JsonObject, ManagementError> {
        self.ensure_loaded()?;
        match operation {
            "settings" => self.settings_snapshot(string(payload, "workspace_id", "default")),
            "settings_health" => Ok(object(json!({
                "version": 1,
                "workspace_id": string(payload, "workspace_id", "default"),
                "state": "up",
                "readiness": {"ready": true},
                "embedding_service": {"state": if self.runtime_multimodal_enabled.unwrap_or(false) { "up" } else { "disabled" }},
                "checked_at_ms": crate::cli_runtime::InMemoryCliRuntime::current_time_ms(),
            }))),
            "settings_desired" => self.update_desired(payload),
            "settings_apply" => self.apply_settings(payload),
            "models" => self.available_models(payload),
            "compose_preview" => self.compose_preview(payload),
            "compose_check" => {
                let yaml = string(payload, "yaml", "");
                if yaml.trim().is_empty() {
                    return Err(invalid("yaml must be a non-empty string"));
                }
                Ok(object(check_compose_text(yaml)))
            }
            "address_book" => {
                let query = string(payload, "query", "").to_lowercase();
                let mut request = payload.clone();
                if !request.contains_key("limit") {
                    request.insert("limit".to_owned(), Value::from(500));
                }
                let mut results = self
                    .address_entries
                    .iter()
                    .filter(|entry| {
                        query.is_empty() || value(entry).to_string().to_lowercase().contains(&query)
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                results.sort_by_key(|entry| value(entry).to_string());
                paginate(
                    results,
                    string(payload, "workspace_id", "default"),
                    "address-book",
                    &request,
                )
            }
            "contact_matches" => {
                let mut results = self
                    .contact_candidates
                    .iter()
                    .map(|candidate| {
                        let mut result = candidate.clone();
                        result.insert("evidence_available".to_owned(), Value::Bool(true));
                        result.insert("evidence_stale".to_owned(), Value::Bool(false));
                        result
                    })
                    .collect::<Vec<_>>();
                results.sort_by_key(|candidate| string(candidate, "candidate_key", "").to_owned());
                paginate(
                    results,
                    string(payload, "workspace_id", "default"),
                    "matches",
                    payload,
                )
            }
            "contact_decision" => self.decide_contact(payload),
            "crosslink_pending" => {
                let limit = integer(payload, "limit", 100);
                if !(1..=100).contains(&limit) {
                    return Err(invalid("limit must be between 1 and 100"));
                }
                let groups = self
                    .crosslink_groups
                    .iter()
                    .filter(|group| {
                        let id = string(group, "artifact_id", "");
                        !self.crosslink_decisions.contains_key(id)
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                let groups = groups.into_iter().take(limit as usize).collect::<Vec<_>>();
                Ok(object(
                    json!({"status": "ok", "workspace_id": string(payload, "workspace_id", "default"), "groups": groups}),
                ))
            }
            "crosslink_decision" => self.decide_crosslink(payload),
            _ => Err(ManagementError::Unavailable(format!(
                "unsupported management operation: {operation}"
            ))),
        }
    }

    fn management_state_path(&self) -> Option<PathBuf> {
        self.settings_path
            .as_ref()
            .map(|path| path.with_file_name("management.json"))
    }

    fn ensure_loaded(&mut self) -> Result<(), ManagementError> {
        if self.persistent_loaded {
            return Ok(());
        }
        if let Some(path) = self.management_state_path().filter(|path| path.exists()) {
            let raw = std::fs::read_to_string(path).map_err(|error| invalid(error.to_string()))?;
            let state: Value =
                serde_json::from_str(&raw).map_err(|error| invalid(error.to_string()))?;
            self.contact_candidates = state
                .get("contact_candidates")
                .and_then(Value::as_array)
                .map(|items| items.iter().map(|item| object(item.clone())).collect())
                .unwrap_or_default();
            self.contact_decisions = object(
                state
                    .get("contact_decisions")
                    .cloned()
                    .unwrap_or_else(|| json!({})),
            )
            .into_iter()
            .map(|(key, value)| (key, object(value)))
            .collect();
            self.address_entries = state
                .get("address_entries")
                .and_then(Value::as_array)
                .map(|items| items.iter().map(|item| object(item.clone())).collect())
                .unwrap_or_default();
            self.crosslink_groups = state
                .get("crosslink_groups")
                .and_then(Value::as_array)
                .map(|items| items.iter().map(|item| object(item.clone())).collect())
                .unwrap_or_default();
            self.crosslink_decisions = object(
                state
                    .get("crosslink_decisions")
                    .cloned()
                    .unwrap_or_else(|| json!({})),
            )
            .into_iter()
            .map(|(key, value)| (key, object(value)))
            .collect();
        }
        self.persistent_loaded = true;
        Ok(())
    }

    fn save_persistent_state(&self) -> Result<(), ManagementError> {
        let Some(path) = self.management_state_path() else {
            return Ok(());
        };
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent).map_err(|error| invalid(error.to_string()))?;
        let mut temporary =
            tempfile::NamedTempFile::new_in(parent).map_err(|error| invalid(error.to_string()))?;
        let state = json!({
            "version": 1,
            "contact_candidates": self.contact_candidates,
            "contact_decisions": self.contact_decisions,
            "address_entries": self.address_entries,
            "crosslink_groups": self.crosslink_groups,
            "crosslink_decisions": self.crosslink_decisions,
        });
        serde_json::to_writer_pretty(&mut temporary, &state)
            .map_err(|error| invalid(error.to_string()))?;
        temporary
            .persist(path)
            .map_err(|error| invalid(error.error.to_string()))?;
        Ok(())
    }

    fn load_desired(&self) -> Result<JsonObject, ManagementError> {
        let Some(path) = &self.settings_path else {
            return Ok(self.desired.clone());
        };
        if !path.exists() {
            return Ok(JsonObject::new());
        }
        let raw = std::fs::read_to_string(path).map_err(|error| invalid(error.to_string()))?;
        let payload: Value =
            serde_json::from_str(&raw).map_err(|error| invalid(error.to_string()))?;
        Ok(object(payload.get("settings").cloned().unwrap_or(payload)))
    }

    fn save_desired(&mut self, desired: &JsonObject) -> Result<(), ManagementError> {
        let Some(path) = &self.settings_path else {
            return Err(ManagementError::Unavailable("desired settings persistence requires KOGWISTAR_DATA_DIR or LLM_WIKI_SETTINGS_PATH".to_owned()));
        };
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent).map_err(|error| invalid(error.to_string()))?;
        let mut temporary =
            tempfile::NamedTempFile::new_in(parent).map_err(|error| invalid(error.to_string()))?;
        let payload = json!({"version": 1, "updated_at_ms": crate::cli_runtime::InMemoryCliRuntime::current_time_ms(), "settings": value(desired)});
        serde_json::to_writer_pretty(&mut temporary, &payload)
            .map_err(|error| invalid(error.to_string()))?;
        temporary
            .persist(path)
            .map_err(|error| invalid(error.error.to_string()))?;
        self.desired = desired.clone();
        Ok(())
    }

    fn settings_snapshot(&self, workspace_id: &str) -> Result<JsonObject, ManagementError> {
        let desired = self.load_desired()?;
        let parser = crate::providers::resolve_parser_provider_settings(&self.environment);
        let maintenance =
            crate::providers::resolve_maintenance_provider_settings(&self.environment, false)
                .map(|settings| settings.parser)
                .unwrap_or_else(|_| parser.parser.clone());
        let data_dir = self
            .environment
            .get("KOGWISTAR_DATA_DIR")
            .cloned()
            .or_else(|| {
                self.settings_path
                    .as_ref()
                    .and_then(|path| path.parent())
                    .map(|path| path.to_string_lossy().into_owned())
            });
        let pending = desired.keys().cloned().collect::<Vec<_>>();
        let live = [
            "multimodal_enabled",
            "otel_enabled",
            "codex_memory_enabled",
            "codex_memory_max_records_per_capture",
            "codex_memory_max_recall_records",
        ];
        let restart_required = pending.iter().any(|key| !live.contains(&key.as_str()));
        let reembedding_required = pending.iter().any(|key| {
            matches!(
                key.as_str(),
                "embedding_max_model_len" | "embedding_crop_token_budget"
            )
        });
        Ok(object(json!({
            "version": 1,
            "effective": {
                "workspace_id": workspace_id,
                "backend": self.environment.get("KOGWISTAR_VECTOR_BACKEND").map(String::as_str).unwrap_or("inmemory"),
                "data_dir": data_dir,
                "parser": {"provider": parser.parser.provider, "model": parser.parser.model, "base_url": safe_endpoint(parser.parser.base_url.as_deref().unwrap_or("")), "temperature": parser.parser.temperature},
                "maintenance": {"provider": maintenance.provider, "model": maintenance.model, "base_url": safe_endpoint(maintenance.base_url.as_deref().unwrap_or("")), "temperature": maintenance.temperature, "enabled": self.environment.get("LLM_WIKI_MAINTENANCE_ENABLED").map(String::as_str).unwrap_or("true") != "false"},
                "embeddings": {},
                "multimodal": {"enabled": self.runtime_multimodal_enabled.unwrap_or_else(|| self.environment.contains_key("LLM_WIKI_EMBEDDING_SERVICE_URL") || self.environment.contains_key("LLM_WIKI_EMBEDDING_VLLM_URL")), "configured": self.environment.contains_key("LLM_WIKI_EMBEDDING_SERVICE_URL") || self.environment.contains_key("LLM_WIKI_EMBEDDING_VLLM_URL")},
                "otel": {"enabled": self.runtime_otel_enabled.unwrap_or_else(|| self.environment.get("LLM_WIKI_OTEL_ENABLED").is_some_and(|value| matches!(value.as_str(), "1" | "true" | "yes")))},
                "codex_memory": {"enabled": desired.get("codex_memory_enabled").and_then(Value::as_bool).unwrap_or(true), "raw_transcripts": false}
            },
            "desired": desired,
            "components": {"multimodal_embedding": {"state": if self.runtime_multimodal_enabled.unwrap_or(false) { "up" } else { "disabled" }}, "otel": {"state": if self.runtime_otel_enabled.unwrap_or(false) { "up" } else { "disabled" }}},
            "pending_changes": pending,
            "restart_required": restart_required,
            "reembedding_required": reembedding_required,
        })))
    }

    fn update_desired(&mut self, payload: &JsonObject) -> Result<JsonObject, ManagementError> {
        let changes = payload
            .get("settings")
            .and_then(Value::as_object)
            .ok_or_else(|| invalid("settings must be an object"))?;
        let allowed = [
            "auth_mode",
            "multimodal_enabled",
            "otel_enabled",
            "parser_model",
            "maintenance_model",
            "parser_provider",
            "maintenance_provider",
            "maintenance_provider_chain",
            "parser_base_url",
            "maintenance_base_url",
            "embedding_max_model_len",
            "embedding_crop_token_budget",
            "codex_memory_enabled",
            "codex_memory_max_records_per_capture",
            "codex_memory_max_recall_records",
            "maintenance_default_request_max_rounds",
            "maintenance_enabled",
            "maintenance_profile",
            "maintenance_profile_ladder",
            "maintenance_token_budget_rate",
            "maintenance_model_class",
            "maintenance_budget",
        ];
        for key in changes.keys() {
            if !allowed.contains(&key.as_str()) {
                return Err(invalid(format!("unsupported settings: {key}")));
            }
        }
        if changes
            .get("multimodal_enabled")
            .is_some_and(|value| !value.is_boolean())
        {
            return Err(invalid("multimodal_enabled must be boolean"));
        }
        if changes.get("auth_mode").is_some_and(|value| {
            !matches!(
                value.as_str(),
                Some("disabled" | "static_token" | "kogwistar_jwt")
            )
        }) {
            return Err(invalid(
                "auth_mode must be disabled, static_token, or kogwistar_jwt",
            ));
        }
        for key in ["embedding_max_model_len", "embedding_crop_token_budget"] {
            if changes
                .get(key)
                .and_then(Value::as_i64)
                .is_some_and(|value| value <= 0)
            {
                return Err(invalid(format!("{key} must be positive")));
            }
        }
        let mut desired = self.load_desired()?;
        desired.extend(
            changes
                .iter()
                .map(|(key, value)| (key.clone(), value.clone())),
        );
        self.save_desired(&desired)?;
        self.settings_snapshot(string(payload, "workspace_id", "default"))
    }

    fn apply_settings(&mut self, payload: &JsonObject) -> Result<JsonObject, ManagementError> {
        let workspace_id = string(payload, "workspace_id", "default");
        let snapshot = self.settings_snapshot(workspace_id)?;
        if !boolean(payload, "confirmed", false) {
            let mut body = JsonObject::from([(
                "status".to_owned(),
                Value::String("confirmation_required".to_owned()),
            )]);
            body.extend(snapshot);
            return Ok(body);
        }
        let desired = self.load_desired()?;
        if let Some(enabled) = desired.get("multimodal_enabled").and_then(Value::as_bool) {
            self.runtime_multimodal_enabled = Some(enabled);
        }
        if let Some(enabled) = desired.get("otel_enabled").and_then(Value::as_bool) {
            self.runtime_otel_enabled = Some(enabled);
        }
        let snapshot = self.settings_snapshot(workspace_id)?;
        let status = if snapshot
            .get("restart_required")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || snapshot
                .get("reembedding_required")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        {
            "staged"
        } else {
            "applied"
        };
        let mut body = JsonObject::from([("status".to_owned(), Value::String(status.to_owned()))]);
        body.extend(snapshot);
        Ok(body)
    }

    fn available_models(&self, payload: &JsonObject) -> Result<JsonObject, ManagementError> {
        let role = string(payload, "role", "parser");
        if !matches!(role, "parser" | "maintenance") {
            return Err(invalid("role must be parser or maintenance"));
        }
        let provider = string(payload, "provider", "ollama");
        let endpoint = safe_endpoint(string(payload, "base_url", "http://localhost:11434"));
        let mut models = BTreeSet::new();
        let mut source = "unavailable";
        if let Some(catalog) = &self.model_catalog {
            let values = catalog.get(role).unwrap_or(catalog);
            if let Some(values) = values.as_array() {
                for model in values.iter().filter_map(Value::as_str) {
                    models.insert(model.to_owned());
                }
                source = "configured_catalog";
            }
        }
        Ok(object(
            json!({"role": role, "provider": provider, "base_url": endpoint, "models": models.into_iter().collect::<Vec<_>>(), "source": source}),
        ))
    }

    fn compose_preview(&self, payload: &JsonObject) -> Result<JsonObject, ManagementError> {
        let mut options = ComposeOptions::new();
        options.backend = string(payload, "backend", "postgres").to_owned();
        options.workspace = string(payload, "workspace_id", "default").to_owned();
        options.project_name = string(payload, "project_name", "llm-wiki").to_owned();
        options.mode = string(payload, "mode", "gpu").to_owned();
        options.with_otel = boolean(payload, "with_otel", false);
        options.with_oauth = boolean(payload, "with_oauth", false);
        options.auth_mode = string(payload, "auth_mode", "disabled").to_owned();
        options.model_revision = string(payload, "model_revision", "").to_owned();
        options.embedding_dimension = integer(payload, "embedding_dimension", 1024);
        options.embedding_max_model_len = integer(payload, "embedding_max_model_len", 8192);
        options.embedding_crop_token_budget = integer(payload, "embedding_crop_token_budget", 7680);
        options.embedding_gpu_memory_utilization = payload
            .get("embedding_gpu_memory_utilization")
            .and_then(Value::as_f64)
            .unwrap_or(0.86);
        options.embedding_vllm_enforce_eager =
            boolean(payload, "embedding_vllm_enforce_eager", true);
        options.embedding_vllm_max_num_seqs = integer(payload, "embedding_vllm_max_num_seqs", 1);
        let errors = validate_options(&options);
        let yaml = if errors.is_empty() {
            Value::String(render_compose(&options))
        } else {
            Value::Null
        };
        Ok(object(
            json!({"valid": errors.is_empty(), "errors": errors, "yaml": yaml}),
        ))
    }

    fn decide_contact(&mut self, payload: &JsonObject) -> Result<JsonObject, ManagementError> {
        let workspace_id = string(payload, "workspace_id", "");
        let candidate_key = string(payload, "candidate_key", "");
        if workspace_id.trim().is_empty() {
            return Err(invalid("workspace_id must not be empty"));
        }
        if candidate_key.len() != 78
            || !candidate_key.starts_with("contact-match:")
            || !candidate_key[14..]
                .chars()
                .all(|character| character.is_ascii_hexdigit())
        {
            return Err(invalid(
                "candidate_key must be a contact-match SHA-256 identifier",
            ));
        }
        let evidence_snapshot_id = string(payload, "evidence_snapshot_id", "");
        if evidence_snapshot_id.is_empty() {
            return Err(invalid("evidence_snapshot_id must not be empty"));
        }
        let expected_version = integer(payload, "expected_evidence_version", -1);
        if expected_version < 0 {
            return Err(invalid("expected_evidence_version must be non-negative"));
        }
        let decision = string(payload, "decision", "");
        if !matches!(decision, "same_entity" | "distinct_entities") {
            return Err(invalid("decision must be same_entity or distinct_entities"));
        }
        if !boolean(payload, "confirmed", false) {
            return Err(invalid(
                "confirmed must be true to record a contact decision",
            ));
        }
        let Some(candidate) = self
            .contact_candidates
            .iter()
            .find(|candidate| string(candidate, "candidate_key", "") == candidate_key)
            .cloned()
        else {
            return Ok(object(
                json!({"status": "not_found", "workspace_id": workspace_id}),
            ));
        };
        if string(&candidate, "evidence_snapshot_id", "") != evidence_snapshot_id
            || integer(&candidate, "last_reconciled_evidence_version", 0) != expected_version
        {
            return Ok(object(
                json!({"status": "stale", "workspace_id": workspace_id, "candidate_key": candidate_key, "current_evidence_snapshot_id": candidate.get("evidence_snapshot_id"), "current_evidence_version": candidate.get("last_reconciled_evidence_version")}),
            ));
        }
        let decision_node_id = stable_id(
            "kogwistar_llm_wiki.contact_decision",
            &[workspace_id, candidate_key, evidence_snapshot_id, decision],
        )
        .to_string();
        let mut event = payload.clone();
        event.insert(
            "decision_node_id".to_owned(),
            Value::String(decision_node_id.clone()),
        );
        self.contact_decisions
            .insert(candidate_key.to_owned(), event);
        self.contact_candidates
            .retain(|candidate| string(candidate, "candidate_key", "") != candidate_key);
        self.save_persistent_state()?;
        Ok(object(
            json!({"status": "recorded", "workspace_id": workspace_id, "candidate_key": candidate_key, "evidence_snapshot_id": evidence_snapshot_id, "evidence_version": expected_version + 1, "decision": decision, "decision_node_id": decision_node_id, "patch_id": Value::Null, "patch_intent": "not_applied", "graph_patch_status": "not_applied"}),
        ))
    }

    fn decide_crosslink(&mut self, payload: &JsonObject) -> Result<JsonObject, ManagementError> {
        let workspace_id = string(payload, "workspace_id", "");
        let actor_id = string(payload, "actor_id", "reviewer");
        let raw = payload
            .get("decisions")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid("decisions must be a list of objects"))?;
        if raw.is_empty() || raw.len() > 100 {
            return Err(invalid(
                "batch must contain between 1 and 100 independent decisions",
            ));
        }
        let mut seen = BTreeSet::new();
        let mut results = Vec::new();
        for item in raw {
            let decision: CrosslinkReviewDecision =
                serde_json::from_value(item.clone()).map_err(|error| invalid(error.to_string()))?;
            validate_crosslink_review_decision(&decision).map_err(invalid)?;
            if !seen.insert(decision.artifact_id.clone()) {
                return Err(invalid("a batch may decide each group only once"));
            }
            let version = self
                .crosslink_groups
                .iter()
                .find(|group| string(group, "artifact_id", "") == decision.artifact_id)
                .and_then(|group| group.get("metadata"))
                .and_then(|metadata| metadata.get("version"))
                .and_then(Value::as_i64)
                .unwrap_or(1);
            if version != decision.expected_version {
                results.push(json!({"artifact_id": decision.artifact_id, "status": "conflict", "error": "version_conflict"}));
                continue;
            }
            let status = if self.crosslink_decisions.contains_key(&decision.artifact_id) {
                "already_decided"
            } else {
                "decided"
            };
            let event = object(
                review_event(workspace_id, actor_id, &decision)
                    .map_err(|error| invalid(error.to_string()))?,
            );
            self.crosslink_decisions
                .insert(decision.artifact_id.clone(), event);
            results.push(json!({"artifact_id": decision.artifact_id, "status": status, "decision": decision.decision, "error": Value::Null}));
        }
        self.save_persistent_state()?;
        Ok(object(
            json!({"status": "ok", "workspace_id": workspace_id, "results": results}),
        ))
    }
}

fn safe_endpoint(raw: &str) -> String {
    let Ok(mut url) = reqwest::Url::parse(raw) else {
        return String::new();
    };
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return String::new();
    }
    url.set_query(None);
    url.set_fragment(None);
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.to_string().trim_end_matches('/').to_owned()
}

fn render_compose(options: &ComposeOptions) -> String {
    let uses_postgres = options.backend == "postgres";
    let embedding_backend = if options.embedding_backend == "auto" {
        if options.mode == "gpu" {
            "vllm"
        } else {
            "transformers"
        }
    } else {
        options.embedding_backend.as_str()
    };
    let mut lines = vec![
        format!("name: {}", options.project_name),
        "services:".to_owned(),
    ];
    if uses_postgres {
        lines.extend([
            "  postgres:".to_owned(),
            "    image: pgvector/pgvector:pg17".to_owned(),
            "    environment:".to_owned(),
            "      POSTGRES_DB: llm_wiki".to_owned(),
            "      POSTGRES_USER: llm_wiki".to_owned(),
            "      POSTGRES_PASSWORD: ${POSTGRES_PASSWORD:?Set POSTGRES_PASSWORD}".to_owned(),
            "    volumes: [postgres_data:/var/lib/postgresql/data]".to_owned(),
            "    healthcheck:".to_owned(),
            "      test: [\"CMD-SHELL\", \"pg_isready -U $$POSTGRES_USER -d $$POSTGRES_DB\"]"
                .to_owned(),
            "      interval: 5s".to_owned(),
            "      timeout: 5s".to_owned(),
            "      retries: 12".to_owned(),
        ]);
    }
    lines.extend([
        "  app-data-init:".to_owned(),
        "    build: {context: ., dockerfile: Dockerfile}".to_owned(),
        "    image: ${LLM_WIKI_IMAGE:-kogwistar-llm-wiki:local}".to_owned(),
        "    user: \"0:0\"".to_owned(),
        "    entrypoint: [/bin/sh, -c]".to_owned(),
        "    command: ['mkdir -p /var/lib/llm-wiki/conversation /var/lib/llm-wiki/knowledge /var/lib/llm-wiki/wisdom /var/lib/llm-wiki/workflow /var/lib/llm-wiki/logs /var/lib/llm-wiki/parser-cache /var/lib/llm-wiki/kogwistar-cache && chown -R 10001:10001 /var/lib/llm-wiki']".to_owned(),
        "    volumes: [app_data:/var/lib/llm-wiki]".to_owned(),
        "    restart: \"no\"".to_owned(),
        "  llm-wiki:".to_owned(),
        "    build: {context: ., dockerfile: Dockerfile}".to_owned(),
        "    image: ${LLM_WIKI_IMAGE:-kogwistar-llm-wiki:local}".to_owned(),
        "    depends_on:".to_owned(),
        "      app-data-init: {condition: service_completed_successfully}".to_owned(),
    ]);
    if uses_postgres {
        lines.push("      postgres: {condition: service_healthy}".to_owned());
    }
    lines.extend([
        "    environment:".to_owned(),
        "      KOGWISTAR_DATA_DIR: /var/lib/llm-wiki".to_owned(),
        format!("      KOGWISTAR_VECTOR_BACKEND: {}", options.backend),
        format!("      LLM_WIKI_WORKSPACE: {}", options.workspace),
        format!("      LLM_WIKI_AUTH_MODE: \"{}\"", options.auth_mode),
        format!("      LLM_WIKI_AUTH_REQUIRED: \"${{LLM_WIKI_AUTH_REQUIRED:-{}}}\"", options.auth_mode != "disabled"),
        "      LLM_WIKI_API_TOKEN: \"${LLM_WIKI_API_TOKEN:-}\"".to_owned(),
        "      KOGWISTAR_PARSER_PROVIDER: ${KOGWISTAR_PARSER_PROVIDER:-ollama}".to_owned(),
        "      KOGWISTAR_PARSER_MODEL: ${KOGWISTAR_PARSER_MODEL:-gemma4:e2b}".to_owned(),
        "      KOGWISTAR_MAINTENANCE_PROVIDER: ${KOGWISTAR_MAINTENANCE_PROVIDER:-ollama}".to_owned(),
        "      KOGWISTAR_MAINTENANCE_MODEL: ${KOGWISTAR_MAINTENANCE_MODEL:-gemma4:e2b}".to_owned(),
        format!("      LLM_WIKI_OTEL_ENABLED: \"${{LLM_WIKI_OTEL_ENABLED:-{}}}\"", options.with_otel),
        "    volumes: [app_data:/var/lib/llm-wiki]".to_owned(),
        "    ports: ['127.0.0.1:${LLM_WIKI_REST_PORT:-8765}:8765', '127.0.0.1:${LLM_WIKI_MCP_PORT:-8780}:8780']".to_owned(),
        "    healthcheck: {test: ['CMD', 'true']}".to_owned(),
    ]);
    if uses_postgres {
        lines.push("      KOGWISTAR_POSTGRES_DSN: postgresql+psycopg://llm_wiki:${POSTGRES_PASSWORD}@postgres:5432/llm_wiki".to_owned());
    }
    if options.mode != "text-only" {
        let embedding_url = if embedding_backend == "vllm" {
            "http://embedding:8000"
        } else {
            "http://embedding:8790"
        };
        lines.extend([
            format!("      LLM_WIKI_EMBEDDING_SERVICE_URL: {embedding_url}"),
            format!("      LLM_WIKI_MULTIMODAL_MODEL_REVISION: {}", options.model_revision),
            format!("      LLM_WIKI_MULTIMODAL_DIMENSION: {}", options.embedding_dimension),
            format!("      LLM_WIKI_EMBEDDING_MAX_MODEL_LEN: {}", options.embedding_max_model_len),
            format!("      LLM_WIKI_EMBEDDING_CROP_TOKEN_BUDGET: {}", options.embedding_crop_token_budget),
            "  embedding:".to_owned(),
            if embedding_backend == "vllm" { "    image: ${LLM_WIKI_EMBEDDING_VLLM_IMAGE}".to_owned() } else { "    build: {context: ., dockerfile: Dockerfile.embedding-service}".to_owned() },
            format!("    environment: {{LLM_WIKI_MULTIMODAL_MODEL_REVISION: {}, LLM_WIKI_MULTIMODAL_DIMENSION: {}}}", options.model_revision, options.embedding_dimension),
            "    healthcheck: {test: ['CMD', 'true']}".to_owned(),
        ]);
        if options.mode == "gpu" {
            lines.push("    deploy: {resources: {reservations: {devices: [{driver: nvidia, count: 1, capabilities: [gpu]}]}}}".to_owned());
        }
    }
    if options.with_otel {
        lines.extend([
            "  otel-collector:".to_owned(),
            "    image: otel/opentelemetry-collector-contrib:latest".to_owned(),
            "    profiles: [otel]".to_owned(),
            "  grafana:".to_owned(),
            "    image: grafana/grafana:latest".to_owned(),
            "    profiles: [otel]".to_owned(),
            "    ports: ['127.0.0.1:${GRAFANA_PORT:-3000}:3000']".to_owned(),
        ]);
    }
    if options.with_oauth {
        lines.extend([
            "  oauth:".to_owned(),
            "    image: ghcr.io/navikt/mock-oauth2-server:2.2.1".to_owned(),
            "    profiles: [oauth]".to_owned(),
            "    expose: ['8080']".to_owned(),
        ]);
    }
    lines.extend(["volumes:".to_owned(), "  app_data:".to_owned()]);
    if uses_postgres {
        lines.push("  postgres_data:".to_owned());
    }
    if options.mode != "text-only" {
        lines.push(if embedding_backend == "vllm" {
            "  embedding_vllm_hf_cache:".to_owned()
        } else {
            "  embedding_hf_cache:".to_owned()
        });
    }
    lines.push(String::new());
    lines.join("\n")
}

fn paginate(
    mut results: Vec<JsonObject>,
    workspace_id: &str,
    kind: &str,
    payload: &JsonObject,
) -> Result<JsonObject, ManagementError> {
    let limit = integer(payload, "limit", 100);
    if !(1..=1000).contains(&limit) {
        return Err(invalid("limit must be between 1 and 1000"));
    }
    let total = results.len();
    let snapshot_id = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&results).map_err(|error| invalid(error.to_string()))?)
    );
    let mut offset = 0usize;
    if let Some(cursor) = payload
        .get("cursor")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    {
        let decoded = URL_SAFE_NO_PAD
            .decode(cursor)
            .map_err(|_| invalid("cursor is stale"))?;
        let state: Value =
            serde_json::from_slice(&decoded).map_err(|_| invalid("cursor is stale"))?;
        if state.get("workspace_id").and_then(Value::as_str) != Some(workspace_id)
            || state.get("kind").and_then(Value::as_str) != Some(kind)
            || state.get("snapshot_id").and_then(Value::as_str) != Some(snapshot_id.as_str())
        {
            return Err(invalid("cursor is stale"));
        }
        offset = state.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
        if offset > results.len() {
            return Err(invalid("cursor is stale"));
        }
    }
    let page = results
        .drain(..)
        .skip(offset)
        .take(limit as usize)
        .collect::<Vec<_>>();
    let next_offset = offset + page.len();
    let next_cursor = if next_offset < total {
        let state = json!({"workspace_id": workspace_id, "kind": kind, "snapshot_id": snapshot_id, "offset": next_offset});
        Some(
            URL_SAFE_NO_PAD
                .encode(serde_json::to_vec(&state).map_err(|error| invalid(error.to_string()))?),
        )
    } else {
        None
    };
    let incomplete_key = if kind == "matches" {
        "candidate_window_may_be_incomplete"
    } else {
        "observation_window_may_be_incomplete"
    };
    let mut body = object(
        json!({"status": "ok", "workspace_id": workspace_id, "snapshot_id": snapshot_id, "next_cursor": next_cursor, "results": page}),
    );
    body.insert(incomplete_key.to_owned(), Value::Bool(false));
    Ok(body)
}
