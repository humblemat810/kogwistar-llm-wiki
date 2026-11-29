use kogwistar_llm_wiki_port::parsing::parse_generation_store::{
    NamedProjectionStore, ParseGeneration, ParseGenerationCommit, ParseGenerationMember,
    ParseGenerationStatus, ParseGenerationStore, ParseGenerationStoreError, ProjectionRow,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Mutex;

struct FakeStore {
    rows: Mutex<BTreeMap<String, serde_json::Value>>,
}

impl FakeStore {
    fn new() -> Self {
        Self {
            rows: Mutex::new(BTreeMap::new()),
        }
    }
}

impl NamedProjectionStore for FakeStore {
    fn get_named_projection(&self, _namespace: &str, key: &str) -> Option<ProjectionRow> {
        let rows = self.rows.lock().unwrap();
        let row = rows.get(key)?;
        Some(ProjectionRow {
            payload: row.get("payload")?.as_object()?.clone(),
            last_authoritative_seq: row
                .get("last_authoritative_seq")
                .and_then(|value| value.as_i64()),
            last_materialized_seq: row
                .get("last_materialized_seq")
                .and_then(|value| value.as_i64()),
        })
    }

    fn compare_and_swap_named_projection(
        &self,
        _namespace: &str,
        key: &str,
        payload: serde_json::Value,
        expected_last_authoritative_seq: Option<i64>,
        expected_last_materialized_seq: Option<i64>,
        last_authoritative_seq: i64,
        last_materialized_seq: i64,
        _projection_schema_version: u32,
        _materialization_status: &str,
    ) -> bool {
        let mut rows = self.rows.lock().unwrap();
        let current = rows.get(key);
        let cur_auth = current.and_then(|row| {
            row.get("last_authoritative_seq")
                .and_then(|value| value.as_i64())
        });
        let cur_mat = current.and_then(|row| {
            row.get("last_materialized_seq")
                .and_then(|value| value.as_i64())
        });
        if cur_auth != expected_last_authoritative_seq || cur_mat != expected_last_materialized_seq
        {
            return false;
        }
        rows.insert(
            key.to_string(),
            json!({
                "payload": payload,
                "last_authoritative_seq": last_authoritative_seq,
                "last_materialized_seq": last_materialized_seq,
            }),
        );
        true
    }
}

fn test_generation() -> ParseGeneration {
    ParseGeneration {
        generation_id: "gen:1".into(),
        workspace_id: "ws:1".into(),
        source_document_id: "doc:1".into(),
        source_revision_id: "rev:1".into(),
        source_digest: "digest:1".into(),
        revision_document_id: "doc:1".into(),
        parser_profile: "heuristic".into(),
        parser_version: "1".into(),
        llm_provider: None,
        llm_model: None,
        model_version: None,
        prompt_version: None,
        parent_generation_id: None,
        maintenance_run_id: None,
        status: ParseGenerationStatus::Seeded,
        created_at: "2026-01-01T00:00:00Z".into(),
    }
}

fn test_commit() -> ParseGenerationCommit {
    ParseGenerationCommit {
        commit_id: "commit:1".into(),
        generation_id: "gen:1".into(),
        workspace_id: "ws:1".into(),
        source_document_id: "doc:1".into(),
        source_revision_id: "rev:1".into(),
        member_ids: vec!["member:1".into()],
        timestamp: "2026-01-01T00:00:00Z".into(),
    }
}

fn test_member() -> ParseGenerationMember {
    ParseGenerationMember {
        member_id: "member:1".into(),
        generation_id: "gen:1".into(),
        workspace_id: "ws:1".into(),
        source_document_id: "doc:1".into(),
        source_revision_id: "rev:1".into(),
        revision_document_id: "doc:1".into(),
    }
}

#[test]
fn key_matches_python_prefix() {
    let store = FakeStore::new();
    let ss = ParseGenerationStore::new(Box::new(store), "ws:1");
    assert_eq!(ss.key("gen:1"), "parse_generation:gen:1");
}

#[test]
fn get_absent_when_no_row() {
    let store = FakeStore::new();
    let ss = ParseGenerationStore::new(Box::new(store), "ws:1");
    assert!(ss.get("gen:1").is_none());
}

#[test]
fn commit_first_write_returns_version_one() {
    let store = FakeStore::new();
    let ss = ParseGenerationStore::new(Box::new(store), "ws:1");
    let generation = test_generation();
    let commit = test_commit();
    let members = vec![test_member()];
    let version = ss.commit(&generation, &commit, &members, None).unwrap();
    assert_eq!(version, 1);
}

#[test]
fn commit_version_mismatch_conflicts() {
    let store = FakeStore::new();
    let ss = ParseGenerationStore::new(Box::new(store), "ws:1");
    let generation = test_generation();
    let commit = test_commit();
    let members = vec![test_member()];
    assert!(matches!(
        ss.commit(&generation, &commit, &members, Some(5)),
        Err(ParseGenerationStoreError::Conflict)
    ));
}

#[test]
fn commit_correct_version_advances() {
    let store = FakeStore::new();
    let ss = ParseGenerationStore::new(Box::new(store), "ws:1");
    let generation = test_generation();
    let commit = test_commit();
    let members = vec![test_member()];
    assert_eq!(ss.commit(&generation, &commit, &members, None).unwrap(), 1);
    let mut next_gen = generation.clone();
    next_gen.status = ParseGenerationStatus::Expanding;
    assert_eq!(ss.commit(&next_gen, &commit, &members, Some(1)).unwrap(), 2);
}

#[test]
fn commit_rejects_workspace_mismatch() {
    let store = FakeStore::new();
    let ss = ParseGenerationStore::new(Box::new(store), "ws:1");
    let mut other = test_generation();
    other.workspace_id = "ws:2".into();
    let commit = test_commit();
    let members = vec![test_member()];
    assert!(matches!(
        ss.commit(&other, &commit, &members, None),
        Err(ParseGenerationStoreError::Invalid(_))
    ));
}

#[test]
fn commit_rejects_unknown_member() {
    let store = FakeStore::new();
    let ss = ParseGenerationStore::new(Box::new(store), "ws:1");
    let generation = test_generation();
    let commit = ParseGenerationCommit {
        member_ids: vec!["member:9".into()],
        ..test_commit()
    };
    let members = vec![test_member()];
    assert!(matches!(
        ss.commit(&generation, &commit, &members, None),
        Err(ParseGenerationStoreError::Invalid(_))
    ));
}

#[test]
fn commit_rejects_member_outside_generation() {
    let store = FakeStore::new();
    let ss = ParseGenerationStore::new(Box::new(store), "ws:1");
    let generation = test_generation();
    let commit = test_commit();
    let mut bad_member = test_member();
    bad_member.source_document_id = "doc:2".into();
    assert!(matches!(
        ss.commit(&generation, &commit, &[bad_member], None),
        Err(ParseGenerationStoreError::Invalid(_))
    ));
}

#[test]
fn get_round_trip_matches_python() {
    let store = FakeStore::new();
    let ss = ParseGenerationStore::new(Box::new(store), "ws:1");
    let generation = test_generation();
    let commit = test_commit();
    let members = vec![test_member()];
    let version = ss.commit(&generation, &commit, &members, None).unwrap();
    assert_eq!(version, 1);

    let (got_gen, got_commits, got_members, seq) = ss.get("gen:1").unwrap();
    assert_eq!(got_gen.generation_id, "gen:1");
    assert_eq!(got_gen.workspace_id, "ws:1");
    assert_eq!(got_commits.len(), 1);
    assert_eq!(got_commits[0].commit_id, "commit:1");
    assert_eq!(got_members.len(), 1);
    assert_eq!(got_members[0].member_id, "member:1");
    assert_eq!(seq, 1);
}

#[test]
fn status_transition_allows_monotonic_progress() {
    let current = ParseGeneration {
        status: ParseGenerationStatus::Seeded,
        ..test_generation()
    };
    let next = ParseGeneration {
        status: ParseGenerationStatus::Expanding,
        ..test_generation()
    };
    assert!(ParseGenerationStore::_validate_status_transition(&current, &next).is_ok());
}

#[test]
fn status_transition_rejects_regression() {
    let current = ParseGeneration {
        status: ParseGenerationStatus::Stable,
        ..test_generation()
    };
    let next = ParseGeneration {
        status: ParseGenerationStatus::Seeded,
        ..test_generation()
    };
    assert!(matches!(
        ParseGenerationStore::_validate_status_transition(&current, &next),
        Err(ParseGenerationStoreError::Conflict)
    ));
}

#[test]
fn status_transition_allows_failed_from_any() {
    let current = ParseGeneration {
        status: ParseGenerationStatus::Stable,
        ..test_generation()
    };
    let next = ParseGeneration {
        status: ParseGenerationStatus::Failed,
        ..test_generation()
    };
    assert!(ParseGenerationStore::_validate_status_transition(&current, &next).is_ok());
}
