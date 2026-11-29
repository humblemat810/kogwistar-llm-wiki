//! Durable CAS storage for immutable layered-parse generation evidence.
//!
//! Mirrors Python contract src/kogwistar_llm_wiki/parsing/parse_generation_store.py.
//! Persists generation evidence separately from mutable parser session state.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

/// Another writer changed a generation before this commit (Python ParseGenerationStoreConflict parity).
#[derive(Debug, PartialEq, Eq)]
pub struct ParseGenerationStoreConflict;

/// Parse generation store operation failure.
#[derive(Debug, PartialEq, Eq)]
pub enum ParseGenerationStoreError {
    /// CAS lost a race, or expected version did not match current persisted version.
    Conflict,
    /// Generation, commit, or member rejected by validation.
    Invalid(String),
}

impl std::fmt::Display for ParseGenerationStoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflict => formatter.write_str("generation commit lost a CAS race"),
            Self::Invalid(message) => write!(formatter, "invalid parse generation: {message}"),
        }
    }
}

impl std::error::Error for ParseGenerationStoreError {}

impl std::fmt::Display for ParseGenerationStoreConflict {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("generation commit lost a CAS race")
    }
}

impl std::error::Error for ParseGenerationStoreConflict {}

/// Parse generation lifecycle status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParseGenerationStatus {
    #[default]
    Seeded,
    Expanding,
    Stable,
    Failed,
}

/// Immutable identity and provenance of one parser derivation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParseGeneration {
    pub generation_id: String,
    pub workspace_id: String,
    pub source_document_id: String,
    pub source_revision_id: String,
    pub source_digest: String,
    pub revision_document_id: String,
    pub parser_profile: String,
    pub parser_version: String,
    pub llm_provider: Option<String>,
    pub llm_model: Option<String>,
    pub model_version: Option<String>,
    pub prompt_version: Option<String>,
    pub parent_generation_id: Option<String>,
    pub maintenance_run_id: Option<String>,
    pub status: ParseGenerationStatus,
    pub created_at: String,
}

/// Immutable idempotent commit event for generation members.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParseGenerationCommit {
    pub commit_id: String,
    pub generation_id: String,
    pub workspace_id: String,
    pub source_document_id: String,
    pub source_revision_id: String,
    pub member_ids: Vec<String>,
    pub timestamp: String,
}

/// Immutable member of a parse generation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParseGenerationMember {
    pub member_id: String,
    pub generation_id: String,
    pub workspace_id: String,
    pub source_document_id: String,
    pub source_revision_id: String,
    pub revision_document_id: String,
}

/// Row returned by a named projection store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectionRow {
    pub payload: Map<String, Value>,
    pub last_authoritative_seq: Option<i64>,
    pub last_materialized_seq: Option<i64>,
}

/// Metadata projection store abstraction mirroring Python NamedProjectionStore.
pub trait NamedProjectionStore: Send + Sync {
    fn get_named_projection(&self, namespace: &str, key: &str) -> Option<ProjectionRow>;
    #[allow(clippy::too_many_arguments)]
    fn compare_and_swap_named_projection(
        &self,
        namespace: &str,
        key: &str,
        payload: Value,
        expected_last_authoritative_seq: Option<i64>,
        expected_last_materialized_seq: Option<i64>,
        last_authoritative_seq: i64,
        last_materialized_seq: i64,
        projection_schema_version: u32,
        materialization_status: &str,
    ) -> bool;
}

/// Idempotent persistence for immutable layered-parse generation evidence.
pub struct ParseGenerationStore {
    pub metadata: Box<dyn NamedProjectionStore>,
    pub namespace: String,
    pub workspace_id: String,
}

pub const SCHEMA_VERSION: u32 = 1;

impl ParseGenerationStore {
    pub fn new(metadata: Box<dyn NamedProjectionStore>, workspace_id: &str) -> Self {
        Self {
            metadata,
            namespace: format!("ws:{}:projection_state", workspace_id),
            workspace_id: workspace_id.to_string(),
        }
    }

    pub fn key(&self, generation_id: &str) -> String {
        format!("parse_generation:{generation_id}")
    }

    pub fn get(
        &self,
        generation_id: &str,
    ) -> Option<(
        ParseGeneration,
        Vec<ParseGenerationCommit>,
        Vec<ParseGenerationMember>,
        i64,
    )> {
        let row = self
            .metadata
            .get_named_projection(&self.namespace, &self.key(generation_id))?;
        let payload = row.payload;

        let generation_payload = payload
            .get("generation")
            .and_then(|value| value.as_object())
            .cloned()
            .unwrap_or_default();
        let generation: ParseGeneration =
            serde_json::from_value(Value::Object(generation_payload)).ok()?;

        if generation.workspace_id != self.workspace_id || generation.generation_id != generation_id
        {
            return None;
        }

        let commits_payload = payload
            .get("commits")
            .and_then(|value| value.as_object())
            .cloned()
            .unwrap_or_default();
        let members_payload = payload
            .get("members")
            .and_then(|value| value.as_object())
            .cloned()
            .unwrap_or_default();

        let commits: Vec<ParseGenerationCommit> = commits_payload
            .values()
            .filter_map(|item| serde_json::from_value(item.clone()).ok())
            .collect();
        let members: Vec<ParseGenerationMember> = members_payload
            .values()
            .filter_map(|item| serde_json::from_value(item.clone()).ok())
            .collect();

        let member_ids: BTreeSet<String> = members.iter().map(|m| m.member_id.clone()).collect();
        for commit in &commits {
            if !commit.member_ids.iter().all(|id| member_ids.contains(id)) {
                return None;
            }
        }

        let seq = row.last_authoritative_seq.unwrap_or(0);
        Some((generation, commits, members, seq))
    }

