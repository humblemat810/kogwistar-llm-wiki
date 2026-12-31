//! Deterministic orchestrator triage rules.
//!
//! Mirrors Python ``src/kogwistar_llm_wiki/maintenance/orchestrator_triage.py``
//! (pure triage rules: ``triage_maintenance_work`` and its snapshot/task
//! dataclasses). The worker scheduling, daemon enqueue, and engine reads are
//! Python-owned in ``src/kogwistar_llm_wiki/maintenance/worker_orchestrator.py``
//! and ``src/kogwistar_llm_wiki/daemons/maintenance_daemon.py``; this module
//! mirrors the contract surface only. See
//! ``doc/adr_maintenance_orchestrator_triage.md``.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

/// Mirrors Python ``orchestrator_triage.PARSE_RETRY_KIND``.
pub const PARSE_RETRY_KIND: &str = "document_parse_graph";
/// Mirrors Python ``orchestrator_triage.REPARSE_REGION_KIND``.
pub const REPARSE_REGION_KIND: &str = "document_reparse_region";
/// Mirrors Python ``orchestrator_triage.CROSSLINK_CURATION_KIND``.
pub const CROSSLINK_CURATION_KIND: &str = "document_propose_crosslinks";

/// Mirrors Python ``orchestrator_triage._FAILED_PHASES``.
const FAILED_PHASES: [&str; 2] = ["failed", "review_required"];

/// Mirrors Python ``orchestrator_triage._PARSE_PRIORITY``.
fn parse_priority(reason: &str) -> i64 {
    match reason {
        "failed" | "review_required" => 0,
        "parse_coverage_below_threshold" => 1,
        "retrieval_insufficient" => 2,
        "parse_session_in_progress" => 3,
        _ => 3,
    }
}

/// Mirrors Python ``orchestrator_triage.OrchestratorRevision``.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OrchestratorRevision {
    pub source_revision_id: String,
    pub source_digest: String,
    pub revision_document_id: String,
}

/// Mirrors Python ``orchestrator_triage.SourceTriageSnapshot``.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceTriageSnapshot {
    pub source_document_id: String,
    pub operation_mode: String,
    pub raw_text_length: i64,
    pub revision: Option<OrchestratorRevision>,
    pub session_phase: Option<String>,
    pub session_id: Option<String>,
    pub active_session_id: Option<String>,
    pub pending_frontier_items: i64,
    pub active_view_coverage: Option<f64>,
    pub uncovered_region: Option<(i64, i64)>,
    pub redirected: bool,
    pub last_activity_ms: i64,
}

/// Mirrors Python ``orchestrator_triage.RetrievalGap``.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RetrievalGap {
    pub source_document_id: Option<String>,
    pub insufficiency_reason: String,
    pub created_at_ms: i64,
}

/// Mirrors Python ``orchestrator_triage.OrchestratorTriageInput``.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OrchestratorTriageInput {
    pub sources: Vec<SourceTriageSnapshot>,
    pub retrieval_gaps: Vec<RetrievalGap>,
    pub recent_change_count: i64,
}

/// Mirrors Python ``orchestrator_triage.OrchestratorTask``.
#[derive(Clone, Debug, PartialEq)]
pub struct OrchestratorTask {
    pub kind: String,
    pub source_document_id: String,
    pub reason: String,
    pub prompt_guidance: String,
    pub budgets: BTreeMap<String, i64>,
    pub time_limit_seconds: f64,
    pub quota: BTreeMap<String, i64>,
    pub region: Option<(i64, i64)>,
    pub target_ids: Vec<String>,
}

/// Mirrors Python ``orchestrator_triage.OrchestratorSkip``.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrchestratorSkip {
    pub source_document_id: String,
    pub reason: String,
}

/// Mirrors Python ``orchestrator_triage.OrchestratorTriageReport``.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OrchestratorTriageReport {
    pub tasks: Vec<OrchestratorTask>,
    pub skipped: Vec<OrchestratorSkip>,
    pub recent_change_count: i64,
}

/// Mirrors Python ``worker_orchestrator._terminal_job_ids``.
///
/// Collects job ids already in a terminal state (DONE/FAILED) for a workspace
/// namespace, using a caller-supplied job lister. The orchestrator reuses a
/// deterministic child job id keyed on (workspace, kind, source, reason); a
/// prior child that already reached a terminal state must not be re-enqueued,
/// otherwise the queue's pending-only coalesce path misses it and the insert
/// collides on the primary key.
///
/// `list_jobs(status, limit)` should return the `job_id` strings for jobs in
/// the given status, up to `limit` entries.
#[must_use]
pub fn terminal_job_ids<F>(mut list_jobs: F, namespace: &str) -> BTreeSet<String>
where
    F: FnMut(&str, i64) -> Vec<String>,
{
    let _ = namespace; // namespace is used by the caller to scope the lister.
    let mut terminal = BTreeSet::new();
    for status in ["DONE", "FAILED"] {
        for job_id in list_jobs(status, 500) {
            terminal.insert(job_id);
        }
    }
    terminal
}

