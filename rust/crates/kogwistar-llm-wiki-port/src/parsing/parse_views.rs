//! Parse views layer: session state, frontier items, and member lineage validation.
//!
//! Builds on `super` (`parsing.rs`) which already owns `SourceRegion` and
//! `ParseTarget` with their validation. Mirrors the remaining contract surface
//! of `src/kogwistar_llm_wiki/parsing/parse_views.py`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use super::SourceRegion;

/// Generation lifecycle status (Python `ParseGenerationStatus`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParseGenerationStatus {
    #[default]
    Seeded,
    Expanding,
    Stable,
    Failed,
}

/// Parser session phase (Python `ParseSessionPhase`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParseSessionPhase {
    #[default]
    ParseSeeded,
    ParseExpanding,
    ParsedGraphPersisted,
    ReviewRequired,
    Failed,
}

/// Frontier status (Python `ParseFrontierStatus`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParseFrontierStatus {
    #[default]
    Pending,
    Claimed,
    Complete,
    Failed,
}

/// View activation status (Python `ParseViewStatus`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParseViewStatus {
    #[default]
    Active,
    Superseded,
}

/// Immutable evidence member; semantic IDs remain references, not versions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParseGenerationMember {
    pub member_id: String,
    pub generation_id: String,
    pub workspace_id: String,
    pub source_document_id: String,
    pub source_revision_id: String,
    pub revision_document_id: String,
    pub region: SourceRegion,
    pub semantic_id: Option<String>,
    pub semantic_fingerprint: Option<String>,
    pub parent_member_id: Option<String>,
    #[serde(default = "default_zero_usize")]
    pub depth: usize,
    #[serde(default)]
    pub payload: BTreeMap<String, serde_json::Value>,
}

/// Durable bounded work item; status changes are session state, not evidence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParseFrontierItem {
    pub frontier_id: String,
    pub session_id: String,
    pub generation_id: String,
    pub workspace_id: String,
    pub source_document_id: String,
    pub source_revision_id: String,
    pub revision_document_id: String,
    pub parent_member_id: Option<String>,
    pub region: SourceRegion,
    #[serde(default = "default_zero_usize")]
    pub depth: usize,
    #[serde(default = "default_zero_usize")]
    pub ordinal: usize,
    #[serde(default)]
    pub status: ParseFrontierStatus,
    #[serde(default = "default_zero_usize")]
    pub attempt: usize,
    pub last_error: Option<String>,
}

/// Restartable parser session state owned by LLM-Wiki.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParseSessionState {
    pub session_id: String,
    pub workspace_id: String,
    pub source_document_id: String,
    pub source_revision_id: String,
    pub source_digest: String,
    pub revision_document_id: String,
    pub generation_id: String,
    #[serde(default)]
    pub phase: ParseSessionPhase,
    pub frontier_ids: Vec<String>,
    pub consumed_frontier_ids: Vec<String>,
    #[serde(default = "default_zero_usize")]
    pub max_depth: usize,
    #[serde(default = "default_one_usize")]
    pub max_frontier_items: usize,
    #[serde(default = "default_max_parser_calls")]
    pub max_parser_calls: usize,
    #[serde(default = "default_max_region_chars")]
    pub max_region_chars: usize,
    #[serde(default = "default_zero_usize")]
    pub parser_calls: usize,
    pub token_budget: Option<usize>,
    pub wall_time_seconds: Option<f64>,
    pub last_progress_at: String,
    pub failure_reason: Option<String>,
    #[serde(default)]
    pub parser_state: BTreeMap<String, serde_json::Value>,
}

fn default_zero_usize() -> usize {
    0
}
fn default_one_usize() -> usize {
    1
}
fn default_max_parser_calls() -> usize {
    1000
}
fn default_max_region_chars() -> usize {
    16_384
}

/// Validation error for durable member lineage before a view may expose it.
#[derive(Debug, PartialEq, Eq)]
pub enum ParseViewsValidationError {
    UnknownParentMember { member_id: String },
    ParentOutsideLineage { member_id: String },
    RegionOutsideParent { member_id: String },
    DisagreesWithStructuralParent { member_id: String, expected: String },
}

impl std::fmt::Display for ParseViewsValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownParentMember { member_id } => {
                write!(
                    f,
                    "parse generation member references an unknown parent member: {member_id}"
                )
            }
            Self::ParentOutsideLineage { member_id } => {
                write!(
                    f,
                    "parse generation member parent is outside the immutable lineage: {member_id}"
                )
            }
            Self::RegionOutsideParent { member_id } => {
                write!(
                    f,
                    "parse generation member region is outside its parent region: {member_id}"
                )
            }
            Self::DisagreesWithStructuralParent {
                member_id,
                expected,
            } => {
                write!(
                    f,
                    "parse generation member disagrees with the source structural parent: {member_id} expected {expected}"
                )
            }
        }
    }
}

impl std::error::Error for ParseViewsValidationError {}

