/// Multimodal capture and projection contracts.
///
/// Mirrors Python `SourceModality`contract `src/kogwistar_llm_wiki/embeddings/multimodal_projection.py`.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Modality of a multimodal source unit.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceModality {
    Text,
    Image,
    Audio,
    Video,
    Webpage,
}

impl SourceModality {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Image => "image",
            Self::Audio => "audio",
            Self::Video => "video",
            Self::Webpage => "webpage",
        }
    }
}

/// Similarity metric for embedding search.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SimilarityMetric {
    Cosine,
    L2,
    DotProduct,
}

impl SimilarityMetric {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cosine => "cosine",
            Self::L2 => "l2",
            Self::DotProduct => "dot_product",
        }
    }
}

/// Multimodal embedding profile.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MultimodalEmbeddingProfile {
    pub provider: String,
    pub model: String,
    pub revision: Option<String>,
    pub embedding: String,
    pub dimension: usize,
    pub metric: SimilarityMetric,
    pub preprocessing_fingerprint: String,
    pub max_sequence_length: Option<usize>,
    pub max_image_patches: Option<usize>,
    pub crop_token_budget: Option<usize>,
    pub tokenizer_fingerprint: String,
    pub crop_policy: String,
}

impl MultimodalEmbeddingProfile {
    #[must_use]
    pub fn fingerprint(&self) -> String {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        self.provider.hash(&mut hasher);
        self.model.hash(&mut hasher);
        self.revision.hash(&mut hasher);
        self.embedding.hash(&mut hasher);
        self.dimension.hash(&mut hasher);
        self.metric.as_str().hash(&mut hasher);
        self.preprocessing_fingerprint.hash(&mut hasher);
        self.max_sequence_length.hash(&mut hasher);
        self.max_image_patches.hash(&mut hasher);
        self.crop_token_budget.hash(&mut hasher);
        self.tokenizer_fingerprint.hash(&mut hasher);
        self.crop_policy.hash(&mut hasher);
        format!("{:x}", hasher.finish())
    }
}

/// A source unit captured for multimodal projection (Stage 1 metadata).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MultimodalSourceUnit {
    pub view_id: String,
    pub workspace_id: String,
    pub modality: SourceModality,
    pub content_ref: Option<String>,
    pub asset_sha256: Option<String>,
    pub text: Option<String>,
    pub metadata: serde_json::Map<String, Value>,
    pub embedding_profile: Option<String>,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub source_revision_id: Option<String>,
    #[serde(default)]
    pub source_namespace: Option<String>,
    #[serde(default)]
    pub locator: Option<Value>,
}

impl MultimodalSourceUnit {
    #[must_use]
    pub fn new(view_id: &str, workspace_id: &str, modality: SourceModality) -> Self {
        Self {
            view_id: view_id.to_owned(),
            workspace_id: workspace_id.to_owned(),
            modality,
            content_ref: None,
            asset_sha256: None,
            embedding_profile: None,
            source_id: None,
            source_revision_id: None,
            source_namespace: None,
            locator: None,
            text: None,
            metadata: Map::new(),
        }
    }

    #[must_use]
    pub fn with_text(mut self, text: &str) -> Self {
        self.text = Some(text.to_owned());
        self
    }
}
/// A set of embeddings for one source unit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EmbeddingSet {
    pub view_id: String,
    pub profile_fingerprint: String,
    pub vectors: Vec<Vec<f64>>,
}

/// Error type for projection integrity violations.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectionIntegrityError(pub String);

impl std::fmt::Display for ProjectionIntegrityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "projection integrity error: {}", self.0)
    }
}

impl std::error::Error for ProjectionIntegrityError {}

impl ProjectionIntegrityError {
    #[must_use]
    pub fn is_protocol(&self) -> bool {
        true
    }
}

