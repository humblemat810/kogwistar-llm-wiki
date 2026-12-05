//! The browser OTLP HTTP exporter.
//!
//! The instrumentation, the span creation seam and the exporter queue come
//! from the shared observability crate, so the browser ships the same spans
//! as the native runtime. Only the transport is browser specific: the request
//! goes out with fetch.
//!
//! Delivery is best effort by design:
//!
//!   * the queue is flushed on a timer and when the page is hidden,
//!   * the request uses the fetch keepalive flag so a short lived page can
//!     still deliver a batch,
//!   * sendBeacon is not used as the delivery mechanism, because a beacon
//!     cannot set headers and gives no delivery guarantee,
//!   * a dropped span is counted instead of growing the browser memory.

use std::cell::RefCell;
use std::collections::BTreeMap;

use kogwistar_llm_wiki_observability::{
    OtlpExporterConfig, OtlpHttpExporter, OtlpHttpFormat, OtlpTransport, OtlpTransportError,
};
use serde_json::{json, Value};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

thread_local! {
    static EXPORTER: RefCell<Option<OtlpHttpExporter<BrowserOtlpTransport>>> =
        const { RefCell::new(None) };
    static FLUSH_INTERVAL: RefCell<Option<i32>> = const { RefCell::new(None) };
}

/// The browser OTLP HTTP transport.
pub struct BrowserOtlpTransport {
    endpoint: String,
    headers: BTreeMap<String, String>,
}

impl BrowserOtlpTransport {
    /// Build a transport for an exporter configuration.
    pub fn new(config: &OtlpExporterConfig) -> Self {
        Self {
            endpoint: config.endpoint.clone(),
            headers: config.headers.clone(),
        }
    }
}

impl OtlpTransport for BrowserOtlpTransport {
    async fn send(
        &self,
        payload: &[u8],
        content_type: &str,
        keepalive: bool,
    ) -> Result<(), OtlpTransportError> {
        let Some(window) = web_sys::window() else {
            return Err(OtlpTransportError {
                reason: "the browser window is unavailable".to_owned(),
            });
        };
        let headers = web_sys::Headers::new().map_err(|error| OtlpTransportError {
            reason: format!("headers are unavailable: {error:?}"),
        })?;
        headers
            .append("content-type", content_type)
            .map_err(|error| OtlpTransportError {
                reason: format!("content type is rejected: {error:?}"),
            })?;
        for (name, value) in &self.headers {
            headers
                .append(name, value)
                .map_err(|error| OtlpTransportError {
                    reason: format!("header {name} is rejected: {error:?}"),
                })?;
        }
        let body = js_sys::Uint8Array::from(payload);
        let init = web_sys::RequestInit::new();
        init.set_method("POST");
        init.set_headers(&headers);
        init.set_body(body.as_ref());
        // The keepalive flag lets a short lived page finish the request. It
        // has a small body limit, so a large batch is still best effort.
        // The installed web-sys release does not expose the field, so the
        // property is set on the JavaScript object directly.
        js_sys::Reflect::set(
            init.as_ref(),
            &JsValue::from_str("keepalive"),
            &JsValue::from_bool(keepalive),
        )
        .map_err(|error| OtlpTransportError {
            reason: format!("the keepalive flag is rejected: {error:?}"),
        })?;
        let request =
            web_sys::Request::new_with_str_and_init(&self.endpoint, &init).map_err(|error| {
                OtlpTransportError {
                    reason: format!("the request is rejected: {error:?}"),
                }
            })?;
        let promise = window.fetch_with_request(&request);
        let response = JsFuture::from(promise)
            .await
            .map_err(|error| OtlpTransportError {
                reason: format!("the collector call failed: {error:?}"),
            })?;
        let response: web_sys::Response = response.dyn_into().map_err(|_| OtlpTransportError {
            reason: "the collector returned an unexpected response".to_owned(),
        })?;
        if response.status() >= 200 && response.status() < 300 {
            Ok(())
        } else {
            Err(OtlpTransportError {
                reason: format!("collector returned {}", response.status()),
            })
        }
    }
}

