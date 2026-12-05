//! Frozen acceptance batch for the OTLP HTTP exporter.
//!
//! The exporter owns the queue, the flush and the payload encoding. Only the
//! transport is injected, so the browser and the native path ship the same
//! spans.

use std::sync::{Arc, Mutex};

use kogwistar_llm_wiki_observability::{
    OtlpExporterConfig, OtlpHttpExporter, OtlpHttpFormat, OtlpTransport, OtlpTransportError,
};
use serde_json::{json, Value};

type RecordedCalls = Vec<(Vec<u8>, String, bool)>;

#[derive(Clone, Default)]
struct RecordingTransport {
    sent: Arc<Mutex<RecordedCalls>>,
    fail: Arc<Mutex<bool>>,
}

impl RecordingTransport {
    fn calls(&self) -> RecordedCalls {
        self.sent.lock().expect("lock").clone()
    }

    fn set_failure(&self, fail: bool) {
        *self.fail.lock().expect("lock") = fail;
    }
}

impl OtlpTransport for RecordingTransport {
    async fn send(
        &self,
        payload: &[u8],
        content_type: &str,
        keepalive: bool,
    ) -> Result<(), OtlpTransportError> {
        if *self.fail.lock().expect("lock") {
            return Err(OtlpTransportError {
                reason: "collector unavailable".to_owned(),
            });
        }
        self.sent.lock().expect("lock").push((
            payload.to_vec(),
            content_type.to_owned(),
            keepalive,
        ));
        Ok(())
    }
}

fn config(max_queue: usize) -> OtlpExporterConfig {
    OtlpExporterConfig {
        endpoint: "http://collector/v1/traces".to_owned(),
        service_name: "kogwistar-llm-wiki".to_owned(),
        headers: Default::default(),
        flush_interval_ms: 5_000,
        max_queue,
        format: OtlpHttpFormat::Json,
    }
}

fn span(name: &str) -> Value {
    json!({
        "name": name,
        "trace_id": "4bf92f3577b34da6a3ce929d0e0e4736",
        "span_id": "00f067aa0ba902b7",
        "attributes": {"llm_wiki.workspace_id": "ws", "llm_wiki.attempts": 1},
    })
}

#[test]
fn the_default_configuration_is_bounded() {
    let defaults = OtlpExporterConfig::default();
    assert_eq!(defaults.max_queue, 256);
    assert_eq!(defaults.flush_interval_ms, 5_000);
    assert_eq!(defaults.format.content_type(), "application/json");
}

#[test]
fn queued_spans_are_flushed_as_one_otlp_request() {
    let transport = RecordingTransport::default();
    let mut exporter = OtlpHttpExporter::new(config(16), transport.clone());
    exporter.enqueue_span(&span("first"));
    exporter.enqueue_span(&span("second"));
    assert_eq!(exporter.queued(), 2);

    let delivered = futures_executor_block_on(exporter.flush());
    assert_eq!(delivered.expect("flush"), 2);
    assert_eq!(exporter.queued(), 0);
    assert_eq!(exporter.delivered_spans(), 2);

    let calls = transport.calls();
    assert_eq!(calls.len(), 1);
    let body: Value = serde_json::from_slice(&calls[0].0).expect("json body");
    let spans = &body["resourceSpans"][0]["scopeSpans"][0]["spans"];
    assert_eq!(spans.as_array().expect("spans").len(), 2);
    assert_eq!(spans[0]["name"], "first");
    assert_eq!(spans[0]["traceId"], "4bf92f3577b34da6a3ce929d0e0e4736");
    assert_eq!(spans[0]["spanId"], "00f067aa0ba902b7");
    let attributes = spans[0]["attributes"].as_array().expect("attributes");
    assert!(attributes
        .iter()
        .any(|entry| entry["key"] == "llm_wiki.workspace_id"
            && entry["value"]["stringValue"] == "ws"));
}

#[test]
fn the_service_name_reaches_the_resource_attributes() {
    let transport = RecordingTransport::default();
    let mut exporter = OtlpHttpExporter::new(config(16), transport.clone());
    exporter.enqueue_span(&span("first"));
    futures_executor_block_on(exporter.flush()).expect("flush");

    let body: Value = serde_json::from_slice(&transport.calls()[0].0).expect("json body");
    let resource = &body["resourceSpans"][0]["resource"]["attributes"];
    assert!(resource
        .as_array()
        .expect("attributes")
        .iter()
        .any(|entry| entry["key"] == "service.name"
            && entry["value"]["stringValue"] == "kogwistar-llm-wiki"));
}

#[test]
fn the_queue_is_bounded_and_counts_the_dropped_spans() {
    let transport = RecordingTransport::default();
    let mut exporter = OtlpHttpExporter::new(config(2), transport);
    exporter.enqueue_span(&span("first"));
    exporter.enqueue_span(&span("second"));
    exporter.enqueue_span(&span("third"));
    assert_eq!(exporter.queued(), 2);
    assert_eq!(exporter.dropped_spans(), 1);
}

#[test]
fn a_failed_export_keeps_the_spans_queued() {
    let transport = RecordingTransport::default();
    transport.set_failure(true);
    let mut exporter = OtlpHttpExporter::new(config(16), transport.clone());
    exporter.enqueue_span(&span("first"));
    let error = futures_executor_block_on(exporter.flush()).expect_err("flush fails");
    assert_eq!(error.reason, "collector unavailable");
    assert_eq!(exporter.queued(), 1);
    assert_eq!(exporter.delivered_spans(), 0);
}

#[test]
fn flushing_an_empty_queue_sends_nothing() {
    let transport = RecordingTransport::default();
    let mut exporter = OtlpHttpExporter::new(config(16), transport.clone());
    assert_eq!(
        futures_executor_block_on(exporter.flush()).expect("flush"),
        0
    );
    assert!(transport.calls().is_empty());
}

#[test]
fn the_request_uses_the_keepalive_flag() {
    let transport = RecordingTransport::default();
    let mut exporter = OtlpHttpExporter::new(config(16), transport.clone());
    exporter.enqueue_span(&span("first"));
    futures_executor_block_on(exporter.flush()).expect("flush");
    assert!(transport.calls()[0].2);
    assert_eq!(transport.calls()[0].1, "application/json");
}

/// Run one future to completion without pulling in an async runtime.
fn futures_executor_block_on<F: std::future::Future>(future: F) -> F::Output {
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

    fn noop(_: *const ()) {}
    fn clone(_: *const ()) -> RawWaker {
        RawWaker::new(std::ptr::null(), &VTABLE)
    }
    static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);

    let waker = unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) };
    let mut context = Context::from_waker(&waker);
    let mut future = Box::pin(future);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(value) => return value,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}
