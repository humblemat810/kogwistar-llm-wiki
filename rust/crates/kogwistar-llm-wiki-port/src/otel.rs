//! Telemetry configuration and the native OTLP transport.
//!
//! The instrumentation, the span creation seam and the exporter queue live in
//! the shared observability crate so the browser build ships the same spans.
//! Only the transport differs: the native path posts with reqwest and the
//! browser path posts with `fetch`.

use kogwistar_llm_wiki_observability::{
    OtlpExporterConfig, OtlpHttpExporter, OtlpTransport, OtlpTransportError,
};

pub use kogwistar_llm_wiki_observability::{
    LlmWikiTelemetry, OtlpHttpFormat, RecordingSpan, RecordingTracer, SpanLike, Tracer,
    TracerError, env_bool, event_attributes, event_span_payload, from_environment, set_enabled,
    trace_exporter_endpoint,
};

/// The native OTLP HTTP transport.
///
/// The transport posts the OTLP payload with the blocking reqwest client the
/// native runtime already uses. The request is never marked keepalive: the
/// native process keeps running, so the connection can complete normally.
pub struct NativeOtlpTransport {
    endpoint: String,
    headers: reqwest::header::HeaderMap,
    client: reqwest::blocking::Client,
}

impl NativeOtlpTransport {
    /// Build a transport for an exporter configuration.
    pub fn new(config: &OtlpExporterConfig) -> Self {
        let mut headers = reqwest::header::HeaderMap::new();
        for (name, value) in &config.headers {
            if let (Ok(name), Ok(value)) = (
                reqwest::header::HeaderName::from_bytes(name.as_bytes()),
                reqwest::header::HeaderValue::from_str(value),
            ) {
                headers.insert(name, value);
            }
        }
        Self {
            endpoint: config.endpoint.clone(),
            headers,
            client: reqwest::blocking::Client::new(),
        }
    }
}

impl OtlpTransport for NativeOtlpTransport {
    async fn send(
        &self,
        payload: &[u8],
        content_type: &str,
        _keepalive: bool,
    ) -> Result<(), OtlpTransportError> {
        let mut request = self
            .client
            .post(&self.endpoint)
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(payload.to_vec());
        for (name, value) in self.headers.iter() {
            request = request.header(name, value);
        }
        let response = request
            .send()
            .map_err(|error| OtlpTransportError { reason: error.to_string() })?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(OtlpTransportError {
                reason: format!("collector returned {}", response.status()),
            })
        }
    }
}

/// Build a native exporter for a configuration.
pub fn native_exporter(
    config: OtlpExporterConfig,
) -> OtlpHttpExporter<NativeOtlpTransport> {
    let transport = NativeOtlpTransport::new(&config);
    OtlpHttpExporter::new(config, transport)
}
