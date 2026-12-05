//! Frozen acceptance batch for the span creation seam.

use std::collections::BTreeMap;

use kogwistar_llm_wiki_observability::{event_span_payload, RecordingTracer, Tracer};
use serde_json::json;

#[test]
fn the_recording_tracer_records_the_span_and_its_attributes() {
    let tracer = RecordingTracer::new("kogwistar-llm-wiki");
    let mut attributes = BTreeMap::new();
    attributes.insert("llm_wiki.workspace_id".to_owned(), "ws".to_owned());

    let span = tracer.start_span("query", &attributes);
    span.set_status("ok");
    span.end();

    assert_eq!(tracer.service_name(), "kogwistar-llm-wiki");
    assert_eq!(tracer.spans(), vec!["query".to_owned()]);
    assert_eq!(
        tracer
            .attributes()
            .get("llm_wiki.workspace_id")
            .map(String::as_str),
        Some("ws")
    );
}

#[test]
fn an_event_becomes_a_span_payload_with_flattened_attributes() {
    let payload = event_span_payload(
        "llm_wiki.ingest",
        &json!({"event": "ingest", "workspace_id": "ws", "ignored": [1]}),
    );
    assert_eq!(payload["name"], "llm_wiki.ingest");
    assert_eq!(
        payload["attributes"]["llm_wiki.event"].as_str(),
        Some("ingest")
    );
    assert!(payload["attributes"].get("llm_wiki.ignored").is_none());
}
