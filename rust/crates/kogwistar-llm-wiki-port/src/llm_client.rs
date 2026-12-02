use serde_json::Value;
use std::fmt;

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

pub trait LlmClient: Send + Sync + fmt::Debug {
    fn call(&self, prompt: &str) -> Result<String, LlmProviderError>;
}

pub struct RealLlmClient {
    config: ProviderEndpointConfig,
    client: reqwest::blocking::Client,
}

impl fmt::Debug for RealLlmClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RealLlmClient")
            .field("config", &self.config)
            .field(
                "client",
                &format_args!("{}:{}", "reqwest::blocking::Client", "omitted"),
            )
            .finish()
    }
}

impl RealLlmClient {
    pub fn new(config: ProviderEndpointConfig) -> Result<Self, LlmProviderError> {
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs_f64(config.timeout_seconds))
            .build()
            .map_err(|error| LlmProviderError::RequestError(error.to_string()))?;
        Ok(Self { config, client })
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
    fn call(&self, prompt: &str) -> Result<String, LlmProviderError> {
        let base_url = self
            .config
            .base_url
            .as_deref()
            .unwrap_or("https://api.openai.com/v1");
        let url = format!("{}/completions", base_url.trim_end_matches('/'));

        let mut request = self
            .client
            .post(&url)
            .json(&self.build_request_body(prompt));
        if let Some(api_key) = self.resolve_api_key() {
            request = request.bearer_auth(&api_key);
        }

        let response = request.send().map_err(|error| {
            LlmProviderError::RequestError(format!("failed to send LLM request: {error}"))
        })?;

        let status = response.status();
        let body = response.text().map_err(|error| {
            LlmProviderError::RequestError(format!("failed to read LLM response: {error}"))
        })?;

        if !status.is_success() {
            return Err(LlmProviderError::HttpError {
                status: status.as_u16(),
                body,
            });
        }

        let parsed: Value = serde_json::from_str(&body).map_err(|error| {
            LlmProviderError::ParseError(format!("failed to parse LLM response: {error}"))
        })?;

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
}
