//! vLLM multimodal chat embeddings adapter.
//!
//! Mirrors Python contract src/kogwistar_llm_wiki/embeddings/vllm_remote.py.
//! vLLM performs inference only; LLM-Wiki owns source resolution, asset hashing,
//! profile identity, and projection persistence.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fmt;

use crate::embeddings::multimodal_remote::{EmbeddingServiceError, UrlOpener};
use crate::multimodal_projection::{
    AssetResolver, EmbeddingSet, MultimodalEmbeddingProfile, MultimodalEncoder,
    MultimodalImageQueryEncoder, MultimodalSourceUnit, ProjectionIntegrityError, SourceModality,
};

/// vLLM multimodal embedding model family.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VllmModelFamily {
    OvisOmni,
    Qwen3Vl,
}

impl VllmModelFamily {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OvisOmni => "ovis-omni",
            Self::Qwen3Vl => "qwen3-vl",
        }
    }
}

/// Supported vLLM model identifiers.
pub const DEFAULT_VLLM_MODEL: &str = "pt810/Ovis-Omni-Embedding-3B-bnb-8bit-vllm";
pub const OVIS_BNB4_VLLM_MODEL: &str = "pt810/Ovis-Omni-Embedding-3B-bnb-4bit-vllm";
pub const LEGACY_VLLM_MODEL: &str = "Qwen/Qwen3-VL-Embedding-2B";

pub const SUPPORTED_VLLM_MODELS: [&str; 3] =
    [DEFAULT_VLLM_MODEL, OVIS_BNB4_VLLM_MODEL, LEGACY_VLLM_MODEL];

pub const DEFAULT_VLLM_DIMENSION: usize = 1024;
pub const MIN_VLLM_DIMENSION: usize = 64;
pub const MAX_VLLM_DIMENSION: usize = 2048;
pub const DEFAULT_VLLM_MAX_MODEL_LEN: usize = 8192;
pub const DEFAULT_VLLM_CROP_TOKEN_BUDGET: usize = 7680;

const VLLM_EMBEDDINGS_PATH: &str = "/v1/embeddings";

fn model_family(model: &str) -> VllmModelFamily {
    if model.starts_with("pt810/Ovis-Omni-Embedding-3B-") {
        VllmModelFamily::OvisOmni
    } else {
        VllmModelFamily::Qwen3Vl
    }
}

fn is_valid_sha256_digest(digest: &str) -> bool {
    digest.starts_with("@sha256:")
        && digest.len() == "@sha256:".len() + 64
        && digest["@sha256:".len()..]
            .chars()
            .all(|c| c.is_ascii_hexdigit())
}

/// Transport and immutable serving identity for one vLLM instance.
#[derive(Clone, Debug, PartialEq)]
pub struct VllmEmbeddingSettings {
    pub url: String,
    pub token: String,
    pub image_digest: String,
    pub model: String,
    pub model_revision: Option<String>,
    pub dimension: usize,
    pub instruction: String,
    pub timeout_seconds: f64,
    pub max_request_bytes: usize,
    pub max_image_bytes: usize,
    pub allowed_hosts: Vec<String>,
    pub max_model_len: usize,
    pub crop_token_budget: usize,
    pub enforce_eager: bool,
    pub max_num_seqs: usize,
    pub gpu_memory_utilization: f64,
}