/// Mirrors Python ``worker_orchestrator._enqueue_orchestrator_tasks`` terminal
/// guard: returns `true` if a deterministic child job id already exists in a
/// terminal state and should be skipped as `already_persisted`.
#[must_use]
pub fn is_terminal_child_job(terminal_job_ids: &BTreeSet<String>, job_id: &str) -> bool {
    terminal_job_ids.contains(job_id)
}

/// Mirrors Python ``orchestrator_triage._parse_prompt_guidance``.
fn parse_prompt_guidance(snapshot: &SourceTriageSnapshot, reason: &str) -> String {
    format!(
        "Orchestrator triage for source {}: {reason}. \
Focus extraction on the uncovered or failed region first; keep every \
claim grounded in the source text and preserve provenance.",
        snapshot.source_document_id
    )
}

/// Mirrors Python ``orchestrator_triage._coverage_prompt_guidance``.
fn coverage_prompt_guidance(snapshot: &SourceTriageSnapshot) -> String {
    let region_text = match snapshot.uncovered_region {
        Some((start, end)) => format!("characters {start}..{end}"),
        None => "the uncovered tail".to_owned(),
    };
    let coverage = snapshot.active_view_coverage.unwrap_or(0.0);
    format!(
        "Orchestrator triage for source {}: the active \
parse view covers only {:.0}% of the source. \
Reparse the largest uncovered region ({region_text}) so curation sees \
finer-grained evidence.",
        snapshot.source_document_id,
        coverage * 100.0
    )
}

/// Mirrors Python ``orchestrator_triage._crosslink_prompt_guidance``.
fn crosslink_prompt_guidance(snapshot: &SourceTriageSnapshot, gaps: &[&RetrievalGap]) -> String {
    let mut reasons: BTreeSet<&str> = BTreeSet::new();
    for gap in gaps {
        if !gap.insufficiency_reason.is_empty() {
            reasons.insert(gap.insufficiency_reason.as_str());
        }
    }
    let reason_text = if reasons.is_empty() {
        "repeated insufficient retrieval".to_owned()
    } else {
        reasons.into_iter().collect::<Vec<_>>().join("; ")
    };
    format!(
        "Orchestrator triage for source {}: recent \
retrieval turns cited this source's evidence and ended insufficient \
({reason_text}). Propose crosslinks that connect the cited concepts so \
future queries can reach them; never mutate accepted evidence.",
        snapshot.source_document_id
    )
}

