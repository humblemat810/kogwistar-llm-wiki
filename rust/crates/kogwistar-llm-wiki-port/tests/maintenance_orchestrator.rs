use std::collections::{BTreeMap, BTreeSet};

use kogwistar_llm_wiki_port::maintenance_orchestrator::{
    is_terminal_child_job, terminal_job_ids, triage_maintenance_work, OrchestratorRevision,
    OrchestratorTriageInput, OrchestratorTriageReport, RetrievalGap, SourceTriageSnapshot,
    CROSSLINK_CURATION_KIND, PARSE_RETRY_KIND, REPARSE_REGION_KIND,
};

fn revision(source_document_id: &str) -> OrchestratorRevision {
    OrchestratorRevision {
        source_revision_id: "rev-1".to_owned(),
        source_digest: "a".repeat(64),
        revision_document_id: source_document_id.to_owned(),
    }
}

fn snapshot(source_document_id: &str) -> SourceTriageSnapshot {
    SourceTriageSnapshot {
        source_document_id: source_document_id.to_owned(),
        operation_mode: "parse_first".to_owned(),
        raw_text_length: 1000,
        revision: Some(revision(source_document_id)),
        session_phase: Some("parsed_graph_persisted".to_owned()),
        session_id: Some("session-1".to_owned()),
        active_session_id: Some("session-1".to_owned()),
        pending_frontier_items: 0,
        active_view_coverage: Some(1.0),
        uncovered_region: None,
        redirected: false,
        last_activity_ms: 100,
    }
}

fn triage(
    sources: Vec<SourceTriageSnapshot>,
    retrieval_gaps: Vec<RetrievalGap>,
    max_tasks: i64,
) -> OrchestratorTriageReport {
    triage_maintenance_work(
        &OrchestratorTriageInput {
            sources,
            retrieval_gaps,
            recent_change_count: 0,
        },
        max_tasks,
        0.6,
        8,
        600.0,
    )
}

fn budgets(max_llm_calls: i64) -> BTreeMap<String, i64> {
    BTreeMap::from([("max_llm_calls".to_owned(), max_llm_calls)])
}

fn quota(max_items: i64) -> BTreeMap<String, i64> {
    BTreeMap::from([("max_items".to_owned(), max_items)])
}

#[test]
fn triage_issues_parse_retry_for_failed_session() {
    let report = triage(
        vec![SourceTriageSnapshot {
            session_phase: Some("failed".to_owned()),
            ..snapshot("src-1")
        }],
        Vec::new(),
        5,
    );
    assert_eq!(report.tasks.len(), 1);
    let task = &report.tasks[0];
    assert_eq!(task.kind, PARSE_RETRY_KIND);
    assert_eq!(task.source_document_id, "src-1");
    assert_eq!(task.reason, "parse_session_failed");
    assert!(!task.prompt_guidance.is_empty());
    assert_eq!(task.budgets, budgets(8));
    assert_eq!(task.time_limit_seconds, 600.0);
    assert_eq!(task.quota, quota(1));
    assert_eq!(task.target_ids, vec!["session-1".to_owned()]);
    assert!(report.skipped.is_empty());
}

#[test]
fn triage_issues_parse_retry_for_review_required_session() {
    let report = triage(
        vec![SourceTriageSnapshot {
            session_phase: Some("review_required".to_owned()),
            ..snapshot("src-1")
        }],
        Vec::new(),
        5,
    );
    assert_eq!(report.tasks.len(), 1);
    assert_eq!(report.tasks[0].reason, "parse_review_required");
    assert_eq!(report.tasks[0].kind, PARSE_RETRY_KIND);
}

#[test]
fn triage_skips_parse_for_redirected_sources() {
    let report = triage(
        vec![SourceTriageSnapshot {
            session_phase: Some("failed".to_owned()),
            redirected: true,
            ..snapshot("src-1")
        }],
        Vec::new(),
        5,
    );
    assert!(report.tasks.is_empty());
    assert!(report
        .skipped
        .iter()
        .any(|skip| skip.source_document_id == "src-1" && skip.reason == "projection_redirected"));
}

#[test]
fn triage_skips_sources_without_revision() {
    let report = triage(
        vec![SourceTriageSnapshot {
            revision: None,
            ..snapshot("src-1")
        }],
        Vec::new(),
        5,
    );
    assert!(report.tasks.is_empty());
    assert!(
        report
            .skipped
            .iter()
            .any(|skip| skip.source_document_id == "src-1"
                && skip.reason == "source_revision_missing")
    );
}

#[test]
fn triage_issues_crosslink_task_for_retrieval_insufficiency() {
    let report = triage(
        vec![snapshot("src-1")],
        vec![RetrievalGap {
            source_document_id: Some("src-1".to_owned()),
            insufficiency_reason: "no_direct_answer".to_owned(),
            created_at_ms: 200,
        }],
        5,
    );
    let crosslink_tasks: Vec<_> = report
        .tasks
        .iter()
        .filter(|task| task.kind == CROSSLINK_CURATION_KIND)
        .collect();
    assert_eq!(crosslink_tasks.len(), 1);
    let task = crosslink_tasks[0];
    assert_eq!(task.source_document_id, "src-1");
    assert!(task.reason.starts_with("retrieval_insufficient"));
    assert!(task.prompt_guidance.contains("no_direct_answer"));
    assert_eq!(task.quota, quota(1));
}

