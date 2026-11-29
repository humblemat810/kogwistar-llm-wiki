//! Authenticated HTTP adapter for the external multimodal service.
//!
//! Mirrors Python contract `src/kogwistar_llm_wiki/embeddings/multimodal_remote.py`.
//! Sends resolved asset bytes only, never source paths or URLs.

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt;
use std::io;

use crate::multimodal_projection::{
    AssetResolver, EmbeddingSet, MultimodalEmbeddingProfile, MultimodalEncoder,
    MultimodalImageQueryEncoder, MultimodalSourceUnit, ProjectionIntegrityError, SourceModality,
};

/// Contract version for the embedding service.
const CONTRACT_VERSION: &str = "v1";

/// Base error for remote embedding calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmbeddingServiceError {
    /// A transient network or service availability failure.
    Unavailable(String),
    /// A non-retryable contract, authentication, or profile failure.
    Protocol(String),
}

impl EmbeddingServiceError {
    #[must_use]
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::Unavailable(message.into())
    }

    #[must_use]
    pub fn protocol(message: impl Into<String>) -> Self {
        Self::Protocol(message.into())
    }

    #[must_use]
    pub fn is_unavailable(&self) -> bool {
        matches!(self, Self::Unavailable(_))
    }

    #[must_use]
    pub fn is_protocol(&self) -> bool {
        matches!(self, Self::Protocol(_))
    }
}

impl fmt::Display for EmbeddingServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(message) => write!(f, "embedding service unavailable: {message}"),
            Self::Protocol(message) => write!(f, "embedding protocol error: {message}"),
        }
    }
}

impl std::error::Error for EmbeddingServiceError {}

impl From<ProjectionIntegrityError> for EmbeddingServiceError {
    fn from(error: ProjectionIntegrityError) -> Self {
        EmbeddingServiceError::protocol(error.0)
    }
}

/// Minimal response surface required by the remote embedding adapters.
pub trait HttpResponse {
    fn status(&self) -> u16;
    fn read(&self) -> Result<Vec<u8>, io::Error>;
}

/// Injectable HTTP opener used by production and deterministic tests.
pub trait UrlOpener: Send + Sync {
    fn open(
        &self,
        url: &str,
        timeout_seconds: f64,
    ) -> Result<Box<dyn HttpResponse>, EmbeddingServiceError>;
}

/// Transport limits and authentication for one embedding service.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct EmbeddingServiceSettings {
    pub url: String,
    pub token: Option<String>,
    pub timeout_seconds: f64,
    pub max_request_bytes: usize,
    pub expected_profile_fingerprint: Option<String>,
    pub allowed_hosts: Vec<String>,
}