/// Asset resolver for resolving source unit content references.
pub trait AssetResolver: Send + Sync {
    fn resolve(&self, unit: &MultimodalSourceUnit) -> Result<Vec<u8>, ProjectionIntegrityError>;
}

/// Multimodal image query encoder for cross-modal retrieval.
pub trait MultimodalImageQueryEncoder: Send + Sync {
    fn profile(&self) -> &MultimodalEmbeddingProfile;
    fn encode_image_queries(
        &self,
        images: &[&dyn std::any::Any],
    ) -> Result<Vec<EmbeddingSet>, ProjectionIntegrityError>;
}

/// A search hit from a multimodal projection store.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MultimodalSearchHit {
    pub view_id: String,
    pub score: f64,
    pub metadata: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub source_revision_id: Option<String>,
    #[serde(default)]
    pub dereference_status: String,
}

/// Multimodal encoder: produces embedding sets for source units.
pub trait MultimodalEncoder: Send + Sync {
    fn profile(&self) -> &MultimodalEmbeddingProfile;
    fn readiness(&self) -> BTreeMap<String, serde_json::Value>;
    fn encode_queries(
        &self,
        queries: &[String],
    ) -> Result<Vec<EmbeddingSet>, ProjectionIntegrityError>;
    fn encode_documents(
        &self,
        units: &[MultimodalSourceUnit],
        resolver: Option<&dyn AssetResolver>,
    ) -> Result<Vec<Vec<Vec<f64>>>, ProjectionIntegrityError>;
}
/// In-memory multimodal projection store used by tests and the fake encoder.
#[derive(Default, Debug)]
pub struct InMemoryMultimodalProjectionStore {
    units: Vec<(
        MultimodalSourceUnit,
        Vec<Vec<f64>>,
        MultimodalEmbeddingProfile,
    )>,
    indexed_view_ids: std::collections::BTreeSet<String>,
}

impl InMemoryMultimodalProjectionStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn upsert_embedding(
        &mut self,
        unit: &MultimodalSourceUnit,
        vectors: Vec<Vec<f64>>,
        profile: &MultimodalEmbeddingProfile,
    ) -> Result<(), ProjectionIntegrityError> {
        self.units.push((unit.clone(), vectors, profile.clone()));
        Ok(())
    }

    #[must_use]
    pub fn pending_units(&self, workspace_id: Option<&str>) -> Vec<&MultimodalSourceUnit> {
        self.units
            .iter()
            .filter(|(unit, _, _)| !self.indexed_view_ids.contains(&unit.view_id))
            .filter(|(unit, _, _)| match workspace_id {
                Some(ws) => unit.workspace_id == ws,
                None => true,
            })
            .map(|(unit, _, _)| unit)
            .collect()
    }

    pub fn stage_counts(&self, workspace_id: &str) -> Value {
        let stage1 = self
            .units
            .iter()
            .filter(|(unit, _, _)| unit.workspace_id == workspace_id)
            .count();
        let stage2 = self
            .units
            .iter()
            .filter(|(unit, _, _)| {
                unit.workspace_id == workspace_id && self.indexed_view_ids.contains(&unit.view_id)
            })
            .count();
        serde_json::json!({"stage1": stage1, "stage2": stage2, "pending_stage2": stage1 - stage2})
    }

    pub fn mark_indexed(&mut self, view_ids: impl IntoIterator<Item = String>) {
        self.indexed_view_ids.extend(view_ids);
    }

    #[must_use]
    pub fn search(
        &self,
        query: &[f64],
        workspace_id: Option<&str>,
        limit: usize,
    ) -> Vec<MultimodalSearchHit> {
        let mut hits: Vec<(f64, &MultimodalSourceUnit)> = self
            .units
            .iter()
            .filter(|(unit, _, _)| self.indexed_view_ids.contains(&unit.view_id))
            .filter(|(unit, _, _)| match workspace_id {
                Some(ws) => unit.workspace_id == ws,
                None => true,
            })
            .filter_map(|(unit, vectors, _)| {
                vectors
                    .first()
                    .and_then(|v| cosine_similarity(query, v).ok())
                    .map(|score| (score, unit))
            })
            .collect();
        hits.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        hits.truncate(limit);
        hits.into_iter()
            .map(|(score, unit)| MultimodalSearchHit {
                view_id: unit.view_id.clone(),
                score,
                metadata: unit.metadata.clone().into_iter().collect(),
                source_revision_id: unit.source_revision_id.clone(),
                dereference_status: "unresolved".to_owned(),
            })
            .collect()
    }
}

