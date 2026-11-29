//! vLLM multimodal chat embeddings adapter.
//!
//! Mirrors Python contract src/kogwistar_llm_wiki/embeddings/vllm_remote.py.
//! vLLM performs inference only; LLM-Wiki owns source resolution, asset hashing,
//! profile identity, and projection persistence.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fmt;
use std::io;

use crate::embeddings::multimodal_remote::{EmbeddingServiceError, HttpResponse, UrlOpener};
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