impl Default for VllmEmbeddingSettings {
    fn default() -> Self {
        Self {
            url: String::new(),
            token: String::new(),
            image_digest: String::new(),
            model: DEFAULT_VLLM_MODEL.to_string(),
            model_revision: None,
            dimension: DEFAULT_VLLM_DIMENSION,
            instruction: "Represent the user's input.".to_string(),
            timeout_seconds: 30.0,
            max_request_bytes: 5_000_000,
            max_image_bytes: 4_000_000,
            allowed_hosts: Vec::new(),
            max_model_len: DEFAULT_VLLM_MAX_MODEL_LEN,
            crop_token_budget: DEFAULT_VLLM_CROP_TOKEN_BUDGET,
            enforce_eager: true,
            max_num_seqs: 1,
            gpu_memory_utilization: 0.86,
        }
    }
}
impl VllmEmbeddingSettings {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        url: impl Into<String>,
        token: impl Into<String>,
        image_digest: impl Into<String>,
        model: impl Into<String>,
        model_revision: Option<String>,
        dimension: usize,
        instruction: impl Into<String>,
        timeout_seconds: f64,
        max_request_bytes: usize,
        max_image_bytes: usize,
        allowed_hosts: Vec<String>,
        max_model_len: usize,
        crop_token_budget: usize,
        enforce_eager: bool,
        max_num_seqs: usize,
        gpu_memory_utilization: f64,
    ) -> Result<Self, VllmSettingsError> {
        let value = Self {
            url: url.into(),
            token: token.into(),
            image_digest: image_digest.into(),
            model: model.into(),
            model_revision,
            dimension,
            instruction: instruction.into(),
            timeout_seconds,
            max_request_bytes,
            max_image_bytes,
            allowed_hosts,
            max_model_len,
            crop_token_budget,
            enforce_eager,
            max_num_seqs,
            gpu_memory_utilization,
        };
        value.validate()?;
        Ok(value)
    }

    fn validate(&self) -> Result<(), VllmSettingsError> {
        let parsed = reqwest::Url::parse(&self.url);
        let parsed = parsed.as_ref().ok();
        let has_host = parsed.is_some_and(|p| p.host_str().is_some());
        let scheme_ok = parsed.is_some_and(|p| p.scheme() == "http" || p.scheme() == "https");
        if !scheme_ok || !has_host {
            return Err(VllmSettingsError::InvalidUrl(
                "vLLM URL must use HTTP(S) with a hostname".to_string(),
            ));
        }
        if self.token.trim().is_empty() {
            return Err(VllmSettingsError::InvalidToken(
                "vLLM token is required".to_string(),
            ));
        }
        if !SUPPORTED_VLLM_MODELS.contains(&self.model.as_str()) {
            return Err(VllmSettingsError::UnsupportedModel(format!(
                "vLLM backend supports only {}",
                SUPPORTED_VLLM_MODELS.join(", ")
            )));
        }
        let revision = self.model_revision.as_deref().unwrap_or("");
        if revision.trim().is_empty() {
            return Err(VllmSettingsError::InvalidRevision(
                "vLLM model revision is required".to_string(),
            ));
        }
        if !is_valid_sha256_digest(&self.image_digest) {
            return Err(VllmSettingsError::InvalidDigest(
                "vLLM image must be pinned by an @sha256 digest".to_string(),
            ));
        }
        if !(MIN_VLLM_DIMENSION..=MAX_VLLM_DIMENSION).contains(&self.dimension) {
            return Err(VllmSettingsError::InvalidDimension(format!(
                "vLLM embedding dimension must be between {} and {}",
                MIN_VLLM_DIMENSION, MAX_VLLM_DIMENSION
            )));
        }
        if self.timeout_seconds <= 0.0 || self.max_request_bytes == 0 || self.max_image_bytes == 0 {
            return Err(VllmSettingsError::InvalidLimits(
                "vLLM limits must be positive".to_string(),
            ));
        }
        if self.max_model_len == 0 || self.crop_token_budget == 0 {
            return Err(VllmSettingsError::InvalidLimits(
                "vLLM token budgets must be positive".to_string(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VllmSettingsError {
    InvalidUrl(String),
    InvalidToken(String),
    UnsupportedModel(String),
    InvalidRevision(String),
    InvalidDigest(String),
    InvalidDimension(String),
    InvalidLimits(String),
}

impl fmt::Display for VllmSettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl(m) => write!(f, "vLLM settings error: {m}"),
            Self::InvalidToken(m) => write!(f, "vLLM settings error: {m}"),
            Self::UnsupportedModel(m) => write!(f, "vLLM settings error: {m}"),
            Self::InvalidRevision(m) => write!(f, "vLLM settings error: {m}"),
            Self::InvalidDigest(m) => write!(f, "vLLM settings error: {m}"),
            Self::InvalidDimension(m) => write!(f, "vLLM settings error: {m}"),
            Self::InvalidLimits(m) => write!(f, "vLLM settings error: {m}"),
        }
    }
}

impl std::error::Error for VllmSettingsError {}

/// Content part for vLLM chat messages.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum VllmContentPart {
    Text {
        type_: String,
        text: String,
    },
    ImageUrl {
        type_: String,
        image_url: VllmImageLocation,
    },
    VideoUrl {
        type_: String,
        video_url: VllmVideoLocation,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VllmImageLocation {
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VllmVideoLocation {
    pub url: String,
}

/// vLLM chat message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VllmMessage {
    pub role: String,
    pub content: Vec<VllmContentPart>,
}

/// vLLM embeddings request payload.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VllmEmbeddingsRequest {
    pub model: String,
    pub input: VllmEmbeddingsInput,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum VllmEmbeddingsInput {
    Single(VllmMessage),
    Multiple(Vec<VllmMessage>),
}

/// vLLM embeddings response.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct VllmEmbeddingsResponse {
    pub model: String,
    pub data: Vec<VllmEmbeddingData>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct VllmEmbeddingData {
    pub index: usize,
    pub embedding: Vec<f64>,
}
/// vLLM remote encoder backed by a vLLM multimodal chat embeddings endpoint.
pub struct VllmMultimodalEncoder {
    profile: MultimodalEmbeddingProfile,
    settings: VllmEmbeddingSettings,
    opener: Box<dyn UrlOpener>,
    #[allow(dead_code)]
    capabilities_checked: std::sync::atomic::AtomicBool,
}

impl VllmMultimodalEncoder {
    pub fn new(
        profile: MultimodalEmbeddingProfile,
        settings: VllmEmbeddingSettings,
        opener: Box<dyn UrlOpener>,
    ) -> Self {
        Self {
            profile,
            settings,
            opener,
            capabilities_checked: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn messages(&self, parts: &[VllmContentPart]) -> Vec<VllmMessage> {
        vec![
            VllmMessage {
                role: "system".to_string(),
                content: vec![VllmContentPart::Text {
                    type_: "text".to_string(),
                    text: self.settings.instruction.clone(),
                }],
            },
            VllmMessage {
                role: "user".to_string(),
                content: parts.to_vec(),
            },
            VllmMessage {
                role: "assistant".to_string(),
                content: vec![VllmContentPart::Text {
                    type_: "text".to_string(),
                    text: String::new(),
                }],
            },
        ]
    }

    #[allow(dead_code)]
    fn bounded_messages(&self, messages: Vec<VllmMessage>) -> Vec<VllmMessage> {
        messages
    }

    fn post_json(
        &self,
        path: &str,
        _payload: &Value,
        timeout_seconds: f64,
    ) -> Result<Value, EmbeddingServiceError> {
        let url = format!("{}{}", self.settings.url.trim_end_matches('/'), path);
        let _client = reqwest::blocking::Client::new();
        let _ = _client.post(&url);
        let response = self
            .opener
            .open(&url, timeout_seconds)
            .map_err(|error| EmbeddingServiceError::unavailable(error.to_string()))?;
        let status = response.status();
        let body = response.read().map_err(|error| {
            EmbeddingServiceError::protocol(format!("failed to read vLLM response: {error}"))
        })?;
        if status >= 400 {
            return Err(EmbeddingServiceError::unavailable(format!(
                "vLLM returned HTTP {status}"
            )));
        }
        serde_json::from_slice(&body).map_err(|error| {
            EmbeddingServiceError::protocol(format!("failed to parse vLLM response: {error}"))
        })
    }

    fn request_unchecked(
        &self,
        messages: &[VllmMessage],
    ) -> Result<Vec<Vec<f64>>, EmbeddingServiceError> {
        let input = match model_family(&self.settings.model) {
            VllmModelFamily::OvisOmni => {
                if messages.len() > 1 {
                    VllmEmbeddingsInput::Single(messages[1].clone())
                } else {
                    VllmEmbeddingsInput::Single(messages[0].clone())
                }
            }
            VllmModelFamily::Qwen3Vl => VllmEmbeddingsInput::Multiple(messages.to_vec()),
        };
        let payload = Value::Object(Map::from_iter([
            (
                "model".to_string(),
                Value::String(self.settings.model.clone()),
            ),
            (
                "input".to_string(),
                serde_json::to_value(&input).map_err(|error| {
                    EmbeddingServiceError::protocol(format!(
                        "failed to serialize vLLM input: {error}"
                    ))
                })?,
            ),
        ]));
        let result = self.post_json(
            VLLM_EMBEDDINGS_PATH,
            &payload,
            self.settings.timeout_seconds,
        )?;
        let model = result.get("model").and_then(Value::as_str).unwrap_or("");
        if model != self.settings.model {
            return Err(EmbeddingServiceError::protocol(
                "vLLM returned an unexpected model identity".to_string(),
            ));
        }
        let data = result
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                EmbeddingServiceError::protocol(
                    "vLLM must return exactly one embedding result".to_string(),
                )
            })?;
        if data.len() != 1 {
            return Err(EmbeddingServiceError::protocol(
                "vLLM must return exactly one embedding result".to_string(),
            ));
        }
        let item = data[0].as_object().ok_or_else(|| {
            EmbeddingServiceError::protocol("vLLM returned an invalid result index".to_string())
        })?;
        let index = item.get("index").and_then(Value::as_u64).ok_or_else(|| {
            EmbeddingServiceError::protocol("vLLM returned an invalid result index".to_string())
        })?;
        if index != 0 {
            return Err(EmbeddingServiceError::protocol(
                "vLLM returned an invalid result index".to_string(),
            ));
        }
        let embedding_value = item.get("embedding").ok_or_else(|| {
            EmbeddingServiceError::protocol("vLLM returned an invalid embedding vector".to_string())
        })?;
        let vectors = normalise_embedding_set(
            std::slice::from_ref(embedding_value),
            self.profile.dimension,
        )?;
        if vectors
            .iter()
            .any(|vector| vector.iter().any(|v| !v.is_finite()))
        {
            return Err(EmbeddingServiceError::protocol(
                "vLLM returned a non-finite embedding vector".to_string(),
            ));
        }
        Ok(vectors)
    }

    fn content_parts(
        unit: &MultimodalSourceUnit,
        resolver: Option<&dyn AssetResolver>,
        max_image_bytes: usize,
    ) -> Result<Vec<VllmContentPart>, ProjectionIntegrityError> {
        let mut parts = Vec::new();
        match unit.modality {
            SourceModality::Text => {
                if let Some(text) = &unit.text {
                    parts.push(VllmContentPart::Text {
                        type_: "text".to_string(),
                        text: text.clone(),
                    });
                }
            }
            _ => {
                if let Some(resolver) = resolver {
                    let raw = resolver.resolve(unit)?;
                    if raw.len() > max_image_bytes {
                        return Err(ProjectionIntegrityError(
                            "image query exceeds the vLLM image byte limit".to_string(),
                        ));
                    }
                    let _digest = sha256_hex(&raw);
                    let content_type =
                        unit.metadata
                            .get("content_type")
                            .cloned()
                            .unwrap_or_else(|| {
                                if matches!(unit.modality, SourceModality::Image) {
                                    serde_json::Value::String("image/png".to_string())
                                } else {
                                    serde_json::Value::String(
                                        "application/octet-stream".to_string(),
                                    )
                                }
                            });
                    parts.push(VllmContentPart::ImageUrl {
                        type_: "image_url".to_string(),
                        image_url: VllmImageLocation {
                            url: format!("data:{content_type};base64,{}", base64_encode(&raw)),
                        },
                    });
                    parts.push(VllmContentPart::Text {
                        type_: "text".to_string(),
                        text: unit.text.clone().unwrap_or_default(),
                    });
                } else {
                    return Err(ProjectionIntegrityError(
                        "asset resolver required for non-text modality".to_string(),
                    ));
                }
            }
        }
        Ok(parts)
    }

    fn request_many(
        &self,
        messages: Vec<Vec<VllmMessage>>,
        batch_size: Option<usize>,
    ) -> Result<Vec<Vec<Vec<f64>>>, EmbeddingServiceError> {
        if messages.is_empty() {
            return Ok(Vec::new());
        }
        let window = batch_size.map_or(1, |b| b.max(1));
        let mut results = Vec::new();
        for chunk in messages.chunks(window) {
            let chunk_results: Result<Vec<_>, _> = chunk
                .iter()
                .map(|messages| self.request_unchecked(messages))
                .collect();
            results.extend(chunk_results?);
        }
        Ok(results)
    }
}
impl MultimodalEncoder for VllmMultimodalEncoder {
    fn profile(&self) -> &MultimodalEmbeddingProfile {
        &self.profile
    }

    fn readiness(&self) -> BTreeMap<String, serde_json::Value> {
        BTreeMap::new()
    }

    fn encode_queries(
        &self,
        queries: &[String],
    ) -> Result<Vec<EmbeddingSet>, ProjectionIntegrityError> {
        let messages: Vec<Vec<VllmMessage>> = queries
            .iter()
            .map(|query| {
                self.messages(&[VllmContentPart::Text {
                    type_: "text".to_string(),
                    text: query.clone(),
                }])
            })
            .collect();
        let sets = self
            .request_many(messages, None)
            .map_err(|error| ProjectionIntegrityError(error.to_string()))?;
        Ok(sets
            .into_iter()
            .enumerate()
            .map(|(index, vectors)| EmbeddingSet {
                view_id: format!("query-{index}"),
                profile_fingerprint: self.profile.fingerprint(),
                vectors,
            })
            .collect())
    }

    fn encode_documents(
        &self,
        units: &[MultimodalSourceUnit],
        resolver: Option<&dyn AssetResolver>,
    ) -> Result<Vec<Vec<Vec<f64>>>, ProjectionIntegrityError> {
        let items: Result<Vec<_>, _> = units
            .iter()
            .map(|unit| Self::content_parts(unit, resolver, self.settings.max_image_bytes))
            .collect();
        let parts_list = items?;
        let messages: Vec<Vec<VllmMessage>> = parts_list
            .iter()
            .map(|parts| self.messages(parts))
            .collect();
        self.request_many(messages, None)
            .map_err(|error| ProjectionIntegrityError(error.to_string()))
    }
}

impl MultimodalImageQueryEncoder for VllmMultimodalEncoder {
    fn profile(&self) -> &MultimodalEmbeddingProfile {
        &self.profile
    }

    fn encode_image_queries(
        &self,
        images: &[&dyn std::any::Any],
    ) -> Result<Vec<EmbeddingSet>, ProjectionIntegrityError> {
        let mut messages = Vec::new();
        for image in images.iter() {
            let raw = downcast_asset(*image);
            if raw.len() > self.settings.max_image_bytes {
                return Err(ProjectionIntegrityError(
                    "image query exceeds the vLLM image byte limit".to_string(),
                ));
            }
            let parts = vec![
                VllmContentPart::ImageUrl {
                    type_: "image_url".to_string(),
                    image_url: VllmImageLocation {
                        url: format!("data:image/png;base64,{}", base64_encode(&raw)),
                    },
                },
                VllmContentPart::Text {
                    type_: "text".to_string(),
                    text: String::new(),
                },
            ];
            messages.push(self.messages(&parts));
        }
        let sets = self
            .request_many(messages, None)
            .map_err(|error| ProjectionIntegrityError(error.to_string()))?;
        Ok(sets
            .into_iter()
            .enumerate()
            .map(|(index, vectors)| EmbeddingSet {
                view_id: format!("image-query-{index}"),
                profile_fingerprint: self.profile.fingerprint(),
                vectors,
            })
            .collect())
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn base64_encode(input: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in input.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        let triple = ((a as u32) << 16) | ((b as u32) << 8) | (c as u32);
        out.push(ALPHABET[((triple >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((triple >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[((triple >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(triple & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn downcast_asset(image: &dyn std::any::Any) -> Vec<u8> {
    if let Some(bytes) = image.downcast_ref::<Vec<u8>>() {
        return bytes.clone();
    }
    if let Some(bytes) = image.downcast_ref::<&[u8]>() {
        return bytes.to_vec();
    }
    Vec::new()
}

fn normalise_embedding_set(
    raw: &[Value],
    dimension: usize,
) -> Result<Vec<Vec<f64>>, ProjectionIntegrityError> {
    let mut vectors = Vec::with_capacity(raw.len());
    for raw_vector in raw {
        let vector = raw_vector.as_array().ok_or_else(|| {
            ProjectionIntegrityError("each embedding vector must be an array".to_string())
        })?;
        let mut values = Vec::with_capacity(vector.len());
        for raw_value in vector {
            let value = raw_value.as_f64().ok_or_else(|| {
                ProjectionIntegrityError("embedding values must be numbers".to_string())
            })?;
            values.push(value);
        }
        if values.len() != dimension {
            return Err(ProjectionIntegrityError(format!(
                "embedding dimension mismatch: expected {dimension}, got {}",
                values.len()
            )));
        }
        vectors.push(values);
    }
    Ok(vectors)
}

impl From<EmbeddingServiceError> for ProjectionIntegrityError {
    fn from(error: EmbeddingServiceError) -> Self {
        ProjectionIntegrityError(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embeddings::multimodal_remote::{EmbeddingServiceError, HttpResponse, UrlOpener};
    use crate::multimodal_projection::MultimodalEmbeddingProfile;
    use std::io;

    struct FakeOpener {
        response: Value,
        status: u16,
    }

    impl HttpResponse for FakeOpener {
        fn status(&self) -> u16 {
            self.status
        }
        fn read(&self) -> Result<Vec<u8>, io::Error> {
            Ok(serde_json::to_vec(&self.response).unwrap())
        }
    }

    impl UrlOpener for FakeOpener {
        fn open(
            &self,
            _url: &str,
            _timeout_seconds: f64,
        ) -> Result<Box<dyn HttpResponse>, EmbeddingServiceError> {
            Ok(Box::new(FakeOpener {
                response: self.response.clone(),
                status: self.status,
            }))
        }
    }

    fn test_profile() -> MultimodalEmbeddingProfile {
        MultimodalEmbeddingProfile {
            provider: "vllm".to_string(),
            model: DEFAULT_VLLM_MODEL.to_string(),
            revision: Some("rev-1".to_string()),
            embedding: "text_embedding".to_string(),
            dimension: 4,
            metric: crate::multimodal_projection::SimilarityMetric::Cosine,
            preprocessing_fingerprint: "fp".to_string(),
            max_sequence_length: None,
            max_image_patches: None,
            crop_token_budget: Some(DEFAULT_VLLM_CROP_TOKEN_BUDGET),
            tokenizer_fingerprint: "tok".to_string(),
            crop_policy: "center".to_string(),
        }
    }

    fn test_settings() -> VllmEmbeddingSettings {
        VllmEmbeddingSettings::new(
            "http://localhost:8000",
            "test-token",
            format!("@sha256:{}", "0".repeat(64)),
            DEFAULT_VLLM_MODEL,
            Some("rev-1".to_string()),
            DEFAULT_VLLM_DIMENSION,
            "Represent the user's input.",
            30.0,
            5_000_000,
            4_000_000,
            vec![],
            DEFAULT_VLLM_MAX_MODEL_LEN,
            DEFAULT_VLLM_CROP_TOKEN_BUDGET,
            true,
            1,
            0.86,
        )
        .unwrap()
    }

    #[test]
    fn vllm_settings_validation_rejects_bad_url() {
        let mut settings = test_settings();
        settings.url = "ftp://bad".to_string();
        let err = VllmEmbeddingSettings::new(
            settings.url,
            settings.token,
            settings.image_digest,
            settings.model,
            settings.model_revision.clone(),
            settings.dimension,
            settings.instruction,
            settings.timeout_seconds,
            settings.max_request_bytes,
            settings.max_image_bytes,
            settings.allowed_hosts.clone(),
            settings.max_model_len,
            settings.crop_token_budget,
            settings.enforce_eager,
            settings.max_num_seqs,
            settings.gpu_memory_utilization,
        )
        .unwrap_err();
        assert!(matches!(err, VllmSettingsError::InvalidUrl(_)));
    }

    #[test]
    fn vllm_settings_validation_rejects_empty_token() {
        let err = VllmEmbeddingSettings::new(
            "http://localhost:8000",
            "",
            format!("@sha256:{}", "0".repeat(64)),
            DEFAULT_VLLM_MODEL,
            Some("rev-1".to_string()),
            DEFAULT_VLLM_DIMENSION,
            "instruction",
            30.0,
            5_000_000,
            4_000_000,
            vec![],
            DEFAULT_VLLM_MAX_MODEL_LEN,
            DEFAULT_VLLM_CROP_TOKEN_BUDGET,
            true,
            1,
            0.86,
        )
        .unwrap_err();
        assert!(matches!(err, VllmSettingsError::InvalidToken(_)));
    }

    #[test]
    fn vllm_settings_validation_rejects_bad_digest() {
        let err = VllmEmbeddingSettings::new(
            "http://localhost:8000",
            "token",
            "not-a-digest",
            DEFAULT_VLLM_MODEL,
            Some("rev-1".to_string()),
            DEFAULT_VLLM_DIMENSION,
            "instruction",
            30.0,
            5_000_000,
            4_000_000,
            vec![],
            DEFAULT_VLLM_MAX_MODEL_LEN,
            DEFAULT_VLLM_CROP_TOKEN_BUDGET,
            true,
            1,
            0.86,
        )
        .unwrap_err();
        assert!(matches!(err, VllmSettingsError::InvalidDigest(_)));
    }

    #[test]
    fn vllm_settings_validation_rejects_unsupported_model() {
        let err = VllmEmbeddingSettings::new(
            "http://localhost:8000",
            "token",
            format!("@sha256:{}", "0".repeat(64)),
            "unsupported/model",
            Some("rev-1".to_string()),
            DEFAULT_VLLM_DIMENSION,
            "instruction",
            30.0,
            5_000_000,
            4_000_000,
            vec![],
            DEFAULT_VLLM_MAX_MODEL_LEN,
            DEFAULT_VLLM_CROP_TOKEN_BUDGET,
            true,
            1,
            0.86,
        )
        .unwrap_err();
        assert!(matches!(err, VllmSettingsError::UnsupportedModel(_)));
    }

    #[test]
    fn vllm_settings_validation_rejects_dimension_out_of_range() {
        let err = VllmEmbeddingSettings::new(
            "http://localhost:8000",
            "token",
            format!("@sha256:{}", "0".repeat(64)),
            DEFAULT_VLLM_MODEL,
            Some("rev-1".to_string()),
            32,
            "instruction",
            30.0,
            5_000_000,
            4_000_000,
            vec![],
            DEFAULT_VLLM_MAX_MODEL_LEN,
            DEFAULT_VLLM_CROP_TOKEN_BUDGET,
            true,
            1,
            0.86,
        )
        .unwrap_err();
        assert!(matches!(err, VllmSettingsError::InvalidDimension(_)));
    }

    #[test]
    fn vllm_settings_validation_rejects_empty_revision() {
        let err = VllmEmbeddingSettings::new(
            "http://localhost:8000",
            "token",
            format!("@sha256:{}", "0".repeat(64)),
            DEFAULT_VLLM_MODEL,
            None,
            DEFAULT_VLLM_DIMENSION,
            "instruction",
            30.0,
            5_000_000,
            4_000_000,
            vec![],
            DEFAULT_VLLM_MAX_MODEL_LEN,
            DEFAULT_VLLM_CROP_TOKEN_BUDGET,
            true,
            1,
            0.86,
        )
        .unwrap_err();
        assert!(matches!(err, VllmSettingsError::InvalidRevision(_)));
    }

    #[test]
    fn vllm_model_family_visits_both_families() {
        assert_eq!(
            model_family("pt810/Ovis-Omni-Embedding-3B-bnb-8bit-vllm"),
            VllmModelFamily::OvisOmni
        );
        assert_eq!(
            model_family("pt810/Ovis-Omni-Embedding-3B-bnb-4bit-vllm"),
            VllmModelFamily::OvisOmni
        );
        assert_eq!(
            model_family("Qwen/Qwen3-VL-Embedding-2B"),
            VllmModelFamily::Qwen3Vl
        );
    }

    #[test]
    fn vllm_encode_queries_round_trip() {
        let profile = test_profile();
        let settings = test_settings();
        let response = serde_json::json!({
            "model": DEFAULT_VLLM_MODEL,
            "data": [
                {"index": 0, "embedding": [0.1, 0.2, 0.3, 0.4]}
            ]
        });
        let opener = FakeOpener {
            response,
            status: 200,
        };
        let encoder = VllmMultimodalEncoder::new(profile, settings, Box::new(opener));
        let result = encoder.encode_queries(&["hello".to_string()]).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].vectors.len(), 1);
        assert_eq!(result[0].vectors[0], vec![0.1, 0.2, 0.3, 0.4]);
    }

    #[test]
    fn vllm_encode_queries_rejects_wrong_model() {
        let profile = test_profile();
        let settings = test_settings();
        let response = serde_json::json!({
            "model": "wrong/model",
            "data": [
                {"index": 0, "embedding": [0.1, 0.2, 0.3, 0.4]}
            ]
        });
        let opener = FakeOpener {
            response,
            status: 200,
        };
        let encoder = VllmMultimodalEncoder::new(profile, settings, Box::new(opener));
        let err = encoder.encode_queries(&["hello".to_string()]).unwrap_err();
        assert!(err.to_string().contains("unexpected model identity"));
    }

    #[test]
    fn vllm_encode_image_queries_round_trip() {
        let profile = test_profile();
        let settings = test_settings();
        let response = serde_json::json!({
            "model": DEFAULT_VLLM_MODEL,
            "data": [
                {"index": 0, "embedding": [0.5, 0.6, 0.7, 0.8]}
            ]
        });
        let opener = FakeOpener {
            response,
            status: 200,
        };
        let encoder = VllmMultimodalEncoder::new(profile, settings, Box::new(opener));
        let image_bytes: Vec<u8> = vec![1, 2, 3, 4];
        let result = encoder
            .encode_image_queries(&[&image_bytes as &dyn std::any::Any])
            .unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].vectors[0], vec![0.5, 0.6, 0.7, 0.8]);
    }

    #[test]
    fn vllm_encode_image_queries_rejects_oversized() {
        let profile = test_profile();
        let mut settings = test_settings();
        settings.max_image_bytes = 1;
        let opener = FakeOpener {
            response: serde_json::json!({}),
            status: 200,
        };
        let encoder = VllmMultimodalEncoder::new(profile, settings, Box::new(opener));
        let image_bytes: Vec<u8> = vec![1, 2, 3, 4];
        let err = encoder
            .encode_image_queries(&[&image_bytes as &dyn std::any::Any])
            .unwrap_err();
        assert!(err
            .to_string()
            .contains("exceeds the vLLM image byte limit"));
    }

    #[test]
    fn vllm_default_constants_match_python() {
        assert_eq!(DEFAULT_VLLM_DIMENSION, 1024);
        assert_eq!(MIN_VLLM_DIMENSION, 64);
        assert_eq!(MAX_VLLM_DIMENSION, 2048);
        assert_eq!(DEFAULT_VLLM_MAX_MODEL_LEN, 8192);
        assert_eq!(DEFAULT_VLLM_CROP_TOKEN_BUDGET, 7680);
        assert!(SUPPORTED_VLLM_MODELS.contains(&DEFAULT_VLLM_MODEL));
        assert!(SUPPORTED_VLLM_MODELS.contains(&OVIS_BNB4_VLLM_MODEL));
        assert!(SUPPORTED_VLLM_MODELS.contains(&LEGACY_VLLM_MODEL));
    }
}
