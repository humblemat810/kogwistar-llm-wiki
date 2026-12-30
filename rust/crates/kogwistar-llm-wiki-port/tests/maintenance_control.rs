use kogwistar_llm_wiki_port::maintenance_control::{
    configured_default_request_max_rounds, corrupt_control_state, MaintenanceControlState,
    ORCHESTRATOR_ENABLED_ENV, ORCHESTRATOR_INTERVAL_SECONDS_ENV,
    ORCHESTRATOR_MAX_LLM_CALLS_PER_TASK_ENV, ORCHESTRATOR_MAX_TASKS_PER_CYCLE_ENV,
    ORCHESTRATOR_MIN_PARSE_COVERAGE_ENV, ORCHESTRATOR_OPLOG_PATH_ENV,
    ORCHESTRATOR_RECENT_CHANGE_LIMIT_ENV, ORCHESTRATOR_RETRIEVAL_LIMIT_ENV,
    ORCHESTRATOR_TASK_TIME_LIMIT_SECONDS_ENV,
};
use serde_json::json;
use serial_test::serial;

#[test]
fn default_request_max_rounds_reads_and_validates_environment() {
    std::env::set_var("LLM_WIKI_MAINTENANCE_DEFAULT_REQUEST_MAX_ROUNDS", "4");
    assert_eq!(configured_default_request_max_rounds().unwrap(), 4);
    std::env::set_var("LLM_WIKI_MAINTENANCE_DEFAULT_REQUEST_MAX_ROUNDS", "0");
    assert!(configured_default_request_max_rounds()
        .unwrap_err()
        .contains("between 1 and 100"));
    std::env::set_var("LLM_WIKI_MAINTENANCE_DEFAULT_REQUEST_MAX_ROUNDS", "101");
    assert!(configured_default_request_max_rounds()
        .unwrap_err()
        .contains("between 1 and 100"));
    std::env::remove_var("LLM_WIKI_MAINTENANCE_DEFAULT_REQUEST_MAX_ROUNDS");
}

#[test]
fn control_state_maps_python_wire_fields() {
    std::env::remove_var("LLM_WIKI_MAINTENANCE_PROFILE");
    std::env::remove_var("LLM_WIKI_MAINTENANCE_MODEL_CLASS");
    std::env::remove_var("LLM_WIKI_MAINTENANCE_PROFILE_LADDER");
    std::env::remove_var("LLM_WIKI_MAINTENANCE_ENABLED");
    std::env::remove_var("LLM_WIKI_MAINTENANCE_REQUEST_ENABLED");
    std::env::remove_var("LLM_WIKI_MAINTENANCE_BACKGROUND_ENABLED");
    let state = MaintenanceControlState::from_mapping(Some(&json!({
        "request_enabled": false,
        "background_enabled": true,
        "enabled": true,
        "profile": "budgeted",
        "profile_ladder": [{"name": "primary", "provider": "codex", "profile": "high"}],
        "budget": {"daily": {"output_tokens": 20}},
        "spend": {"daily": {"output_tokens": 5}},
        "deferred_cycle": true,
        "status_reason": "operator",
        "updated_at_ms": 123,
        "updated_by": "test"
    })))
    .unwrap();
    assert!(!state.request_enabled);
    assert!(state.background_enabled);
    assert_eq!(state.profile, "budgeted");
    assert!(state.profile_ladder_configured);
    assert_eq!(state.budget["daily"]["output_tokens"], 20.0);
    assert_eq!(state.spend["daily"]["output_tokens"], 5.0);
}

#[test]
fn corrupt_control_fails_closed() {
    let state = corrupt_control_state().unwrap();
    assert!(!state.enabled);
    assert_eq!(state.status_reason, "configured");
}

#[test]
fn changed_state_uses_python_fields_and_clock() {
    let state = MaintenanceControlState::default_state();
    let next = state.changed_with_clock(
        json!({
            "request_enabled": false,
            "background_enabled": true,
            "status_reason": "blocked_context_window",
            "updated_by": "maintenance-context-guard"
        }),
        1234,
    );
    assert!(!next.request_enabled);
    assert!(next.background_enabled);
    assert_eq!(next.status_reason, "blocked_context_window");
    assert_eq!(next.updated_by, "maintenance-context-guard");
    assert_eq!(next.updated_at_ms, 1234);
}

