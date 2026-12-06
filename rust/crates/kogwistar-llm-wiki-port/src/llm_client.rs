use serde_json::Value;
use std::fmt;
use std::sync::Arc;

use crate::http_client::{HttpTransport, ReqwestHttpTransport};
use crate::providers::ProviderEndpointConfig;

#[derive(Debug, thiserror::Error)]
pub enum LlmProviderError {
    #[error("LLM not configured: {0}")]
    NotConfigured(String),
    #[error("LLM HTTP error: {status} {body}")]
    HttpError { status: u16, body: String },
    #[error("LLM request failed: {0}")]
    RequestError(String),
    #[error("LLM response parse error: {0}")]
    ParseError(String),
    #[error("LLM empty response")]
    EmptyResponse,
}

/// The LLM client contract.
///
/// The browser has no blocking HTTP, so every platform uses the asynchronous
/// contract. A native caller with a synchronous contract uses
/// [`call_blocking`].
pub trait LlmClient: Send + Sync + fmt::Debug {
    /// The asynchronous call.
    fn call_async<'a>(
        &'a self,
        prompt: &'a str,
    ) -> crate::http_client::HttpFuture<'a, Result<String, LlmProviderError>>;
}

/// The synchronous call for the native product surfaces.
///
/// The browser never uses this. A browser cannot block, so every browser
/// caller awaits [`LlmClient::call_async`] directly.
#[cfg(not(target_arch = "wasm32"))]
pub fn call_blocking(client: &dyn LlmClient, prompt: &str) -> Result<String, LlmProviderError> {
    crate::http_client::block_on(client.call_async(prompt))
}

pub struct RealLlmClient {
    config: ProviderEndpointConfig,
    transport: Arc<dyn HttpTransport>,
}

impl fmt::Debug for RealLlmClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RealLlmClient")
            .field("config", &self.config)
            .field("client", &format_args!("{}:{}", "HttpTransport", "omitted"))
            .finish()
    }
}

impl RealLlmClient {
    pub fn new(config: ProviderEndpointConfig) -> Result<Self, LlmProviderError> {
        let transport = ReqwestHttpTransport::with_timeout(std::time::Duration::from_secs_f64(
            config.timeout_seconds,
        ))
        .map_err(|error| LlmProviderError::RequestError(error.to_string()))?;
        Ok(Self {
            config,
            transport: Arc::new(transport),
        })
    }

    fn resolve_api_key(&self) -> Option<String> {
        self.config.api_key_env.as_ref().and_then(|env_var| {
            std::env::var(env_var)
                .ok()
                .filter(|value| !value.is_empty())
        })
    }

    fn build_request_body(&self, prompt: &str) -> Value {
        serde_json::json!({
            "model": self.config.model,
            "prompt": prompt,
            "temperature": self.config.temperature,
            "max_tokens": self.config.max_output_tokens,
            "stream": false,
        })
    }
}

impl LlmClient for RealLlmClient {
    fn call_async<'a>(
        &'a self,
        prompt: &'a str,
    ) -> crate::http_client::HttpFuture<'a, Result<String, LlmProviderError>> {
        let base_url = self
            .config
            .base_url
            .as_deref()
            .unwrap_or("https://api.openai.com/v1");
        let url = format!("{}/completions", base_url.trim_end_matches('/'));
        let body = self.build_request_body(prompt);
        let api_key = self.resolve_api_key();
        let timeout = std::time::Duration::from_secs_f64(self.config.timeout_seconds);
        Box::pin(async move {
            let response = self
                .transport
                .send_json("POST", &url, Some(&body), api_key.as_deref(), timeout)
                .await
                .map_err(|error| {
                    LlmProviderError::RequestError(format!("failed to send LLM request: {error}"))
                })?;

            if !(200..300).contains(&response.status) {
                return Err(LlmProviderError::HttpError {
                    status: response.status,
                    body: response.body.to_string(),
                });
            }

            let parsed = response.body;
            let text = parsed
                .get("choices")
                .and_then(|choices| choices.as_array())
                .and_then(|arr| arr.first())
                .and_then(|choice| {
                    choice
                        .get("text")
                        .or_else(|| choice.get("message").and_then(|m| m.get("content")))
                })
                .and_then(Value::as_str)
                .map(str::to_owned)
                .filter(|s| !s.is_empty())
                .ok_or(LlmProviderError::EmptyResponse)?;

            Ok(text)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_config() -> ProviderEndpointConfig {
        ProviderEndpointConfig {
            provider: "test".to_owned(),
            model: "test-model".to_owned(),
            temperature: 0.1,
            max_retries: 2,
            max_output_tokens: Some(128),
            ollama_num_ctx: None,
            base_url: Some("http://localhost:8791".to_owned()),
            api_key_env: Some("TEST_LLM_API_KEY".to_owned()),
            api_version: None,
            project: None,
            location: None,
            reasoning_effort: None,
            pdf_text_mode: "disabled".to_owned(),
            ocr_language: "en".to_owned(),
            timeout_seconds: 30.0,
            retry_backoff_seconds: 0.25,
            retry_backoff_max_seconds: 5.0,
            max_in_flight_calls: 1,
            fallback_specs: Vec::new(),
        }
    }

    #[test]
    fn llm_client_trait_is_object_safe() {
        fn _assert_object_safe(_: &(dyn LlmClient + Send + Sync)) {}
    }

    #[test]
    fn real_llm_client_constructs_from_config() {
        let config = test_config();
        let client = RealLlmClient::new(config).expect("must construct");
        drop(client);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_synchronous_call_can_run_more_than_once() {
        let config = test_config();
        let client = RealLlmClient::new(config).expect("must construct");
        for _ in 0..3 {
            let outcome = call_blocking(&client, "hello");
            assert!(outcome.is_err());
        }
    }

    /// A local server exercises the whole path: the connector, the reactor
    /// and the connection pool, on every call. The native contract has to
    /// survive repeated synchronous calls.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_synchronous_call_reaches_a_real_server_more_than_once() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server_thread = std::thread::spawn(move || {
            for stream in listener.incoming().take(3) {
                let mut stream = stream.expect("stream");
                let mut buffer = [0u8; 2048];
                let _ = stream.read(&mut buffer);
                let body = r#"{"choices":[{"text":"answer"}]}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });

        let mut config = test_config();
        config.base_url = Some(format!("http://127.0.0.1:{port}"));
        let client = RealLlmClient::new(config).expect("must construct");
        for _ in 0..3 {
            let answer = call_blocking(&client, "hello").expect("the call must succeed");
            assert_eq!(answer, "answer");
        }
        server_thread.join().expect("server thread");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_synchronous_call_reports_a_transport_failure() {
        let config = test_config();
        let client = RealLlmClient::new(config).expect("must construct");
        let error = call_blocking(&client, "hello").expect_err("the host is unreachable");
        assert!(matches!(error, LlmProviderError::RequestError(_)));
    }
}
