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
    runtime_multimodal_enabled: Option<bool>,
    runtime_otel_enabled: Option<bool>,
    contact_candidates: Vec<JsonObject>,
    address_entries: Vec<JsonObject>,
    crosslink_groups: Vec<JsonObject>,
    crosslink_decisions: BTreeMap<String, JsonObject>,
}

impl InMemoryWorkbenchManagement {
    pub fn configure(&mut self, settings_path: Option<PathBuf>, model_catalog: Option<Value>) {
        self.settings_path = settings_path;
        self.model_catalog = model_catalog;
    }

    pub fn seed(&mut self, operation: &str, payload: JsonObject) {
        match operation {
            "address_entry" => self.address_entries.push(payload),
            "contact_candidate" => self.contact_candidates.push(payload),
            "crosslink_group" => self.crosslink_groups.push(payload),
            _ => {}
        }
    }

    pub fn dispatch(
        &mut self,
        operation: &str,
        payload: &JsonObject,
    ) -> Result<JsonObject, ManagementError> {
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
                "backend": "inmemory",
                "data_dir": self.settings_path.as_ref().and_then(|path| path.parent()).map(|path| path.to_string_lossy()),
                "parser": {"provider": "deterministic", "model": "default", "base_url": ""},
                "maintenance": {"provider": "deterministic", "model": "default", "enabled": true},
                "embeddings": {},
                "multimodal": {"enabled": self.runtime_multimodal_enabled.unwrap_or(false), "configured": true},
                "otel": {"enabled": self.runtime_otel_enabled.unwrap_or(false)},
                "codex_memory": {"enabled": desired.get("codex_memory_enabled").and_then(Value::as_bool).unwrap_or(true), "raw_transcripts": false}
            },
            "desired": desired,
            "components": {},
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
        self.contact_candidates
            .retain(|candidate| string(candidate, "candidate_key", "") != candidate_key);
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
    let database = if options.backend == "postgres" {
        "  postgres:\n    image: postgres:18\n    healthcheck:\n      test: [\"CMD-SHELL\", \"pg_isready\"]\n"
    } else {
        ""
    };
    format!("services:\n  llm-wiki:\n    image: kogwistar-llm-wiki:local\n    environment:\n      KOGWISTAR_WORKSPACE: {}\n      KOGWISTAR_POSTGRES_DSN: postgresql://postgres:postgres@postgres:5432/postgres\n    healthcheck:\n      test: [\"CMD\", \"true\"]\n{}", options.workspace, database)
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
