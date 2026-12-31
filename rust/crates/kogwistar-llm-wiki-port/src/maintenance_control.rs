use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::maintenance_profiles::{normalize_budget, normalize_profile_ladder};

pub const DEFAULT_REQUEST_FOLLOW_UPS: i64 = 1;
pub const DEFAULT_REQUEST_MAX_ROUNDS: i64 = DEFAULT_REQUEST_FOLLOW_UPS + 1;
pub const REQUEST_MAX_ROUNDS_ENV: &str = "LLM_WIKI_MAINTENANCE_DEFAULT_REQUEST_MAX_ROUNDS";
pub const REQUEST_ENABLED_ENV: &str = "LLM_WIKI_MAINTENANCE_REQUEST_ENABLED";
pub const BACKGROUND_ENABLED_ENV: &str = "LLM_WIKI_MAINTENANCE_BACKGROUND_ENABLED";
pub const MULTI_WORKER_ENV: &str = "KOGWISTAR_MAINTENANCE_MULTI_WORKER";
pub const CALL_INTERVAL_ENV: &str = "LLM_WIKI_MAINTENANCE_CALL_INTERVAL_MS";
pub const JOB_COOLDOWN_ENV: &str = "LLM_WIKI_MAINTENANCE_JOB_COOLDOWN_MS";
// Orchestrator triage knobs (ADR: doc/adr_maintenance_orchestrator_triage.md).
// Mirrors Python ``maintenance_control.ORCHESTRATOR_*_ENV``.
pub const ORCHESTRATOR_ENABLED_ENV: &str = "LLM_WIKI_MAINTENANCE_ORCHESTRATOR_ENABLED";
pub const ORCHESTRATOR_INTERVAL_SECONDS_ENV: &str =
    "LLM_WIKI_MAINTENANCE_ORCHESTRATOR_INTERVAL_SECONDS";
pub const ORCHESTRATOR_MAX_TASKS_PER_CYCLE_ENV: &str =
    "LLM_WIKI_MAINTENANCE_ORCHESTRATOR_MAX_TASKS_PER_CYCLE";
pub const ORCHESTRATOR_MIN_PARSE_COVERAGE_ENV: &str =
    "LLM_WIKI_MAINTENANCE_ORCHESTRATOR_MIN_PARSE_COVERAGE";
pub const ORCHESTRATOR_RETRIEVAL_LIMIT_ENV: &str =
    "LLM_WIKI_MAINTENANCE_ORCHESTRATOR_RETRIEVAL_LIMIT";
pub const ORCHESTRATOR_RECENT_CHANGE_LIMIT_ENV: &str =
    "LLM_WIKI_MAINTENANCE_ORCHESTRATOR_RECENT_CHANGE_LIMIT";
pub const ORCHESTRATOR_MAX_LLM_CALLS_PER_TASK_ENV: &str =
    "LLM_WIKI_MAINTENANCE_ORCHESTRATOR_MAX_LLM_CALLS_PER_TASK";
pub const ORCHESTRATOR_TASK_TIME_LIMIT_SECONDS_ENV: &str =
    "LLM_WIKI_MAINTENANCE_ORCHESTRATOR_TASK_TIME_LIMIT_SECONDS";
pub const ORCHESTRATOR_OPLOG_PATH_ENV: &str = "LLM_WIKI_MAINTENANCE_ORCHESTRATOR_OPLOG_PATH";

pub type Budget = BTreeMap<String, BTreeMap<String, f64>>;

fn env_value(name: &str) -> String {
    std::env::var(name).unwrap_or_default().trim().to_owned()
}

fn configured_bool(name: &str, default: bool) -> bool {
    match env_value(name).to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => true,
        "0" | "false" | "no" | "off" => false,
        _ => default,
    }
}

fn bool_value(value: Option<&Value>, default: bool) -> Result<bool, String> {
    match value {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(Value::String(value)) => match value.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Ok(true),
            "0" | "false" | "no" | "off" => Ok(false),
            _ => Err("maintenance control boolean is invalid".to_owned()),
        },
        _ => Err("maintenance control boolean is invalid".to_owned()),
    }
}