#[test]
#[serial]
fn control_state_maps_python_pacing_wire_fields() {
    std::env::remove_var("LLM_WIKI_MAINTENANCE_CALL_INTERVAL_MS");
    std::env::remove_var("LLM_WIKI_MAINTENANCE_JOB_COOLDOWN_MS");
    let state = MaintenanceControlState::from_mapping(Some(&json!({
        "maintenance_call_interval_ms": 250,
        "maintenance_job_cooldown_ms": 100,
        "poll_interval_seconds": 2.5,
        "background_interval_seconds": 30
    })))
    .unwrap();
    assert_eq!(state.maintenance_call_interval_ms, 250);
    assert_eq!(state.maintenance_job_cooldown_ms, 100);
    assert_eq!(state.poll_interval_seconds, Some(2.5));
    assert_eq!(state.background_interval_seconds, Some(30.0));
}

#[test]
#[serial]
fn pacing_intervals_fail_closed_on_non_positive_values() {
    std::env::remove_var("LLM_WIKI_MAINTENANCE_CALL_INTERVAL_MS");
    std::env::remove_var("LLM_WIKI_MAINTENANCE_JOB_COOLDOWN_MS");
    let error = MaintenanceControlState::from_mapping(Some(&json!({
        "poll_interval_seconds": 0
    })))
    .unwrap_err();
    assert!(error.contains("poll_interval_seconds must be a positive number of seconds"));
    let state = MaintenanceControlState::from_mapping(Some(&json!({
        "maintenance_call_interval_ms": -5,
        "maintenance_job_cooldown_ms": -1
    })))
    .unwrap();
    assert_eq!(state.maintenance_call_interval_ms, 0);
    assert_eq!(state.maintenance_job_cooldown_ms, 0);
}

#[test]
#[serial]
fn pacing_defaults_read_environment() {
    std::env::set_var("LLM_WIKI_MAINTENANCE_CALL_INTERVAL_MS", "300");
    std::env::set_var("LLM_WIKI_MAINTENANCE_JOB_COOLDOWN_MS", "75");
    let state = MaintenanceControlState::from_mapping(None).unwrap();
    assert_eq!(state.maintenance_call_interval_ms, 300);
    assert_eq!(state.maintenance_job_cooldown_ms, 75);
    std::env::remove_var("LLM_WIKI_MAINTENANCE_CALL_INTERVAL_MS");
    std::env::remove_var("LLM_WIKI_MAINTENANCE_JOB_COOLDOWN_MS");
    let state = MaintenanceControlState::from_mapping(None).unwrap();
    assert_eq!(state.maintenance_call_interval_ms, 0);
    assert_eq!(state.maintenance_job_cooldown_ms, 0);
}

#[test]
fn changed_state_updates_pacing_fields() {
    let state = MaintenanceControlState::default_state();
    let next = state.changed_with_clock(
        json!({
            "maintenance_call_interval_ms": 500,
            "maintenance_job_cooldown_ms": 250,
            "poll_interval_seconds": 1.5,
            "background_interval_seconds": 60
        }),
        99,
    );
    assert_eq!(next.maintenance_call_interval_ms, 500);
    assert_eq!(next.maintenance_job_cooldown_ms, 250);
    assert_eq!(next.poll_interval_seconds, Some(1.5));
    assert_eq!(next.background_interval_seconds, Some(60.0));
    assert_eq!(next.updated_at_ms, 99);
}

fn clear_orchestrator_env() {
    std::env::remove_var(ORCHESTRATOR_ENABLED_ENV);
    std::env::remove_var(ORCHESTRATOR_INTERVAL_SECONDS_ENV);
    std::env::remove_var(ORCHESTRATOR_MAX_TASKS_PER_CYCLE_ENV);
    std::env::remove_var(ORCHESTRATOR_MIN_PARSE_COVERAGE_ENV);
    std::env::remove_var(ORCHESTRATOR_RETRIEVAL_LIMIT_ENV);
    std::env::remove_var(ORCHESTRATOR_RECENT_CHANGE_LIMIT_ENV);
    std::env::remove_var(ORCHESTRATOR_MAX_LLM_CALLS_PER_TASK_ENV);
    std::env::remove_var(ORCHESTRATOR_TASK_TIME_LIMIT_SECONDS_ENV);
    std::env::remove_var(ORCHESTRATOR_OPLOG_PATH_ENV);
}