fn sha256_hex(bytes: &[u8]) -> String {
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

/// Resolves a source unit into asset bytes (re-exported trait from projection contracts).
pub use crate::multimodal_projection::AssetResolver as _AssetResolverUnused;

/// Remote encoder backed by the external multimodal HTTP service.
pub struct RemoteMultimodalEncoder {
    profile: MultimodalEmbeddingProfile,
    settings: EmbeddingServiceSettings,
    opener: Box<dyn UrlOpener>,
}

impl RemoteMultimodalEncoder {
    pub fn new(
        profile: MultimodalEmbeddingProfile,
        settings: EmbeddingServiceSettings,
        opener: impl UrlOpener + 'static,
    ) -> Result<Self, EmbeddingServiceError> {
        let EmbeddingServiceSettings {
            url,
            timeout_seconds,
            max_request_bytes,
            allowed_hosts,
            ..
        } = &settings;
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return Err(EmbeddingServiceError::protocol(
                "embedding service URL must use HTTP(S)".to_string(),
            ));
        }
        if *timeout_seconds <= 0.0 || *max_request_bytes == 0 {
            return Err(EmbeddingServiceError::protocol(
                "embedding service limits must be positive".to_string(),
            ));
        }
        let hostname = url
            .strip_prefix("http://")
            .or_else(|| url.strip_prefix("https://"))
            .and_then(|rest| rest.split('/').next())
            .unwrap_or("")
            .to_lowercase();
        if !allowed_hosts.is_empty()
            && !allowed_hosts
                .iter()
                .any(|host| host.to_lowercase() == hostname)
        {
            return Err(EmbeddingServiceError::protocol(format!(
                "embedding service host {hostname:?} is not allowlisted"
            )));
        }
        Ok(Self {
            profile,
            settings,
            opener: Box::new(opener),
        })
    }

    fn _request(
        &self,
        operation: &str,
        items: Vec<Map<String, Value>>,
    ) -> Result<Vec<EmbeddingSet>, EmbeddingServiceError> {
        let mut body = Map::new();
        body.insert(
            "contract_version".to_string(),
            Value::from(CONTRACT_VERSION),
        );
        body.insert(
            "request_id".to_string(),
            Value::from(uuid::Uuid::new_v4().to_string()),
        );
        body.insert("operation".to_string(), Value::from(operation.to_string()));
        body.insert(
            "profile_fingerprint".to_string(),
            Value::from(self.profile.fingerprint()),
        );
        body.insert(
            "items".to_string(),
            Value::Array(items.clone().into_iter().map(Value::Object).collect()),
        );

        let payload = serde_json::to_vec(&body)
            .map_err(|e| EmbeddingServiceError::protocol(e.to_string()))?;
        if payload.len() > self.settings.max_request_bytes {
            return Err(EmbeddingServiceError::protocol(
                "request too large".to_string(),
            ));
        }

        let response = self
            .opener
            .open(&self.settings.url, self.settings.timeout_seconds)?;
        let status = response.status();
        let raw = response
            .read()
            .map_err(|e| EmbeddingServiceError::unavailable(e.to_string()))?;

        if status == 408 || status == 425 || status == 429 || status >= 500 {
            return Err(EmbeddingServiceError::unavailable(format!(
                "embedding service HTTP {status}"
            )));
        }
        if status >= 400 {
            return Err(EmbeddingServiceError::protocol(format!(
                "embedding service HTTP {status}"
            )));
        }

        let result: Value = serde_json::from_slice(&raw).map_err(|_| {
            EmbeddingServiceError::protocol("embedding service returned invalid JSON".to_string())
        })?;
        let object = result.as_object().ok_or_else(|| {
            EmbeddingServiceError::protocol("embedding response must be an object".to_string())
        })?;

        if object.get("contract_version").and_then(Value::as_str) != Some(CONTRACT_VERSION) {
            return Err(EmbeddingServiceError::protocol(
                "embedding contract version mismatch".to_string(),
            ));
        }
        let profile_payload = object
            .get("profile")
            .and_then(Value::as_object)
            .cloned()
            .ok_or_else(|| {
                EmbeddingServiceError::protocol("embedding response omitted profile".to_string())
            })?;
        let returned_fingerprint = profile_payload
            .get("fingerprint")
            .and_then(Value::as_str)
            .unwrap_or("");
        if returned_fingerprint != self.profile.fingerprint() {
            return Err(EmbeddingServiceError::protocol(
                "embedding profile fingerprint mismatch".to_string(),
            ));
        }
        if let Some(expected) = &self.settings.expected_profile_fingerprint {
            if returned_fingerprint != expected.as_str() {
                return Err(EmbeddingServiceError::protocol(
                    "embedding expected profile fingerprint mismatch".to_string(),
                ));
            }
        }
        let raw_results = object
            .get("results")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                EmbeddingServiceError::protocol(
                    "embedding response results must be a sequence".to_string(),
                )
            })?;
        let expected_ids: Vec<String> = items
            .iter()
            .map(|item| {
                item.get("item_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            })
            .collect();
        if raw_results.len() != expected_ids.len() {
            return Err(EmbeddingServiceError::protocol(
                "embedding response count does not match request".to_string(),
            ));
        }
        let mut vectors = Vec::with_capacity(raw_results.len());
        for (expected_id, raw_item) in expected_ids.iter().zip(raw_results) {
            let item = raw_item.as_object().ok_or_else(|| {
                EmbeddingServiceError::protocol(format!(
                    "embedding response changed item identity for {expected_id}"
                ))
            })?;
            if item.get("item_id").and_then(Value::as_str) != Some(expected_id.as_str()) {
                return Err(EmbeddingServiceError::protocol(format!(
                    "embedding response changed item ordering for {expected_id}"
                )));
            }
            let raw_vectors = item
                .get("vectors")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    EmbeddingServiceError::protocol(format!(
                        "invalid embedding vector for item {expected_id}"
                    ))
                })?;
            let normalized = normalise_embedding_set(raw_vectors, self.profile.dimension)?;
            vectors.push(EmbeddingSet {
                view_id: expected_id.clone(),
                profile_fingerprint: self.profile.fingerprint(),
                vectors: normalized,
            });
        }
        Ok(vectors)
    }
}

