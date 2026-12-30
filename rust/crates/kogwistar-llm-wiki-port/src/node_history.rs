//! Read-only node history and knowledge-diff contracts.
//! Mirrors the Python agent node_history_tools module.

use serde_json::{json, Map, Value};
use thiserror::Error;

#[derive(Debug, Error, Eq, PartialEq)]
pub enum HistoryValueError {
    #[error("as_of must be an epoch-ms integer or ISO-8601 timestamp")]
    InvalidTimestamp,
}

fn as_epoch_ms(value: &Value) -> Result<Option<i64>, HistoryValueError> {
    match value {
        Value::Null => Ok(None),
        Value::Number(number) => number
            .as_i64()
            .map(Some)
            .ok_or(HistoryValueError::InvalidTimestamp),
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            if trimmed.chars().all(|character| character.is_ascii_digit()) {
                return trimmed
                    .parse::<i64>()
                    .map(Some)
                    .map_err(|_| HistoryValueError::InvalidTimestamp);
            }
            parse_iso8601_ms(trimmed)
        }
        _ => Err(HistoryValueError::InvalidTimestamp),
    }
}

fn parse_iso8601_ms(text: &str) -> Result<Option<i64>, HistoryValueError> {
    let timestamp = text.strip_suffix('Z').unwrap_or(text);
    let bytes = timestamp.as_bytes();
    if bytes.len() < 19 || bytes[4] != b'-' || bytes[7] != b'-' || bytes[10] != b'T' {
        return Err(HistoryValueError::InvalidTimestamp);
    }
    let unsigned = |start: usize, end: usize| -> Option<i64> {
        timestamp
            .get(start..end)
            .and_then(|part| part.parse::<i64>().ok())
    };
    let year = unsigned(0, 4).ok_or(HistoryValueError::InvalidTimestamp)?;
    let month = unsigned(5, 7).ok_or(HistoryValueError::InvalidTimestamp)?;
    let day = unsigned(8, 10).ok_or(HistoryValueError::InvalidTimestamp)?;
    let hour = unsigned(11, 13).ok_or(HistoryValueError::InvalidTimestamp)?;
    let minute = unsigned(14, 16).ok_or(HistoryValueError::InvalidTimestamp)?;
    let second = unsigned(17, 19).ok_or(HistoryValueError::InvalidTimestamp)?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return Err(HistoryValueError::InvalidTimestamp);
    }
    // Civil-date to day number, proleptic Gregorian, UTC.
    let year_i = year - if month <= 2 { 1 } else { 0 };
    let era = if year_i >= 0 { year_i } else { year_i - 399 } / 400;
    let year_of_era = year_i - era * 400;
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    let epoch_ms = days * 86_400_000 + hour * 3_600_000 + minute * 60_000 + second * 1_000;
    Ok(Some(epoch_ms))
}

/// Mirror Python .
pub fn parse_as_of_ms(value: Option<&Value>) -> Result<Option<i64>, HistoryValueError> {
    match value {
        Some(value) => as_epoch_ms(value),
        None => Ok(None),
    }
}

fn is_in_range(created_at_ms: i64, from_ms: Option<i64>, until_ms: Option<i64>) -> bool {
    from_ms.is_none_or(|from| created_at_ms >= from)
        && until_ms.is_none_or(|until| created_at_ms <= until)
}

/// Mirror Python .
pub fn build_node_history_payload(
    node_id: &str,
    events: &[Value],
    as_of_ms: Option<i64>,
    current: Option<&Value>,
) -> Value {
    let mut versions = Vec::new();
    for event in events {
        if event.get("entity_id").and_then(Value::as_str) != Some(node_id) {
            continue;
        }
        let created_at_ms = event
            .get("created_at_ms")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if as_of_ms.is_some_and(|as_of| created_at_ms > as_of) {
            continue;
        }
        let payload = event.get("payload").and_then(Value::as_object);
        let lifecycle_patch = payload
            .and_then(|payload| payload.get("lifecycle_patch"))
            .and_then(Value::as_object);
        versions.push(json!({
            "op": event.get("op").and_then(Value::as_str).unwrap_or_default(),
            "created_at_ms": created_at_ms,
            "reason": payload.and_then(|payload| payload.get("reason")).unwrap_or(&Value::Null),
            "deleted_by": payload.and_then(|payload| payload.get("deleted_by")).unwrap_or(&Value::Null),
            "redirect_to_id": lifecycle_patch.and_then(|patch| patch.get("redirect_to_id")).unwrap_or(&Value::Null),
        }));
    }
    let redirect_chain: Vec<_> = versions
        .iter()
        .filter_map(|version| version.get("redirect_to_id"))
        .filter(|value| !value.is_null())
        .cloned()
        .collect();
    let tombstoned = versions.iter().any(|version| {
        matches!(
            version.get("op").and_then(Value::as_str),
            Some("REPLACE") | Some("TOMBSTONE")
        )
    });
    json!({
        "node_id": node_id,
        "versions": versions,
        "redirect_chain": redirect_chain,
        "tombstoned": tombstoned,
        "current": current.cloned().unwrap_or_else(|| json!({"id": node_id})),
        "as_of_ms": as_of_ms,
    })
}

/// Mirror Python .
pub fn build_knowledge_diff_payload(
    events: &[Value],
    since_ms: Option<i64>,
    until_ms: Option<i64>,
) -> Value {
    let mut counts = Map::new();
    let mut added = Vec::new();
    let mut superseded = Vec::new();
    let mut tombstoned = Vec::new();
    for event in events {
        let created_at_ms = event
            .get("created_at_ms")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if !is_in_range(created_at_ms, since_ms, until_ms) {
            continue;
        }
        let op = event.get("op").and_then(Value::as_str).unwrap_or_default();
        let item = json!({
            "entity_id": event.get("entity_id").unwrap_or(&Value::Null),
            "namespace": event.get("namespace").unwrap_or(&Value::Null),
            "created_at_ms": created_at_ms,
        });
        match op {
            "ADD" => added.push(item),
            "REPLACE" => superseded.push(item),
            "TOMBSTONE" => tombstoned.push(item),
            _ => {}
        }
    }
    counts.insert("added".to_owned(), json!(added.len()));
    counts.insert("superseded".to_owned(), json!(superseded.len()));
    counts.insert("tombstoned".to_owned(), json!(tombstoned.len()));
    json!({
        "counts": counts,
        "added": added,
        "superseded": superseded,
        "tombstoned": tombstoned,
        "since_ms": since_ms,
        "until_ms": until_ms,
    })
}