#[test]
#[serial]
fn orchestrator_control_defaults_are_disabled() {
    clear_orchestrator_env();
    let state = MaintenanceControlState::default_state();
    assert!(!state.orchestrator_enabled);
    assert_eq!(state.orchestrator_max_tasks_per_cycle, 5);
    assert_eq!(state.orchestrator_min_parse_coverage, 0.6);
    assert_eq!(state.orchestrator_interval_seconds, 900.0);
    assert_eq!(state.orchestrator_retrieval_limit, 50);
    assert_eq!(state.orchestrator_recent_change_limit, 200);
    assert_eq!(state.orchestrator_max_llm_calls_per_task, 8);
    assert_eq!(state.orchestrator_task_time_limit_seconds, 600.0);
    assert!(state.orchestrator_oplog_path.is_none());
    assert!(
        !MaintenanceControlState::from_mapping(Some(&json!({})))
            .unwrap()
            .orchestrator_enabled
    );
}

#[test]
#[serial]
fn orchestrator_control_env_and_update_roundtrip() {
    clear_orchestrator_env();
    std::env::set_var(ORCHESTRATOR_ENABLED_ENV, "1");
    std::env::set_var(ORCHESTRATOR_MAX_TASKS_PER_CYCLE_ENV, "3");
    let state = MaintenanceControlState::from_mapping(Some(&json!({}))).unwrap();
    assert!(state.orchestrator_enabled);
    assert_eq!(state.orchestrator_max_tasks_per_cycle, 3);

    let updated = state.changed_with_clock(
        json!({
            "orchestrator_enabled": true,
            "orchestrator_max_tasks_per_cycle": 4,
            "orchestrator_min_parse_coverage": 0.4,
            "orchestrator_interval_seconds": 60,
            "orchestrator_oplog_path": "/tmp/changes.jsonl"
        }),
        77,
    );
    assert!(updated.orchestrator_enabled);
    assert_eq!(updated.orchestrator_max_tasks_per_cycle, 4);
    assert_eq!(updated.orchestrator_min_parse_coverage, 0.4);
    assert_eq!(updated.orchestrator_interval_seconds, 60.0);
    assert_eq!(
        updated.orchestrator_oplog_path.as_deref(),
        Some("/tmp/changes.jsonl")
    );
    assert_eq!(updated.updated_at_ms, 77);

    let reloaded = MaintenanceControlState::from_mapping(Some(&json!({
        "orchestrator_enabled": updated.orchestrator_enabled,
        "orchestrator_max_tasks_per_cycle": updated.orchestrator_max_tasks_per_cycle,
        "orchestrator_oplog_path": updated.orchestrator_oplog_path
    })))
    .unwrap();
    assert!(reloaded.orchestrator_enabled);
    assert_eq!(reloaded.orchestrator_max_tasks_per_cycle, 4);
    assert_eq!(
        reloaded.orchestrator_oplog_path.as_deref(),
        Some("/tmp/changes.jsonl")
    );
    clear_orchestrator_env();
}

#[test]
#[serial]
fn orchestrator_control_rejects_out_of_range_values() {
    clear_orchestrator_env();
    let error = MaintenanceControlState::from_mapping(Some(&json!({
        "orchestrator_max_tasks_per_cycle": 0
    })))
    .unwrap_err();
    assert!(error.contains("orchestrator_max_tasks_per_cycle must be between 1 and 50"));
    let error = MaintenanceControlState::from_mapping(Some(&json!({
        "orchestrator_min_parse_coverage": 1.5
    })))
    .unwrap_err();
    assert!(error.contains("orchestrator_min_parse_coverage must be between 0 and 1"));
    let error = MaintenanceControlState::from_mapping(Some(&json!({
        "orchestrator_interval_seconds": 0
    })))
    .unwrap_err();
    assert!(error.contains("orchestrator_interval_seconds must be a positive number of seconds"));
    clear_orchestrator_env();
}