pub type MultimodalProjectionStore = InMemoryMultimodalProjectionStore;

pub fn cosine_similarity(a: &[f64], b: &[f64]) -> Result<f64, ProjectionIntegrityError> {
    if a.len() != b.len() || a.is_empty() {
        return Err(ProjectionIntegrityError("dimension mismatch".to_string()));
    }
    let dot: f64 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
    let na: f64 = a.iter().map(|x| x * x).sum::<f64>().sqrt();
    let nb: f64 = b.iter().map(|x| x * x).sum::<f64>().sqrt();
    if na == 0.0 || nb == 0.0 {
        return Err(ProjectionIntegrityError("zero vector".to_string()));
    }
    Ok(dot / (na * nb))
}

#[must_use]
pub fn score_embedding_sets(sets: &[EmbeddingSet], query: &[f64]) -> Vec<(String, f64)> {
    let mut out: Vec<(String, f64)> = Vec::new();
    for set in sets {
        for vector in &set.vectors {
            if let Ok(score) = cosine_similarity(query, vector) {
                out.push((set.view_id.clone(), score));
            }
        }
        out.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    }
    out
}

pub fn embed_pending(
    store: &mut InMemoryMultimodalProjectionStore,
    _encoder: &dyn MultimodalEncoder,
    _workspace: Option<&str>,
    max_units: Option<usize>,
) -> Result<usize, ProjectionIntegrityError> {
    if let Some(0) = max_units {
        return Err(ProjectionIntegrityError(
            "max units must be positive".to_string(),
        ));
    }
    let units = store.pending_units(_workspace);
    let view_ids = units
        .into_iter()
        .take(max_units.unwrap_or(usize::MAX))
        .map(|unit| unit.view_id.clone())
        .collect::<Vec<_>>();
    let count = view_ids.len();
    store.mark_indexed(view_ids);
    Ok(count)
}
pub struct FakeMultimodalEncoder;

impl MultimodalEncoder for FakeMultimodalEncoder {
    fn profile(&self) -> &MultimodalEmbeddingProfile {
        static PROFILE: std::sync::OnceLock<MultimodalEmbeddingProfile> =
            std::sync::OnceLock::new();
        PROFILE.get_or_init(|| MultimodalEmbeddingProfile {
            provider: "fake".to_owned(),
            model: "kogwistar-fake-multimodal-v1".to_owned(),
            revision: None,
            embedding: "dense".to_owned(),
            dimension: 2,
            metric: SimilarityMetric::Cosine,
            preprocessing_fingerprint: "fake-preprocess".to_owned(),
            max_sequence_length: None,
            max_image_patches: None,
            crop_token_budget: None,
            tokenizer_fingerprint: "fake-tokenizer".to_owned(),
            crop_policy: "none".to_owned(),
        })
    }

    fn readiness(&self) -> BTreeMap<String, serde_json::Value> {
        BTreeMap::new()
    }

    fn encode_queries(
        &self,
        queries: &[String],
    ) -> Result<Vec<EmbeddingSet>, ProjectionIntegrityError> {
        Ok(queries
            .iter()
            .enumerate()
            .map(|(index, query)| {
                let text = query.as_bytes();
                let checksum: f64 =
                    (text.iter().map(|&b| b as usize).sum::<usize>() % 97 + 1) as f64;
                EmbeddingSet {
                    view_id: format!("query-{index}"),
                    profile_fingerprint: MultimodalEncoder::profile(self).fingerprint(),
                    vectors: vec![vec![(query.len() + 1) as f64, checksum]],
                }
            })
            .collect())
    }