fn int_value(value: Option<&Value>, default: i64) -> i64 {
    match value {
        Some(Value::Number(number)) => number.as_i64().unwrap_or(default),
        Some(Value::String(value)) => value.parse().unwrap_or(default),
        Some(Value::Bool(true)) => 1,
        Some(Value::Bool(false)) => 0,
        _ => default,
    }
}

fn configured_int(name: &str, default: i64) -> i64 {
    let raw = env_value(name);
    if raw.is_empty() {
        return default;
    }
    raw.parse().unwrap_or(default)
}

/// Mirrors Python ``maintenance_control._configured_float``.
fn configured_float(name: &str, default: f64) -> f64 {
    let raw = env_value(name);
    if raw.is_empty() {
        return default;
    }
    raw.parse().unwrap_or(default)
}

/// Mirrors Python ``maintenance_control._bounded_int``.
fn bounded_int_value(
    value: Option<&Value>,
    default: i64,
    name: &str,
    minimum: i64,
    maximum: i64,
) -> Result<i64, String> {
    let parsed = int_value(value, default);
    if !(minimum..=maximum).contains(&parsed) {
        return Err(format!("{name} must be between {minimum} and {maximum}"));
    }
    Ok(parsed)
}

/// Mirrors Python ``maintenance_control._bounded_float``.
fn bounded_float_value(
    value: Option<&Value>,
    default: f64,
    name: &str,
    minimum: f64,
    maximum: f64,
) -> Result<f64, String> {
    let parsed = match value {
        None | Some(Value::Null) => default,
        Some(Value::Number(number)) => number
            .as_f64()
            .ok_or_else(|| format!("{name} must be a number"))?,
        Some(Value::String(value)) => value
            .trim()
            .parse()
            .map_err(|_| format!("{name} must be a number"))?,
        Some(Value::Bool(_)) => return Err(format!("{name} must be a number")),
        _ => return Err(format!("{name} must be a number")),
    };
    if !parsed.is_finite() || !(minimum..=maximum).contains(&parsed) {
        return Err(format!("{name} must be between {minimum} and {maximum}"));
    }
    Ok(parsed)
}

fn positive_float_value(value: Option<&Value>, name: &str) -> Result<Option<f64>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => {
            let parsed = match value {
                Value::Number(number) => number.as_f64(),
                Value::String(value) => value.trim().parse().ok(),
                _ => None,
            };
            match parsed {
                Some(number) if number.is_finite() && number > 0.0 => Ok(Some(number)),
                _ => Err(format!("{name} must be a positive number of seconds")),
            }
        }
    }
}

fn mapping_value<'a>(source: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    source
        .and_then(Value::as_object)
        .and_then(|values| values.get(key))
}

