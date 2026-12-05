//! Shared telemetry primitives for the kogwistar-llm-wiki runtime.
//!
//! The instrumentation, the span creation seam and the exporter queue live
//! here so the native server and the browser build share one implementation.
//! Only the transport differs: the native path talks OTLP over HTTP with
//! reqwest, the browser path talks the same OTLP payload with `fetch`.
//!
//! Nothing in this crate reads the process environment for the browser: the
//! exporter configuration is injected by the caller.

mod exporter;
mod otel;
mod tracer;

pub use exporter::{
    OtlpExporterConfig, OtlpHttpExporter, OtlpHttpFormat, OtlpTransport, OtlpTransportError,
};
pub use otel::{
    LlmWikiTelemetry, env_bool, event_attributes, from_environment, set_enabled,
    trace_exporter_endpoint,
};
pub use tracer::{
    RecordingSpan, RecordingTracer, SpanLike, Tracer, TracerError, event_span_payload,
};