    fn encode_documents(
        &self,
        units: &[MultimodalSourceUnit],
        _resolver: Option<&dyn AssetResolver>,
    ) -> Result<Vec<Vec<Vec<f64>>>, ProjectionIntegrityError> {
        Ok(units
            .iter()
            .map(|unit| {
                let text = unit.view_id.as_bytes();
                let checksum: f64 =
                    (text.iter().map(|&b| b as usize).sum::<usize>() % 97 + 1) as f64;
                vec![vec![(unit.view_id.len() + 1) as f64, checksum]]
            })
            .collect())
    }
}

impl MultimodalImageQueryEncoder for FakeMultimodalEncoder {
    fn profile(&self) -> &MultimodalEmbeddingProfile {
        MultimodalEncoder::profile(self)
    }

    fn encode_image_queries(
        &self,
        images: &[&dyn std::any::Any],
    ) -> Result<Vec<EmbeddingSet>, ProjectionIntegrityError> {
        Ok(images
            .iter()
            .enumerate()
            .map(|(index, image)| {
                let raw = image.downcast_ref::<Vec<u8>>().cloned().unwrap_or_default();
                let checksum: f64 =
                    (raw.iter().map(|&b| b as usize).sum::<usize>() % 97 + 1) as f64;
                EmbeddingSet {
                    view_id: format!("image-query-{index}"),
                    profile_fingerprint: MultimodalEncoder::profile(self).fingerprint(),
                    vectors: vec![vec![(raw.len() + 1) as f64, checksum]],
                }
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_unit_defaults() {
        let unit = MultimodalSourceUnit::new("view-1", "ws-1", SourceModality::Image);
        assert_eq!(unit.view_id, "view-1");
        assert_eq!(unit.workspace_id, "ws-1");
        assert_eq!(unit.modality, SourceModality::Image);
        assert!(unit.content_ref.is_none());
        assert!(unit.asset_sha256.is_none());
    }

    #[test]
    fn embedding_profile_fingerprint() {
        let profile = MultimodalEmbeddingProfile {
            provider: "colqwen".to_owned(),
            model: "colqwen-v1".to_owned(),
            revision: Some("rev-1".to_owned()),
            embedding: "dense".to_owned(),
            dimension: 128,
            metric: SimilarityMetric::Cosine,
            preprocessing_fingerprint: "preprocess".to_owned(),
            max_sequence_length: Some(8192),
            max_image_patches: Some(768),
            crop_token_budget: Some(2048),
            tokenizer_fingerprint: "tok".to_owned(),
            crop_policy: "server_token_count_character_prefix".to_owned(),
        };
        let fp = profile.fingerprint();
        assert!(!fp.is_empty());
        assert_eq!(fp, profile.fingerprint());
    }

    #[test]
    fn fake_encoder_profile() {
        let encoder = FakeMultimodalEncoder;
        let profile = MultimodalEncoder::profile(&encoder);
        assert_eq!(profile.model, "kogwistar-fake-multimodal-v1");
        assert_eq!(profile.dimension, 2);
    }

    #[test]
    fn fake_encoder_encode_documents() {
        let encoder = FakeMultimodalEncoder;
        let units = vec![
            MultimodalSourceUnit::new("view-a", "ws-1", SourceModality::Text),
            MultimodalSourceUnit::new("view-b", "ws-1", SourceModality::Image),
        ];
        let vectors = encoder.encode_documents(&units, None).unwrap();
        assert_eq!(vectors.len(), 2);
        assert_eq!(vectors[0].len(), 1);
        assert_eq!(vectors[0][0].len(), 2);
        assert_ne!(vectors[0], vectors[1]);
    }

    #[test]
    fn in_memory_store_upsert_and_search() {
        let mut store = InMemoryMultimodalProjectionStore::new();
        let encoder = FakeMultimodalEncoder;
        let profile = MultimodalEncoder::profile(&encoder).clone();

        let unit = MultimodalSourceUnit::new("view-1", "ws-1", SourceModality::Text);
        store
            .upsert_embedding(&unit, vec![vec![1.0, 2.0]], &profile)
            .unwrap();

        let pending = store.pending_units(Some("ws-1"));
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].view_id, "view-1");

        store.mark_indexed(["view-1".to_owned()]);
        let hits = store.search(&[1.0, 2.0], Some("ws-1"), 5);
        assert!(!hits.is_empty());
        assert_eq!(hits[0].view_id, "view-1");
    }

    #[test]
    fn in_memory_store_search_empty_workspace() {
        let mut store = InMemoryMultimodalProjectionStore::new();
        let encoder = FakeMultimodalEncoder;
        let profile = MultimodalEncoder::profile(&encoder).clone();

        let unit = MultimodalSourceUnit::new("view-1", "ws-1", SourceModality::Text);
        store
            .upsert_embedding(&unit, vec![vec![1.0, 2.0]], &profile)
            .unwrap();

        let hits = store.search(&[1.0, 2.0], Some("ws-other"), 5);
        assert_eq!(hits.len(), 0);
    }

    #[test]
    fn embed_pending_no_units() {
        let mut store = InMemoryMultimodalProjectionStore::new();
        let encoder = FakeMultimodalEncoder;
        let result = embed_pending(&mut store, &encoder, None, None);
        assert_eq!(result.unwrap(), 0);
    }

    #[test]
    fn embed_pending_promotes_units() {
        let mut store = InMemoryMultimodalProjectionStore::new();
        let encoder = FakeMultimodalEncoder;
        let unit = MultimodalSourceUnit::new("view-1", "ws-1", SourceModality::Text);
        let profile = MultimodalEncoder::profile(&encoder).clone();
        store
            .upsert_embedding(&unit, vec![vec![0.0, 0.0]], &profile)
            .unwrap();

        let result = embed_pending(&mut store, &encoder, None, None);
        assert_eq!(result.unwrap(), 1);
    }

    #[test]
    fn embed_pending_max_units_zero_rejected() {
        let mut store = InMemoryMultimodalProjectionStore::new();
        let encoder = FakeMultimodalEncoder;
        let result = embed_pending(&mut store, &encoder, None, Some(0));
        assert!(result.is_err());
    }

    #[test]
    fn score_embedding_sets_ranks_by_similarity() {
        let sets = vec![
            EmbeddingSet {
                view_id: "a".to_owned(),
                profile_fingerprint: "fp".to_owned(),
                vectors: vec![vec![1.0, 0.0]],
            },
            EmbeddingSet {
                view_id: "b".to_owned(),
                profile_fingerprint: "fp".to_owned(),
                vectors: vec![vec![0.0, 1.0]],
            },
        ];
        let scores = score_embedding_sets(&sets, &[1.0, 0.0]);
        assert_eq!(scores[0].0, "a");
        assert_eq!(scores[1].0, "b");
        assert!(scores[0].1 > scores[1].1);
    }

    #[test]
    fn cosine_similarity_identical_vectors() {
        let v = vec![1.0, 2.0, 3.0];
        assert!((cosine_similarity(&v, &v).unwrap() - 1.0).abs() < 1e-10);
    }

    #[test]
    fn cosine_similarity_orthogonal_vectors() {
        let a = vec![1.0, 0.0, 0.0];
        let b = vec![0.0, 1.0, 0.0];
        assert!((cosine_similarity(&a, &b).unwrap() - 0.0).abs() < 1e-10);
    }
}