fn item_payload(
    unit: &MultimodalSourceUnit,
    resolver: Option<&dyn AssetResolver>,
) -> Result<Map<String, Value>, ProjectionIntegrityError> {
    let mut item = Map::new();
    item.insert("item_id".to_string(), Value::from(unit.view_id.clone()));
    item.insert("modality".to_string(), Value::from(unit.modality.as_str()));
    if let Some(text) = &unit.text {
        item.insert("text".to_string(), Value::from(text.clone()));
    }
    if let Some(content_ref) = &unit.content_ref {
        let _ = content_ref;
        let raw = match resolver {
            Some(resolver) => resolver.resolve(unit)?,
            None => {
                return Err(ProjectionIntegrityError(format!(
                    "asset resolver is required for remote unit {}",
                    unit.view_id
                )))
            }
        };
        let digest = sha256_hex(&raw);
        if let Some(expected) = &unit.asset_sha256 {
            if expected.to_lowercase() != digest {
                return Err(ProjectionIntegrityError(format!(
                    "asset hash mismatch for {}: expected {}, got {}",
                    unit.view_id, expected, digest
                )));
            }
        }
        let content_type = unit
            .metadata
            .get("content_type")
            .cloned()
            .unwrap_or_else(|| {
                if matches!(unit.modality, SourceModality::Image) {
                    Value::from("image/png")
                } else {
                    Value::from("application/octet-stream")
                }
            });
        item.insert(
            "asset".to_string(),
            Value::Object(Map::from_iter([
                ("content_type".to_string(), content_type),
                ("sha256".to_string(), Value::from(digest)),
                ("data_base64".to_string(), Value::from(base64_encode(&raw))),
            ])),
        );
    }
    Ok(item)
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

impl MultimodalEncoder for RemoteMultimodalEncoder {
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
        let items: Vec<Map<String, Value>> = queries
            .iter()
            .enumerate()
            .map(|(index, query)| {
                Map::from_iter([
                    ("item_id".to_string(), Value::from(format!("query-{index}"))),
                    ("modality".to_string(), Value::from("text")),
                    ("text".to_string(), Value::from(query.clone())),
                ])
            })
            .collect();
        self._request("query", items)
            .map_err(|error| ProjectionIntegrityError(error.to_string()))
    }

    fn encode_documents(
        &self,
        units: &[MultimodalSourceUnit],
        resolver: Option<&dyn AssetResolver>,
    ) -> Result<Vec<Vec<Vec<f64>>>, ProjectionIntegrityError> {
        let items: Result<Vec<_>, _> = units
            .iter()
            .map(|unit| item_payload(unit, resolver))
            .collect();
        let items = items?;
        self._request("document", items)
            .map(|sets| sets.into_iter().map(|set| set.vectors).collect())
            .map_err(|error| ProjectionIntegrityError(error.to_string()))
    }
}

impl MultimodalImageQueryEncoder for RemoteMultimodalEncoder {
    fn profile(&self) -> &MultimodalEmbeddingProfile {
        &self.profile
    }

    fn encode_image_queries(
        &self,
        images: &[&dyn std::any::Any],
    ) -> Result<Vec<EmbeddingSet>, ProjectionIntegrityError> {
        let items: Vec<Map<String, Value>> = images
            .iter()
            .enumerate()
            .map(|(index, image)| {
                let image: &dyn std::any::Any = *image;
                let raw = downcast_asset(image);
                let digest = sha256_hex(&raw);
                Map::from_iter([
                    (
                        "item_id".to_string(),
                        Value::from(format!("image-query-{index}")),
                    ),
                    ("modality".to_string(), Value::from("image")),
                    (
                        "asset".to_string(),
                        Value::Object(Map::from_iter([
                            ("content_type".to_string(), Value::from("image/png")),
                            ("sha256".to_string(), Value::from(digest)),
                            ("data_base64".to_string(), Value::from(base64_encode(&raw))),
                        ])),
                    ),
                ])
            })
            .collect();
        self._request("query", items)
            .map_err(|error| ProjectionIntegrityError(error.to_string()))
    }
}