/// Configure the browser exporter from an injected configuration.
///
/// The configuration never comes from the process environment: a browser has
/// no environment, so the caller supplies the endpoint, the service name, the
/// headers, the flush interval, the queue bound and the wire format.
#[wasm_bindgen]
pub fn configure_otel(config_json: &str) -> Result<(), JsValue> {
    let value: Value =
        serde_json::from_str(config_json).map_err(|error| JsValue::from_str(&error.to_string()))?;
    let config = OtlpExporterConfig {
        endpoint: value
            .get("endpoint")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        service_name: value
            .get("service_name")
            .and_then(Value::as_str)
            .unwrap_or("kogwistar-llm-wiki")
            .to_owned(),
        headers: value
            .get("headers")
            .and_then(Value::as_object)
            .map(|headers| {
                headers
                    .iter()
                    .filter_map(|(key, value)| {
                        value.as_str().map(|value| (key.clone(), value.to_owned()))
                    })
                    .collect()
            })
            .unwrap_or_default(),
        flush_interval_ms: value
            .get("flush_interval_ms")
            .and_then(Value::as_u64)
            .unwrap_or(5_000),
        max_queue: value
            .get("max_queue")
            .and_then(Value::as_u64)
            .unwrap_or(256) as usize,
        format: match value.get("format").and_then(Value::as_str) {
            Some("protobuf") => OtlpHttpFormat::Protobuf,
            _ => OtlpHttpFormat::Json,
        },
    };
    if config.endpoint.is_empty() {
        return Err(JsValue::from_str("the exporter endpoint is required"));
    }
    let transport = BrowserOtlpTransport::new(&config);
    let interval_ms = config.flush_interval_ms.max(1) as i32;
    EXPORTER.with(|cell| {
        *cell.borrow_mut() = Some(OtlpHttpExporter::new(config, transport));
    });
    start_periodic_flush(interval_ms);
    Ok(())
}

/// Queue one telemetry event for export.
#[wasm_bindgen]
pub fn record_otel_event(event_json: &str) -> Result<bool, JsValue> {
    let event: Value =
        serde_json::from_str(event_json).map_err(|error| JsValue::from_str(&error.to_string()))?;
    let name = event
        .get("event")
        .and_then(Value::as_str)
        .unwrap_or("llm_wiki.event")
        .to_owned();
    let span = json!({
        "name": format!("llm_wiki.{name}"),
        "trace_id": event.get("trace_id").and_then(Value::as_str),
        "span_id": event.get("span_id").and_then(Value::as_str),
        "attributes": kogwistar_llm_wiki_observability::event_attributes(&event),
    });
    let queued = EXPORTER.with(|cell| match cell.borrow_mut().as_mut() {
        Some(exporter) => exporter.enqueue_span(&span),
        None => false,
    });
    Ok(queued)
}

/// Flush the queued spans now.
#[wasm_bindgen]
pub async fn flush_otel() -> Result<JsValue, JsValue> {
    // The exporter is moved out for the call so the borrow is not held across
    // the await, and it is put back either way: a failed export keeps its
    // spans queued for the next attempt.
    let exporter = EXPORTER.with(|cell| cell.borrow_mut().take());
    let outcome = match exporter {
        Some(mut exporter) => {
            let result = exporter.flush().await;
            EXPORTER.with(|cell| *cell.borrow_mut() = Some(exporter));
            result
        }
        None => Ok(0),
    };
    match outcome {
        Ok(delivered) => Ok(JsValue::from_f64(delivered as f64)),
        Err(error) => Err(JsValue::from_str(&error.reason)),
    }
}

/// Report the exporter counters.
#[wasm_bindgen]
pub fn otel_status() -> JsValue {
    let value = EXPORTER.with(|cell| match cell.borrow().as_ref() {
        Some(exporter) => json!({
            "queued": exporter.queued(),
            "delivered": exporter.delivered_spans(),
            "dropped": exporter.dropped_spans(),
            "endpoint": exporter.config().endpoint,
        }),
        None => json!({"queued": 0, "delivered": 0, "dropped": 0, "endpoint": ""}),
    });
    serde_wasm_bindgen::to_value(&value).unwrap_or(JsValue::NULL)
}

/// Start the periodic flush timer and the page visibility hook.
fn start_periodic_flush(interval_ms: i32) {
    let Some(window) = web_sys::window() else {
        return;
    };
    FLUSH_INTERVAL.with(|cell| {
        if let Some(existing) = *cell.borrow() {
            window.clear_interval_with_handle(existing);
        }
    });
    let closure = Closure::<dyn FnMut()>::new(|| {
        spawn_background_flush();
    });
    let interval = window
        .set_interval_with_callback_and_timeout_and_arguments_0(
            closure.as_ref().unchecked_ref(),
            interval_ms,
        )
        .unwrap_or_default();
    closure.forget();
    FLUSH_INTERVAL.with(|cell| {
        *cell.borrow_mut() = Some(interval);
    });

    // The page may be hidden or closed before the next interval tick, so the
    // visibility change triggers a best effort flush.
    let Some(document) = window.document() else {
        return;
    };
    let visibility = Closure::<dyn FnMut(web_sys::Event)>::new(|_| {
        spawn_background_flush();
    });
    let _ = document
        .add_event_listener_with_callback("visibilitychange", visibility.as_ref().unchecked_ref());
    visibility.forget();
}

/// Flush in the background so the caller never waits for the collector.
fn spawn_background_flush() {
    wasm_bindgen_futures::spawn_local(async {
        let _ = flush_otel().await;
    });
}