pub fn configured_default_request_max_rounds() -> Result<i64, String> {
    let raw = env_value(REQUEST_MAX_ROUNDS_ENV);
    if raw.is_empty() {
        return Ok(DEFAULT_REQUEST_MAX_ROUNDS);
    }
    let parsed = raw
        .parse::<i64>()
        .map_err(|_| format!("{REQUEST_MAX_ROUNDS_ENV} must be an integer from 1 to 100"))?;
    if !(1..=100).contains(&parsed) {
        return Err(format!(
            "{REQUEST_MAX_ROUNDS_ENV} must be between 1 and 100"
        ));
    }
    Ok(parsed)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaintenanceControlState {
    pub request_enabled: bool,
    pub background_enabled: bool,
    pub maintenance_call_interval_ms: i64,
    pub maintenance_job_cooldown_ms: i64,
    pub poll_interval_seconds: Option<f64>,
    pub background_interval_seconds: Option<f64>,
    pub enabled: bool,
    pub profile: String,
    pub profile_ladder: Vec<Value>,
    pub profile_ladder_configured: bool,
    pub budget: Budget,
    pub spend: Budget,
    pub deferred_cycle: bool,
    pub status_reason: String,
    pub updated_at_ms: i64,
    pub updated_by: String,
    // Orchestrator triage knobs (ADR: doc/adr_maintenance_orchestrator_triage.md).
    // Mirrors Python ``MaintenanceControlState.orchestrator_*`` fields.
    pub orchestrator_enabled: bool,
    pub orchestrator_interval_seconds: f64,
    pub orchestrator_max_tasks_per_cycle: i64,
    pub orchestrator_min_parse_coverage: f64,
    pub orchestrator_retrieval_limit: i64,
    pub orchestrator_recent_change_limit: i64,
    pub orchestrator_max_llm_calls_per_task: i64,
    pub orchestrator_task_time_limit_seconds: f64,
    pub orchestrator_oplog_path: Option<String>,
}

impl MaintenanceControlState {
    #[must_use]
    pub fn default_state() -> Self {
        Self {
            request_enabled: true,
            background_enabled: false,
            maintenance_call_interval_ms: 0,
            maintenance_job_cooldown_ms: 0,
            poll_interval_seconds: None,
            background_interval_seconds: None,
            enabled: true,
            profile: "balanced".to_owned(),
            profile_ladder: Vec::new(),
            profile_ladder_configured: false,
            budget: Budget::new(),
            spend: Budget::new(),
            deferred_cycle: false,
            status_reason: "configured".to_owned(),
            updated_at_ms: 0,
            updated_by: "default".to_owned(),
            orchestrator_enabled: false,
            orchestrator_interval_seconds: 900.0,
            orchestrator_max_tasks_per_cycle: 5,
            orchestrator_min_parse_coverage: 0.6,
            orchestrator_retrieval_limit: 50,
            orchestrator_recent_change_limit: 200,
            orchestrator_max_llm_calls_per_task: 8,
            orchestrator_task_time_limit_seconds: 600.0,
            orchestrator_oplog_path: None,
        }
    }

    pub fn from_mapping(raw: Option<&Value>) -> Result<Self, String> {
        let object = raw.and_then(Value::as_object);
        let profile = object
            .and_then(|values| values.get("profile"))
            .and_then(Value::as_str)
            .map(str::trim)
            .map(str::to_owned)
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| {
                let raw = env_value("LLM_WIKI_MAINTENANCE_PROFILE");
                if raw.is_empty() {
                    let model_class = env_value("LLM_WIKI_MAINTENANCE_MODEL_CLASS");
                    let model_class = if model_class.is_empty() {
                        "unknown".to_owned()
                    } else {
                        model_class
                    };
                    if model_class == "free" {
                        "high".to_owned()
                    } else {
                        "lite".to_owned()
                    }
                } else {
                    raw
                }
            })
            .to_ascii_lowercase();
        if !["high", "balanced", "budgeted", "lite"].contains(&profile.as_str()) {
            return Err(format!("invalid maintenance profile: {profile}"));
        }
        let ladder_levels = if object.is_some_and(|values| values.contains_key("profile_ladder")) {
            normalize_profile_ladder(object.and_then(|values| values.get("profile_ladder")))?
        } else {
            let raw = env_value("LLM_WIKI_MAINTENANCE_PROFILE_LADDER");
            if raw.is_empty() {
                Vec::new()
            } else {
                let parsed = serde_json::from_str::<Value>(&raw).map_err(|_| {
                    "LLM_WIKI_MAINTENANCE_PROFILE_LADDER must be valid JSON".to_owned()
                })?;
                normalize_profile_ladder(Some(&parsed))?
            }
        };
        let request_enabled = bool_value(
            object.and_then(|values| values.get("request_enabled")),
            configured_bool(REQUEST_ENABLED_ENV, true),
        )?;
        let background_enabled = bool_value(
            object.and_then(|values| values.get("background_enabled")),
            configured_bool(BACKGROUND_ENABLED_ENV, false),
        )?;
        let maintenance_call_interval_ms = int_value(
            object.and_then(|values| values.get("maintenance_call_interval_ms")),
            configured_int(CALL_INTERVAL_ENV, 0),
        )
        .max(0);
        let maintenance_job_cooldown_ms = int_value(
            object.and_then(|values| values.get("maintenance_job_cooldown_ms")),
            configured_int(JOB_COOLDOWN_ENV, 0),
        )
        .max(0);
        let poll_interval_seconds = positive_float_value(
            object.and_then(|values| values.get("poll_interval_seconds")),
            "poll_interval_seconds",
        )?;
        let background_interval_seconds = positive_float_value(
            object.and_then(|values| values.get("background_interval_seconds")),
            "background_interval_seconds",
        )?;
        let enabled = bool_value(
            object.and_then(|values| values.get("enabled")),
            configured_bool("LLM_WIKI_MAINTENANCE_ENABLED", false),
        )?;
        // Mirrors Python ``MaintenanceControlState.from_mapping`` orchestrator
        // parsing: mapping value first, environment fallback second.
        let orchestrator_enabled = bool_value(
            object.and_then(|values| values.get("orchestrator_enabled")),
            configured_bool(ORCHESTRATOR_ENABLED_ENV, false),
        )?;
        let orchestrator_interval_seconds = positive_float_value(
            object.and_then(|values| values.get("orchestrator_interval_seconds")),
            "orchestrator_interval_seconds",
        )?
        .unwrap_or_else(|| configured_float(ORCHESTRATOR_INTERVAL_SECONDS_ENV, 900.0));
        let orchestrator_max_tasks_per_cycle = bounded_int_value(
            object.and_then(|values| values.get("orchestrator_max_tasks_per_cycle")),
            configured_int(ORCHESTRATOR_MAX_TASKS_PER_CYCLE_ENV, 5),
            "orchestrator_max_tasks_per_cycle",
            1,
            50,
        )?;
        let orchestrator_min_parse_coverage = bounded_float_value(
            object.and_then(|values| values.get("orchestrator_min_parse_coverage")),
            configured_float(ORCHESTRATOR_MIN_PARSE_COVERAGE_ENV, 0.6),
            "orchestrator_min_parse_coverage",
            0.0,
            1.0,
        )?;
        let orchestrator_retrieval_limit = bounded_int_value(
            object.and_then(|values| values.get("orchestrator_retrieval_limit")),
            configured_int(ORCHESTRATOR_RETRIEVAL_LIMIT_ENV, 50),
            "orchestrator_retrieval_limit",
            1,
            500,
        )?;
        let orchestrator_recent_change_limit = bounded_int_value(
            object.and_then(|values| values.get("orchestrator_recent_change_limit")),
            configured_int(ORCHESTRATOR_RECENT_CHANGE_LIMIT_ENV, 200),
            "orchestrator_recent_change_limit",
            1,
            2_000,
        )?;
        let orchestrator_max_llm_calls_per_task = bounded_int_value(
            object.and_then(|values| values.get("orchestrator_max_llm_calls_per_task")),
            configured_int(ORCHESTRATOR_MAX_LLM_CALLS_PER_TASK_ENV, 8),
            "orchestrator_max_llm_calls_per_task",
            1,
            100,
        )?;
        let orchestrator_task_time_limit_seconds = positive_float_value(
            object.and_then(|values| values.get("orchestrator_task_time_limit_seconds")),
            "orchestrator_task_time_limit_seconds",
        )?
        .unwrap_or_else(|| configured_float(ORCHESTRATOR_TASK_TIME_LIMIT_SECONDS_ENV, 600.0));
        let orchestrator_oplog_path = object
            .and_then(|values| values.get("orchestrator_oplog_path"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                let raw = env_value(ORCHESTRATOR_OPLOG_PATH_ENV);
                if raw.is_empty() {
                    None
                } else {
                    Some(raw)
                }
            });
        let budget = normalize_budget(mapping_value(raw, "budget"))?;
        let spend = normalize_budget(mapping_value(raw, "spend"))?;
        Ok(Self {
            request_enabled,
            background_enabled,
            maintenance_call_interval_ms,
            maintenance_job_cooldown_ms,
            poll_interval_seconds,
            background_interval_seconds,
            enabled,
            profile,
            profile_ladder: ladder_levels
                .iter()
                .map(serde_json::to_value)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())?,
            profile_ladder_configured: object
                .map(|values| {
                    values
                        .get("profile_ladder_configured")
                        .and_then(Value::as_bool)
                        .unwrap_or_else(|| values.contains_key("profile_ladder"))
                })
                .unwrap_or_default(),
            budget,
            spend,
            deferred_cycle: bool_value(
                object.and_then(|values| values.get("deferred_cycle")),
                false,
            )?,
            status_reason: object
                .and_then(|values| values.get("status_reason"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "configured".to_owned()),
            updated_at_ms: int_value(object.and_then(|values| values.get("updated_at_ms")), 0),
            updated_by: object
                .and_then(|values| values.get("updated_by"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "default".to_owned()),
            orchestrator_enabled,
            orchestrator_interval_seconds,
            orchestrator_max_tasks_per_cycle,
            orchestrator_min_parse_coverage,
            orchestrator_retrieval_limit,
            orchestrator_recent_change_limit,
            orchestrator_max_llm_calls_per_task,
            orchestrator_task_time_limit_seconds,
            orchestrator_oplog_path,
        })
    }

    #[must_use]
    pub fn changed_with_clock(mut self, updates: Value, updated_at_ms: i64) -> Self {
        if let Some(value) = updates.as_object() {
            for (key, value) in value {
                match key.as_str() {
                    "request_enabled" => {
                        self.request_enabled = value.as_bool().unwrap_or(self.request_enabled)
                    }
                    "background_enabled" => {
                        self.background_enabled = value.as_bool().unwrap_or(self.background_enabled)
                    }
                    "maintenance_call_interval_ms" => {
                        self.maintenance_call_interval_ms =
                            int_value(Some(value), self.maintenance_call_interval_ms).max(0)
                    }
                    "maintenance_job_cooldown_ms" => {
                        self.maintenance_job_cooldown_ms =
                            int_value(Some(value), self.maintenance_job_cooldown_ms).max(0)
                    }
                    "poll_interval_seconds" => {
                        if let Ok(parsed) =
                            positive_float_value(Some(value), "poll_interval_seconds")
                        {
                            self.poll_interval_seconds = parsed;
                        }
                    }
                    "background_interval_seconds" => {
                        if let Ok(parsed) =
                            positive_float_value(Some(value), "background_interval_seconds")
                        {
                            self.background_interval_seconds = parsed;
                        }
                    }
                    "enabled" => self.enabled = value.as_bool().unwrap_or(self.enabled),
                    "profile" => self.profile = value.as_str().unwrap_or(&self.profile).to_owned(),
                    "profile_ladder" => {
                        self.profile_ladder = value.as_array().cloned().unwrap_or_default()
                    }
                    "profile_ladder_configured" => {
                        self.profile_ladder_configured =
                            value.as_bool().unwrap_or(self.profile_ladder_configured)
                    }
                    "budget" => {
                        self.budget =
                            serde_json::from_value(value.clone()).unwrap_or(self.budget.clone())
                    }
                    "spend" => {
                        self.spend =
                            serde_json::from_value(value.clone()).unwrap_or(self.spend.clone())
                    }
                    "deferred_cycle" => {
                        self.deferred_cycle = value.as_bool().unwrap_or(self.deferred_cycle)
                    }
                    "status_reason" => {
                        self.status_reason =
                            value.as_str().unwrap_or(&self.status_reason).to_owned()
                    }
                    "updated_by" => {
                        self.updated_by = value.as_str().unwrap_or(&self.updated_by).to_owned()
                    }
                    "orchestrator_enabled" => {
                        self.orchestrator_enabled =
                            value.as_bool().unwrap_or(self.orchestrator_enabled)
                    }
                    "orchestrator_interval_seconds" => {
                        if let Ok(Some(parsed)) =
                            positive_float_value(Some(value), "orchestrator_interval_seconds")
                        {
                            self.orchestrator_interval_seconds = parsed;
                        }
                    }
                    "orchestrator_max_tasks_per_cycle" => {
                        if let Ok(parsed) = bounded_int_value(
                            Some(value),
                            self.orchestrator_max_tasks_per_cycle,
                            "orchestrator_max_tasks_per_cycle",
                            1,
                            50,
                        ) {
                            self.orchestrator_max_tasks_per_cycle = parsed;
                        }
                    }
                    "orchestrator_min_parse_coverage" => {
                        if let Ok(parsed) = bounded_float_value(
                            Some(value),
                            self.orchestrator_min_parse_coverage,
                            "orchestrator_min_parse_coverage",
                            0.0,
                            1.0,
                        ) {
                            self.orchestrator_min_parse_coverage = parsed;
                        }
                    }
                    "orchestrator_retrieval_limit" => {
                        if let Ok(parsed) = bounded_int_value(
                            Some(value),
                            self.orchestrator_retrieval_limit,
                            "orchestrator_retrieval_limit",
                            1,
                            500,
                        ) {
                            self.orchestrator_retrieval_limit = parsed;
                        }
                    }
                    "orchestrator_recent_change_limit" => {
                        if let Ok(parsed) = bounded_int_value(
                            Some(value),
                            self.orchestrator_recent_change_limit,
                            "orchestrator_recent_change_limit",
                            1,
                            2_000,
                        ) {
                            self.orchestrator_recent_change_limit = parsed;
                        }
                    }
                    "orchestrator_max_llm_calls_per_task" => {
                        if let Ok(parsed) = bounded_int_value(
                            Some(value),
                            self.orchestrator_max_llm_calls_per_task,
                            "orchestrator_max_llm_calls_per_task",
                            1,
                            100,
                        ) {
                            self.orchestrator_max_llm_calls_per_task = parsed;
                        }
                    }
                    "orchestrator_task_time_limit_seconds" => {
                        if let Ok(Some(parsed)) = positive_float_value(
                            Some(value),
                            "orchestrator_task_time_limit_seconds",
                        ) {
                            self.orchestrator_task_time_limit_seconds = parsed;
                        }
                    }
                    "orchestrator_oplog_path" => {
                        self.orchestrator_oplog_path = value
                            .as_str()
                            .map(str::trim)
                            .filter(|value| !value.is_empty())
                            .map(str::to_owned);
                    }
                    _ => {}
                }
            }
        }
        self.updated_at_ms = updated_at_ms;
        self
    }
}

pub fn corrupt_control_state() -> Result<MaintenanceControlState, String> {
    MaintenanceControlState::from_mapping(Some(&json!({"enabled": false})))
}
/// Mirrors Python ``maintenance_control.MaintenanceControl.serve`` socket
/// timeouts: a listener accept timeout and a per-connection read timeout.
///
/// On Unix this binds a Unix domain socket with `settimeout(0.5)` on the
/// listener and `settimeout(2.0)` on each accepted connection, matching the
/// Python control socket. On non-Unix targets this is a no-op placeholder.
#[cfg(unix)]
pub fn control_socket_timeouts() -> (std::time::Duration, std::time::Duration) {
    // Python: server.settimeout(0.5) on accept, connection.settimeout(2.0) on recv.
    (
        std::time::Duration::from_millis(500),
        std::time::Duration::from_secs(2),
    )
}

/// Non-Unix placeholder: no Unix domain socket available.
#[cfg(not(unix))]
pub fn control_socket_timeouts() -> (std::time::Duration, std::time::Duration) {
    (
        std::time::Duration::from_millis(0),
        std::time::Duration::from_millis(0),
    )
}
