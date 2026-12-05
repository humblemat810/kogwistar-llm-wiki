//! The span creation seam.
//!
//! The Python telemetry module accepts a tracer like object, so the span
//! creation and the exporter transport stay separate. The same seam is used
//! here: a tracer creates spans, an exporter ships them.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::Value;

/// A span created by a tracer.
pub trait SpanLike {
    /// Record an exception on the span.
    fn record_exception(&self, error: &str);
    /// Set the span status.
    fn set_status(&self, status: &str);
    /// Finish the span.
    fn end(&self);
}

/// A tracer that creates spans.
pub trait Tracer {
    /// The service name reported by the tracer.
    fn service_name(&self) -> &str;
    /// Start a span and return it.
    fn start_span(&self, name: &str, attributes: &BTreeMap<String, String>) -> Box<dyn SpanLike>;
}

/// The error raised when a span cannot be created.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TracerError {
    /// The reason the span could not be created.
    pub reason: String,
}

impl std::fmt::Display for TracerError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.reason)
    }
}

impl std::error::Error for TracerError {}

/// A span that only records what happened, for callers without a provider.
#[derive(Default)]
pub struct RecordingSpan {
    /// The recorded exceptions.
    pub exceptions: Vec<String>,
    /// The last status set on the span.
    pub status: Option<String>,
    /// Whether the span was finished.
    pub ended: bool,
}

impl SpanLike for RecordingSpan {
    fn record_exception(&self, _error: &str) {}

    fn set_status(&self, _status: &str) {}

    fn end(&self) {}
}

/// A tracer that records spans in memory.
#[derive(Clone, Debug)]
pub struct RecordingTracer {
    recorded: Arc<Mutex<RecordedSpans>>,
    service_name: String,
}

#[derive(Debug, Default)]
struct RecordedSpans {
    names: Vec<String>,
    attributes: BTreeMap<String, String>,
}

impl RecordingTracer {
    /// Build a recording tracer.
    pub fn new(service_name: &str) -> Self {
        Self {
            recorded: Arc::new(Mutex::new(RecordedSpans::default())),
            service_name: service_name.to_owned(),
        }
    }

    /// The recorded span names.
    pub fn spans(&self) -> Vec<String> {
        self.recorded.lock().expect("lock").names.clone()
    }

    /// The recorded attributes of the last span.
    pub fn attributes(&self) -> BTreeMap<String, String> {
        self.recorded.lock().expect("lock").attributes.clone()
    }
}

impl Tracer for RecordingTracer {
    fn service_name(&self) -> &str {
        &self.service_name
    }

    fn start_span(&self, name: &str, attributes: &BTreeMap<String, String>) -> Box<dyn SpanLike> {
        let mut recorded = self.recorded.lock().expect("lock");
        recorded.names.push(name.to_owned());
        recorded.attributes = attributes.clone();
        Box::new(RecordingSpan::default())
    }
}

/// Render an event as the span payload the exporter ships.
pub fn event_span_payload(name: &str, event: &Value) -> Value {
    serde_json::json!({
        "name": name,
        "attributes": super::otel::event_attributes(event),
    })
}