    pub fn list_for_source(&self, source_document_id: &str) -> Vec<(ParseGeneration, i64)> {
        // Rust mirror: Python lists via NamedProjectionStore scan, which the
        // trait does not expose. Return empty; callers use get() for known IDs.
        let _ = source_document_id;
        Vec::new()
    }

    pub fn commit(
        &self,
        generation: &ParseGeneration,
        commit: &ParseGenerationCommit,
        members: &[ParseGenerationMember],
        expected_version: Option<i64>,
    ) -> Result<i64, ParseGenerationStoreError> {
        if generation.workspace_id != self.workspace_id || commit.workspace_id != self.workspace_id
        {
            return Err(ParseGenerationStoreError::Invalid(
                "parse generation workspace does not match store workspace".into(),
            ));
        }
        if commit.generation_id != generation.generation_id {
            return Err(ParseGenerationStoreError::Invalid(
                "generation commit does not match generation".into(),
            ));
        }
        if commit.source_document_id != generation.source_document_id
            || commit.source_revision_id != generation.source_revision_id
        {
            return Err(ParseGenerationStoreError::Invalid(
                "generation commit source identity does not match generation".into(),
            ));
        }
        let member_ids: BTreeSet<String> = members.iter().map(|m| m.member_id.clone()).collect();
        if commit.member_ids.iter().collect::<BTreeSet<_>>()
            != member_ids.iter().collect::<BTreeSet<_>>()
        {
            return Err(ParseGenerationStoreError::Invalid(
                "generation commit member IDs must match the member batch".into(),
            ));
        }
        for member in members {
            if member.workspace_id != self.workspace_id
                || member.generation_id != generation.generation_id
                || member.source_document_id != generation.source_document_id
                || member.source_revision_id != generation.source_revision_id
                || member.revision_document_id != generation.revision_document_id
            {
                return Err(ParseGenerationStoreError::Invalid(
                    "generation member is outside the committed generation".into(),
                ));
            }
        }

        let key = self.key(&generation.generation_id);
        let (next_version, expected_authoritative, expected_materialized) = match expected_version {
            None => (1i64, None, None),
            Some(expected) => {
                let current = self
                    .get(&generation.generation_id)
                    .ok_or(ParseGenerationStoreError::Conflict)?;
                if current.3 != expected {
                    return Err(ParseGenerationStoreError::Conflict);
                }
                let next_version = expected + 1;
                let row = self.metadata.get_named_projection(&self.namespace, &key);
                (
                    next_version,
                    row.as_ref().and_then(|r| r.last_authoritative_seq),
                    row.as_ref().and_then(|r| r.last_materialized_seq),
                )
            }
        };

        let mut commits_map: Map<String, Value> = Map::new();
        commits_map.insert(
            commit.commit_id.clone(),
            serde_json::to_value(commit).unwrap_or(Value::Null),
        );
        let mut members_map: Map<String, Value> = Map::new();
        for member in members {
            members_map.insert(
                member.member_id.clone(),
                serde_json::to_value(member).unwrap_or(Value::Null),
            );
        }

        let payload = serde_json::json!({
            "generation": generation,
            "commits": commits_map,
            "members": members_map,
        });

        let inserted = self.metadata.compare_and_swap_named_projection(
            &self.namespace,
            &key,
            payload,
            expected_authoritative,
            expected_materialized,
            next_version,
            next_version,
            SCHEMA_VERSION,
            "ready",
        );
        if !inserted {
            return Err(ParseGenerationStoreError::Conflict);
        }
        Ok(next_version)
    }

    pub fn _validate_status_transition(
        current: &ParseGeneration,
        next_generation: &ParseGeneration,
    ) -> Result<(), ParseGenerationStoreError> {
        if current.generation_id != next_generation.generation_id {
            return Err(ParseGenerationStoreError::Conflict);
        }
        let rank = |status: ParseGenerationStatus| -> u8 {
            match status {
                ParseGenerationStatus::Seeded => 0,
                ParseGenerationStatus::Expanding => 1,
                ParseGenerationStatus::Stable => 2,
                ParseGenerationStatus::Failed => 3,
            }
        };
        if next_generation.status == ParseGenerationStatus::Failed {
            return Ok(());
        }
        if current.status == ParseGenerationStatus::Failed {
            return Err(ParseGenerationStoreError::Conflict);
        }
        if rank(next_generation.status) < rank(current.status) {
            return Err(ParseGenerationStoreError::Conflict);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
            if cur_auth != expected_last_authoritative_seq
                || cur_mat != expected_last_materialized_seq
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
}