#[test]
fn triage_issues_finer_parse_for_coarse_coverage() {
    let report = triage(
        vec![SourceTriageSnapshot {
            session_phase: Some("parsed_graph_persisted".to_owned()),
            active_view_coverage: Some(0.2),
            uncovered_region: Some((200, 800)),
            ..snapshot("src-1")
        }],
        Vec::new(),
        5,
    );
    assert_eq!(report.tasks.len(), 1);
    let task = &report.tasks[0];
    assert_eq!(task.kind, REPARSE_REGION_KIND);
    assert_eq!(task.reason, "parse_coverage_below_threshold");
    assert_eq!(task.region, Some((200, 800)));
}

#[test]
fn triage_continues_in_progress_session_with_frontier_quota() {
    let report = triage(
        vec![SourceTriageSnapshot {
            session_phase: Some("parsing_regions".to_owned()),
            pending_frontier_items: 3,
            active_session_id: Some("session-active".to_owned()),
            session_id: Some("session-old".to_owned()),
            ..snapshot("src-1")
        }],
        Vec::new(),
        5,
    );
    assert_eq!(report.tasks.len(), 1);
    let task = &report.tasks[0];
    assert_eq!(task.kind, PARSE_RETRY_KIND);
    assert_eq!(task.reason, "parse_session_in_progress");
    assert_eq!(task.quota, quota(3));
    assert_eq!(task.target_ids, vec!["session-active".to_owned()]);
}

#[test]
fn triage_caps_tasks_orders_by_recent_activity_and_dedupes() {
    let sources = vec![
        SourceTriageSnapshot {
            session_phase: Some("failed".to_owned()),
            last_activity_ms: 10,
            ..snapshot("src-old")
        },
        SourceTriageSnapshot {
            session_phase: Some("failed".to_owned()),
            last_activity_ms: 900,
            ..snapshot("src-new")
        },
        SourceTriageSnapshot {
            session_phase: Some("review_required".to_owned()),
            last_activity_ms: 500,
            ..snapshot("src-mid")
        },
        SourceTriageSnapshot {
            session_phase: Some("failed".to_owned()),
            last_activity_ms: 900,
            ..snapshot("src-new")
        },
        SourceTriageSnapshot {
            session_phase: Some("parsed_graph_persisted".to_owned()),
            active_view_coverage: Some(0.1),
            uncovered_region: Some((0, 900)),
            last_activity_ms: 950,
            ..snapshot("src-coarse")
        },
    ];
    let report = triage(sources, Vec::new(), 2);
    assert_eq!(report.tasks.len(), 2);
    assert_eq!(report.tasks[0].source_document_id, "src-new");
    assert_eq!(report.tasks[1].source_document_id, "src-mid");
    let kinds: BTreeMap<&str, &str> = report
        .tasks
        .iter()
        .map(|task| (task.source_document_id.as_str(), task.kind.as_str()))
        .collect();
    assert_eq!(
        kinds,
        BTreeMap::from([("src-new", PARSE_RETRY_KIND), ("src-mid", PARSE_RETRY_KIND),])
    );
}

#[test]
fn terminal_job_ids_collects_done_and_failed() {
    let mut captured: Vec<(String, i64)> = Vec::new();
    let ids = terminal_job_ids(
        |status, limit| {
            captured.push((status.to_string(), limit));
            match status {
                "DONE" => vec!["job-done-1".to_owned(), "job-done-2".to_owned()],
                "FAILED" => vec!["job-failed-1".to_owned()],
                _ => vec![],
            }
        },
        "ws-1:maintenance_jobs",
    );
    assert_eq!(
        ids,
        BTreeSet::from([
            "job-done-1".to_owned(),
            "job-done-2".to_owned(),
            "job-failed-1".to_owned(),
        ])
    );
    assert_eq!(captured.len(), 2);
    assert_eq!(captured[0], ("DONE".to_string(), 500));
    assert_eq!(captured[1], ("FAILED".to_string(), 500));
}

#[test]
fn terminal_job_ids_ignores_pending_jobs() {
    let ids = terminal_job_ids(
        |status, _limit| {
            if status == "PENDING" {
                vec!["job-pending-1".to_owned()]
            } else {
                vec![]
            }
        },
        "ws-1:maintenance_jobs",
    );
    assert!(ids.is_empty());
}

#[test]
fn is_terminal_child_job_matches_contained_id() {
    let terminal = BTreeSet::from(["job-abc".to_owned(), "job-def".to_owned()]);
    assert!(is_terminal_child_job(&terminal, "job-abc"));
    assert!(!is_terminal_child_job(&terminal, "job-xyz"));
}

#[test]
fn is_terminal_child_job_empty_set_never_matches() {
    let terminal: BTreeSet<String> = BTreeSet::new();
    assert!(!is_terminal_child_job(&terminal, "any-job"));
}
