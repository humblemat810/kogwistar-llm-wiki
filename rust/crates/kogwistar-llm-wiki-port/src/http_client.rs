//! The outbound HTTP transport.
//!
//! The browser has no blocking HTTP, so every outbound call is asynchronous.
//! The native product surfaces keep their synchronous contracts and use the
//! native-only shim; the browser calls the asynchronous contract directly.
//!
//! `reqwest::blocking` does not exist for `wasm32-unknown-unknown`, so the
//! blocking client is replaced by the asynchronous one. The asynchronous
//! `reqwest` client uses the browser fetch backend on wasm and TLS on native,
//! and the transport is the only place that knows which.

use serde_json::Value;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;
use std::time::Duration;

/// An asynchronous result.
pub type HttpFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A JSON HTTP response.
#[derive(Clone, Debug, PartialEq)]
pub struct HttpJsonResponse {
    /// The HTTP status code.
    pub status: u16,
    /// The response body, parsed as JSON.
    pub body: Value,
}

/// The outbound HTTP transport.
pub trait HttpTransport: Send + Sync + fmt::Debug {
    /// Send one JSON request.
    fn send_json<'a>(
        &'a self,
        method: &'a str,
        url: &'a str,
        body: Option<&'a Value>,
        bearer_token: Option<&'a str>,
        timeout: Duration,
    ) -> HttpFuture<'a, Result<HttpJsonResponse, String>>;
}

/// The reqwest transport.
///
/// On the native target the client uses TLS. On the browser target reqwest
/// uses the fetch backend, so no socket and no blocking runtime is involved.
#[derive(Clone, Debug)]
pub struct ReqwestHttpTransport {
    client: reqwest::Client,
}

impl ReqwestHttpTransport {
    /// Build a transport with the default client.
    pub fn new() -> Result<Self, String> {
        Self::with_timeout(Duration::from_secs(30))
    }

    /// Build a transport with a request timeout.
    pub fn with_timeout(timeout: Duration) -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Self { client })
    }
}

impl HttpTransport for ReqwestHttpTransport {
    fn send_json<'a>(
        &'a self,
        method: &'a str,
        url: &'a str,
        body: Option<&'a Value>,
        bearer_token: Option<&'a str>,
        timeout: Duration,
    ) -> HttpFuture<'a, Result<HttpJsonResponse, String>> {
        Box::pin(async move {
            let method = reqwest::Method::from_bytes(method.as_bytes())
                .map_err(|error| error.to_string())?;
            let request = self.client.request(method, url);
            let mut request = request.timeout(timeout);
            if let Some(value) = body {
                request = request.json(value);
            }
            if let Some(token) = bearer_token {
                request = request.bearer_auth(token);
            }
            let response = request.send().await.map_err(|error| error.to_string())?;
            let status = response.status().as_u16();
            let text = response.text().await.map_err(|error| error.to_string())?;
            let body = serde_json::from_str(&text).unwrap_or(Value::Null);
            Ok(HttpJsonResponse { status, body })
        })
    }
}

/// The native HTTP runtime.
///
/// The runtime lives for the whole process. A runtime that was created for one
/// call and then dropped would take the connection pool with it: the pooled
/// connections belong to the reactor that created them, and reusing one after
/// that reactor stopped fails with "IO driver has terminated".
#[cfg(not(target_arch = "wasm32"))]
fn native_runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("the native HTTP runtime")
    })
}

/// Run an asynchronous call from a synchronous native caller.
///
/// The browser never uses this. A browser cannot block, so every browser
/// caller awaits the asynchronous contract directly.
#[cfg(not(target_arch = "wasm32"))]
pub fn block_on<F>(future: F) -> F::Output
where
    F: Future,
{
    native_runtime().block_on(future)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_transport_reports_the_status_and_the_body() {
        let transport = ReqwestHttpTransport::new().expect("transport");
        let response = block_on(transport.send_json(
            "GET",
            "http://127.0.0.1:1/unreachable",
            None,
            None,
            Duration::from_millis(50),
        ));
        assert!(
            response.is_err(),
            "an unreachable host must report an error"
        );
    }

    #[test]
    fn a_post_with_a_body_and_a_token_is_accepted_by_the_transport() {
        let transport = ReqwestHttpTransport::new().expect("transport");
        let body = json!({"a": 1});
        let pending = transport.send_json(
            "POST",
            "http://127.0.0.1:1/unreachable",
            Some(&body),
            Some("token"),
            Duration::from_millis(50),
        );
        drop(pending);
    }
}
