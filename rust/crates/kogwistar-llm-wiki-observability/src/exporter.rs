//! The OTLP HTTP exporter.
//!
//! The exporter owns the queue, the flush and the OTLP payload encoding. The
//! transport is injected, so the native path posts with reqwest and the
//! browser path posts with `fetch`. The browser never relies on
//! `sendBeacon` for delivery: the queue is flushed on a timer and when the
//! page becomes hidden, and a best effort beacon is only the last resort.

use std::collections::{BTreeMap, VecDeque};
use std::future::Future;

use serde_json::{json, Map, Value};

/// The wire format of the OTLP HTTP request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OtlpHttpFormat {
    /// OTLP over HTTP with a JSON body.
    Json,
    /// OTLP over HTTP with a protobuf body.
    Protobuf,
}

impl OtlpHttpFormat {
    /// The content type of the request body.
    #[must_use]
    pub fn content_type(self) -> &'static str {
        match self {
            Self::Json => "application/json",
            Self::Protobuf => "application/x-protobuf",
        }
    }
}

/// The error raised when a span cannot be exported.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OtlpTransportError {
    /// The reason the export failed.
    pub reason: String,
}

impl std::fmt::Display for OtlpTransportError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.reason)
    }
}

impl std::error::Error for OtlpTransportError {}

/// The injected configuration of the exporter.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OtlpExporterConfig {
    /// The OTLP HTTP endpoint that receives the spans.
    pub endpoint: String,
    /// The service name reported to the collector.
    pub service_name: String,
    /// The headers sent with every request.
    pub headers: BTreeMap<String, String>,
    /// The interval between periodic flushes, in milliseconds.
    pub flush_interval_ms: u64,
    /// The maximum number of queued spans.
    pub max_queue: usize,
    /// The wire format of the request body.
    pub format: OtlpHttpFormat,
}

impl Default for OtlpExporterConfig {
    fn default() -> Self {
        Self {
            endpoint: String::new(),
            service_name: "kogwistar-llm-wiki".to_owned(),
            headers: BTreeMap::new(),
            flush_interval_ms: 5_000,
            max_queue: 256,
            format: OtlpHttpFormat::Json,
        }
    }
}

impl OtlpExporterConfig {
    /// Build a configuration for an endpoint.
    #[must_use]
    pub fn new(endpoint: &str, service_name: &str) -> Self {
        Self {
            endpoint: endpoint.to_owned(),
            service_name: service_name.to_owned(),
            ..Self::default()
        }
    }
}

/// The transport that ships a batch to the collector.
pub trait OtlpTransport {
    /// Send one batch.
    ///
    /// `keepalive` asks the transport to keep the request alive after the
    /// caller goes away. The browser transport maps it to the fetch keepalive
    /// flag, which has a small body limit.
    fn send(
        &self,
        payload: &[u8],
        content_type: &str,
        keepalive: bool,
    ) -> impl Future<Output = Result<(), OtlpTransportError>>;
}

/// The OTLP HTTP exporter.
pub struct OtlpHttpExporter<T> {
    config: OtlpExporterConfig,
    transport: T,
    queue: VecDeque<Value>,
    dropped: u64,
    delivered: u64,
}

impl<T> OtlpHttpExporter<T> {
    /// Build an exporter.
    pub fn new(config: OtlpExporterConfig, transport: T) -> Self {
        Self {
            config,
            transport,
            queue: VecDeque::new(),
            dropped: 0,
            delivered: 0,
        }
    }

    /// The configuration of the exporter.
    pub fn config(&self) -> &OtlpExporterConfig {
        &self.config
    }

    /// The number of queued spans.
    pub fn queued(&self) -> usize {
        self.queue.len()
    }

    /// The number of spans dropped because the queue was full.
    pub fn dropped_spans(&self) -> u64 {
        self.dropped
    }

    /// The number of spans delivered to the collector.
    pub fn delivered_spans(&self) -> u64 {
        self.delivered
    }

    /// Queue one span.
    ///
    /// The queue is bounded: when it is full the oldest span is dropped and
    /// counted, so a stalled collector cannot grow the browser memory.
    pub fn enqueue_span(&mut self, span: &Value) -> bool {
        if self.config.max_queue == 0 {
            self.dropped += 1;
            return false;
        }
        while self.queue.len() >= self.config.max_queue {
            self.queue.pop_front();
            self.dropped += 1;
        }
        self.queue.push_back(span.clone());
        true
    }
}

impl<T: OtlpTransport> OtlpHttpExporter<T> {
    /// Flush the queued spans to the collector.
    ///
    /// Returns the number of spans that were delivered. A failed export
    /// keeps the spans queued, because the delivery is best effort.
    pub async fn flush(&mut self) -> Result<usize, OtlpTransportError> {
        if self.queue.is_empty() {
            return Ok(0);
        }
        let spans: Vec<Value> = self.queue.drain(..).collect();
        let payload = encode_otlp_json(&self.config, &spans);
        let body = serde_json::to_vec(&payload).map_err(|error| OtlpTransportError {
            reason: error.to_string(),
        })?;
        match self
            .transport
            .send(&body, self.config.format.content_type(), true)
            .await
        {
            Ok(()) => {
                self.delivered += spans.len() as u64;
                Ok(spans.len())
            }
            Err(error) => {
                for span in spans {
                    self.queue.push_front(span);
                }
                Err(error)
            }
        }
    }
}

/// Encode a batch of spans as an OTLP over HTTP JSON payload.
#[must_use]
pub fn encode_otlp_json(config: &OtlpExporterConfig, spans: &[Value]) -> Value {
    let resource_attributes = json!([
        {"key": "service.name", "value": {"stringValue": config.service_name}}
    ]);
    let encoded_spans: Vec<Value> = spans
        .iter()
        .map(|span| {
            let name = span
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("span")
                .to_owned();
            let mut encoded = Map::new();
            encoded.insert("name".to_owned(), Value::String(name));
            if let Some(trace_id) = span.get("trace_id").and_then(Value::as_str) {
                encoded.insert("traceId".to_owned(), Value::String(trace_id.to_owned()));
            }
            if let Some(span_id) = span.get("span_id").and_then(Value::as_str) {
                encoded.insert("spanId".to_owned(), Value::String(span_id.to_owned()));
            }
            if let Some(attributes) = span.get("attributes").and_then(Value::as_object) {
                let mut list = Vec::new();
                for (key, value) in attributes {
                    let rendered = match value {
                        Value::String(text) => json!({"stringValue": text}),
                        Value::Number(number) => {
                            json!({"doubleValue": number.as_f64().unwrap_or_default()})
                        }
                        Value::Bool(flag) => json!({"boolValue": flag}),
                        other => json!({"stringValue": other.to_string()}),
                    };
                    list.push(json!({"key": key, "value": rendered}));
                }
                encoded.insert("attributes".to_owned(), Value::Array(list));
            }
            Value::Object(encoded)
        })
        .collect();
    json!({
        "resourceSpans": [{
            "resource": {"attributes": resource_attributes},
            "scopeSpans": [{
                "scope": {"name": "kogwistar-llm-wiki"},
                "spans": encoded_spans,
            }],
        }],
    })
}