/// Validate durable member lineage before a view can expose it.
///
/// Parent links are evidence metadata, not a replacement graph relation.  A
/// child must remain in the same immutable generation and revision, and its
/// region must be contained by its parent.  Callers may additionally provide
/// source-graph parent assertions; those are checked when available and are
/// never inferred from insertion order.
pub fn validate_generation_member_ancestry(
    members: &[ParseGenerationMember],
    structural_parent_ids: Option<&BTreeMap<String, String>>,
) -> Result<(), ParseViewsValidationError> {
    let by_id: BTreeMap<&str, &ParseGenerationMember> =
        members.iter().map(|m| (m.member_id.as_str(), m)).collect();
    let default_parents = BTreeMap::new();
    let expected_parents = structural_parent_ids.unwrap_or(&default_parents);
    for member in members {
        let Some(parent_id) = &member.parent_member_id else {
            continue;
        };
        let parent = match by_id.get(parent_id.as_str()) {
            Some(p) => p,
            None => {
                return Err(ParseViewsValidationError::UnknownParentMember {
                    member_id: member.member_id.clone(),
                })
            }
        };
        if parent.generation_id != member.generation_id
            || parent.workspace_id != member.workspace_id
            || parent.source_document_id != member.source_document_id
            || parent.source_revision_id != member.source_revision_id
            || parent.revision_document_id != member.revision_document_id
        {
            return Err(ParseViewsValidationError::ParentOutsideLineage {
                member_id: member.member_id.clone(),
            });
        }
        if parent.region.start_char > member.region.start_char
            || parent.region.end_char < member.region.end_char
        {
            return Err(ParseViewsValidationError::RegionOutsideParent {
                member_id: member.member_id.clone(),
            });
        }
        if let Some(expected) = expected_parents.get(member.member_id.as_str()) {
            if expected != parent_id {
                return Err(ParseViewsValidationError::DisagreesWithStructuralParent {
                    member_id: member.member_id.clone(),
                    expected: expected.clone(),
                });
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(start: u64, end: u64) -> SourceRegion {
        SourceRegion {
            source_document_id: "doc:1".into(),
            start_char: start,
            end_char: end,
        }
    }

    fn member(
        member_id: &str,
        parent: Option<&str>,
        start: u64,
        end: u64,
    ) -> ParseGenerationMember {
        ParseGenerationMember {
            member_id: member_id.into(),
            generation_id: "gen:1".into(),
            workspace_id: "ws:1".into(),
            source_document_id: "doc:1".into(),
            source_revision_id: "rev:1".into(),
            revision_document_id: "doc:1".into(),
            region: region(start, end),
            semantic_id: None,
            semantic_fingerprint: None,
            parent_member_id: parent.map(|s| s.into()),
            depth: 0,
            payload: BTreeMap::new(),
        }
    }

    #[test]
    fn ancestry_valid_lineage_passes() {
        let parent = member("parent", None, 0, 100);
        let child = member("child", Some("parent"), 10, 90);
        assert!(validate_generation_member_ancestry(&[parent, child], None).is_ok());
    }

    #[test]
    fn ancestry_rejects_unknown_parent() {
        let child = member("child", Some("missing"), 10, 90);
        assert!(matches!(
            validate_generation_member_ancestry(&[child], None),
            Err(ParseViewsValidationError::UnknownParentMember { .. })
        ));
    }

    #[test]
    fn ancestry_rejects_parent_outside_lineage() {
        let parent = member("parent", None, 0, 100);
        let mut child = member("child", Some("parent"), 10, 90);
        child.revision_document_id = "doc:2".into();
        assert!(matches!(
            validate_generation_member_ancestry(&[parent, child], None),
            Err(ParseViewsValidationError::ParentOutsideLineage { .. })
        ));
    }

    #[test]
    fn ancestry_rejects_region_outside_parent() {
        let parent = member("parent", None, 0, 100);
        let child = member("child", Some("parent"), 5, 200);
        assert!(matches!(
            validate_generation_member_ancestry(&[parent, child], None),
            Err(ParseViewsValidationError::RegionOutsideParent { .. })
        ));
    }

    #[test]
    fn ancestry_rejects_structural_parent_disagreement() {
        let parent = member("parent", None, 0, 100);
        let child = member("child", Some("parent"), 10, 90);
        let mut structural = BTreeMap::new();
        structural.insert("child".into(), "other".into());
        assert!(matches!(
            validate_generation_member_ancestry(&[parent, child], Some(&structural)),
            Err(ParseViewsValidationError::DisagreesWithStructuralParent { .. })
        ));
    }

    #[test]
    fn session_state_defaults_match_python() {
        let state = ParseSessionState {
            session_id: "sess:1".into(),
            workspace_id: "ws:1".into(),
            source_document_id: "doc:1".into(),
            source_revision_id: "rev:1".into(),
            source_digest: "digest:1".into(),
            revision_document_id: "doc:1".into(),
            generation_id: "gen:1".into(),
            phase: Default::default(),
            frontier_ids: vec![],
            consumed_frontier_ids: vec![],
            max_depth: 0,
            max_frontier_items: 1,
            max_parser_calls: 1000,
            max_region_chars: 16_384,
            parser_calls: 0,
            token_budget: None,
            wall_time_seconds: None,
            last_progress_at: "2026-01-01T00:00:00Z".into(),
            failure_reason: None,
            parser_state: BTreeMap::new(),
        };
        assert_eq!(state.max_frontier_items, 1);
        assert_eq!(state.max_parser_calls, 1000);
        assert_eq!(state.max_region_chars, 16_384);
        assert!(matches!(state.phase, ParseSessionPhase::ParseSeeded));
    }

    #[test]
    fn all_status_enums_round_trip_json() {
        for status in [
            ParseGenerationStatus::Seeded,
            ParseGenerationStatus::Expanding,
            ParseGenerationStatus::Stable,
            ParseGenerationStatus::Failed,
        ] {
            let back: ParseGenerationStatus =
                serde_json::from_str(&serde_json::to_string(&status).unwrap()).unwrap();
            assert_eq!(status, back);
        }
        for status in [ParseSessionPhase::ParseSeeded, ParseSessionPhase::Failed] {
            let back: ParseSessionPhase =
                serde_json::from_str(&serde_json::to_string(&status).unwrap()).unwrap();
            assert_eq!(status, back);
        }
        for status in [ParseViewStatus::Active, ParseViewStatus::Superseded] {
            let back: ParseViewStatus =
                serde_json::from_str(&serde_json::to_string(&status).unwrap()).unwrap();
            assert_eq!(status, back);
        }
    }
}