/// Mirrors Python ``orchestrator_triage.triage_maintenance_work``.
///
/// Priority order is fixed: failed and review-required parse sessions share
/// the top class, then coarse parse coverage, then retrieval-insufficiency
/// curation, then in-progress continuation. Within a priority, the most
/// recently active source wins. Redirected sources are never given parse or
/// curation work. One task per ``(kind, source)`` pair; at most ``max_tasks``
/// tasks are returned.
#[must_use]
pub fn triage_maintenance_work(
    triage_input: &OrchestratorTriageInput,
    max_tasks: i64,
    min_parse_coverage: f64,
    max_llm_calls_per_task: i64,
    task_time_limit_seconds: f64,
) -> OrchestratorTriageReport {
    let mut candidates: Vec<(i64, i64, String, OrchestratorTask)> = Vec::new();
    let mut skipped: Vec<OrchestratorSkip> = Vec::new();
    let mut gaps_by_source: HashMap<&str, Vec<&RetrievalGap>> = HashMap::new();
    for gap in &triage_input.retrieval_gaps {
        if let Some(source_id) = gap.source_document_id.as_deref() {
            if !source_id.is_empty() {
                gaps_by_source.entry(source_id).or_default().push(gap);
            }
        }
    }

    let mut sources: Vec<&SourceTriageSnapshot> = triage_input.sources.iter().collect();
    sources.sort_by(|left, right| {
        right
            .last_activity_ms
            .cmp(&left.last_activity_ms)
            .then_with(|| left.source_document_id.cmp(&right.source_document_id))
    });

    let mut seen_sources: BTreeSet<String> = BTreeSet::new();
    for snapshot in sources {
        let source_id = snapshot.source_document_id.as_str();
        if source_id.is_empty() || seen_sources.contains(source_id) {
            continue;
        }
        seen_sources.insert(source_id.to_owned());

        if snapshot.redirected {
            skipped.push(OrchestratorSkip {
                source_document_id: source_id.to_owned(),
                reason: "projection_redirected".to_owned(),
            });
            continue;
        }
        if snapshot.revision.is_none() {
            skipped.push(OrchestratorSkip {
                source_document_id: source_id.to_owned(),
                reason: "source_revision_missing".to_owned(),
            });
            continue;
        }

        let phase = snapshot.session_phase.as_deref().unwrap_or("");
        let session_target = snapshot
            .active_session_id
            .as_deref()
            .or(snapshot.session_id.as_deref())
            .unwrap_or("");
        let budgets =
            || BTreeMap::from([("max_llm_calls".to_owned(), max_llm_calls_per_task.max(0))]);
        if FAILED_PHASES.contains(&phase) {
            let is_failure = phase == "failed";
            let reason = if is_failure {
                "parse_session_failed"
            } else {
                "parse_review_required"
            };
            candidates.push((
                parse_priority(if is_failure {
                    "failed"
                } else {
                    "review_required"
                }),
                -snapshot.last_activity_ms,
                source_id.to_owned(),
                OrchestratorTask {
                    kind: PARSE_RETRY_KIND.to_owned(),
                    source_document_id: source_id.to_owned(),
                    reason: reason.to_owned(),
                    prompt_guidance: parse_prompt_guidance(snapshot, reason),
                    budgets: budgets(),
                    time_limit_seconds: task_time_limit_seconds,
                    quota: BTreeMap::from([("max_items".to_owned(), 1)]),
                    region: None,
                    target_ids: if session_target.is_empty() {
                        Vec::new()
                    } else {
                        vec![session_target.to_owned()]
                    },
                },
            ));
        } else if !phase.is_empty()
            && phase != "parsed_graph_persisted"
            && snapshot.pending_frontier_items > 0
        {
            let reason = "parse_session_in_progress";
            candidates.push((
                parse_priority(reason),
                -snapshot.last_activity_ms,
                source_id.to_owned(),
                OrchestratorTask {
                    kind: PARSE_RETRY_KIND.to_owned(),
                    source_document_id: source_id.to_owned(),
                    reason: reason.to_owned(),
                    prompt_guidance: parse_prompt_guidance(snapshot, reason),
                    budgets: budgets(),
                    time_limit_seconds: task_time_limit_seconds,
                    quota: BTreeMap::from([(
                        "max_items".to_owned(),
                        snapshot.pending_frontier_items,
                    )]),
                    region: None,
                    target_ids: if session_target.is_empty() {
                        Vec::new()
                    } else {
                        vec![session_target.to_owned()]
                    },
                },
            ));
        } else if phase == "parsed_graph_persisted" {
            if let Some(coverage) = snapshot.active_view_coverage {
                if coverage < min_parse_coverage && snapshot.raw_text_length > 0 {
                    let reason = "parse_coverage_below_threshold";
                    candidates.push((
                        parse_priority(reason),
                        -snapshot.last_activity_ms,
                        source_id.to_owned(),
                        OrchestratorTask {
                            kind: REPARSE_REGION_KIND.to_owned(),
                            source_document_id: source_id.to_owned(),
                            reason: reason.to_owned(),
                            prompt_guidance: coverage_prompt_guidance(snapshot),
                            budgets: budgets(),
                            time_limit_seconds: task_time_limit_seconds,
                            quota: BTreeMap::from([("max_items".to_owned(), 1)]),
                            region: snapshot.uncovered_region,
                            target_ids: snapshot
                                .session_id
                                .as_deref()
                                .filter(|value| !value.is_empty())
                                .map(|value| vec![value.to_owned()])
                                .unwrap_or_default(),
                        },
                    ));
                }
            }
        }

        let source_gaps = gaps_by_source
            .get(source_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if !source_gaps.is_empty() {
            let reason = format!(
                "retrieval_insufficient:{}",
                source_gaps[0].insufficiency_reason
            );
            candidates.push((
                parse_priority("retrieval_insufficient"),
                -snapshot.last_activity_ms,
                source_id.to_owned(),
                OrchestratorTask {
                    kind: CROSSLINK_CURATION_KIND.to_owned(),
                    source_document_id: source_id.to_owned(),
                    reason,
                    prompt_guidance: crosslink_prompt_guidance(snapshot, source_gaps),
                    budgets: budgets(),
                    time_limit_seconds: task_time_limit_seconds,
                    quota: BTreeMap::from([("max_items".to_owned(), source_gaps.len() as i64)]),
                    region: None,
                    target_ids: Vec::new(),
                },
            ));
        }
    }

    candidates.sort_by(|left, right| (left.0, left.1, &left.2).cmp(&(right.0, right.1, &right.2)));
    let task_cap = max_tasks.max(0);
    let mut tasks: Vec<OrchestratorTask> = Vec::new();
    let mut issued_pairs: BTreeSet<(String, String)> = BTreeSet::new();
    for (_, _, _, task) in candidates {
        let pair = (task.kind.clone(), task.source_document_id.clone());
        if issued_pairs.contains(&pair) {
            continue;
        }
        issued_pairs.insert(pair);
        tasks.push(task);
        if tasks.len() as i64 >= task_cap {
            break;
        }
    }
    OrchestratorTriageReport {
        tasks,
        skipped,
        recent_change_count: triage_input.recent_change_count,
    }
}
