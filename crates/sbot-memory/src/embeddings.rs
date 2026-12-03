//! Embedding providers, quality levels and model manifests (M1-H12).
//!
//! SBOT ships a deterministic, fully offline hashing fallback so remember/
//! recall works without downloading a model. It is not a semantic model: it
//! hashes multilingual character 2..4-grams into signed buckets, which gives
//! stable lexical similarity across languages but not the quality of a trained
//! encoder.
//!
//! The two quality levels intentionally use distinct model ids and dimensions:
//!
//! | Quality | Offline fallback id       | Dim |
//! |---------|---------------------------|-----|
//! | `low`   | `hash-multilingual-384`   | 384 |
//! | `high`  | `hash-multilingual-512`   | 512 |
//!
//! A real provider can implement [`EmbeddingProvider`] behind the same trait and
//! supply the corresponding [`ModelManifest`]: `multilingual-e5-small`
//! (384-dim, `low`) and `Qwen3-Embedding-0.6B` (MRL 512-dim, `high`). Model
//! files are downloaded separately, then checked with [`verify_model_file`]
//! before loading; the fallback itself needs no network and no files.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use sbot_store::StoreError;

/// Errors surfaced by vector recall, embedding and model management.
#[derive(Debug, Error)]
pub enum VectorError {
    #[error("vector store error: {0}")]
    Store(#[from] StoreError),
    #[error("embedding io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("embedding provider failed: {0}")]
    Provider(String),
    #[error("invalid embedding vector: {0}")]
    InvalidVector(String),
    #[error("invalid model manifest: {0}")]
    Manifest(String),
    #[error("model checksum mismatch for {path}: expected {expected}, got {actual}")]
    ChecksumMismatch {
        path: String,
        expected: String,
        actual: String,
    },
    #[error("model size mismatch for {path}: expected {expected} bytes, got {actual}")]
    SizeMismatch {
        path: String,
        expected: u64,
        actual: u64,
    },
    #[error("no embedding provider is available for model `{0}`")]
    ProviderUnavailable(String),
    #[error("workspace `{0}` has no previous embedding model with vectors to roll back to")]
    NoRollbackTarget(String),
}

/// User-visible embedding quality level.
///
/// The level selects the offline fallback dimension/model id. A real provider
/// maps the same levels to `multilingual-e5-small` and
/// `Qwen3-Embedding-0.6B` while keeping the trait and switching flow unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EmbeddingQuality {
    #[default]
    Low,
    High,
}

impl EmbeddingQuality {
    /// Model id used by the deterministic offline fallback for this level.
    pub const fn model_id(self) -> &'static str {
        match self {
            Self::Low => "hash-multilingual-384",
            Self::High => "hash-multilingual-512",
        }
    }

    /// Vector dimension for this level.
    pub const fn dim(self) -> usize {
        match self {
            Self::Low => 384,
            Self::High => 512,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::High => "high",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        match value {
            "low" => Some(Self::Low),
            "high" => Some(Self::High),
            _ => None,
        }
    }

    /// Trained model usually paired with this level by a real provider.
    pub const fn recommended_model(self) -> &'static str {
        match self {
            Self::Low => "multilingual-e5-small",
            Self::High => "Qwen3-Embedding-0.6B",
        }
    }
}

/// Metadata describing an embedding model file or provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelManifest {
    pub id: String,
    pub dim: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
}

impl ModelManifest {
    pub fn new(id: impl Into<String>, dim: usize) -> Self {
        Self {
            id: id.into(),
            dim,
            source_url: None,
            sha256: None,
            size_bytes: None,
        }
    }
}

/// Result of hashing a local model file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFileCheck {
    pub sha256: String,
    pub size_bytes: u64,
}

/// Verify a downloaded model file against a manifest.
///
/// The file is hashed with SHA-256 in a streaming fashion. A manifest without
/// `sha256` cannot be verified and is rejected rather than silently trusted.
/// When `size_bytes` is present it must match before the digest is compared.
pub fn verify_model_file(
    path: impl AsRef<Path>,
    manifest: &ModelManifest,
) -> Result<ModelFileCheck, VectorError> {
    let path = path.as_ref();
    let expected_sha = manifest
        .sha256
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            VectorError::Manifest(format!(
                "manifest `{}` has no sha256 to verify against",
                manifest.id
            ))
        })?;

    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut size_bytes = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        size_bytes = size_bytes.saturating_add(read as u64);
    }
    let actual = hex::encode(hasher.finalize());

    if let Some(expected) = manifest.size_bytes
        && expected != size_bytes
    {
        return Err(VectorError::SizeMismatch {
            path: path.display().to_string(),
            expected,
            actual: size_bytes,
        });
    }
    if !actual.eq_ignore_ascii_case(expected_sha) {
        return Err(VectorError::ChecksumMismatch {
            path: path.display().to_string(),
            expected: expected_sha.to_owned(),
            actual,
        });
    }
    Ok(ModelFileCheck {
        sha256: actual,
        size_bytes,
    })
}

/// Async embedding port.
///
/// `embed` receives a batch of documents (title + content for memories, one
/// element for a query) and returns one vector per input, all of the manifest
/// dimension. Implementations must be deterministic for a given input/model
/// version and must not perform network I/O unless the user explicitly selected
/// a cloud provider.
#[async_trait]
pub trait EmbeddingProvider: Send + Sync {
    fn manifest(&self) -> ModelManifest;

    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, VectorError>;

    /// Build a provider for another quality level.
    ///
    /// Offline hashing providers can always answer; real model providers may
    /// return `None` when the requested model is not downloaded/available.
    fn provider_for_quality(
        &self,
        _quality: EmbeddingQuality,
    ) -> Option<Arc<dyn EmbeddingProvider>> {
        None
    }
}

/// Deterministic offline hashing provider.
///
/// Lowercases the input, hashes every character 2..4-gram into a signed bucket
/// of `dim` components and L2-normalizes the result. Texts shorter than two
/// characters fall back to single-character buckets; an empty or all-whitespace
/// text maps to a fixed unit vector so the output is always normalized.
#[derive(Debug, Clone, Copy)]
pub struct HashingEmbeddingProvider {
    quality: EmbeddingQuality,
}

impl HashingEmbeddingProvider {
    pub const fn new(quality: EmbeddingQuality) -> Self {
        Self { quality }
    }

    pub const fn quality(&self) -> EmbeddingQuality {
        self.quality
    }

    fn embed_one(&self, text: &str) -> Vec<f32> {
        let dim = self.quality.dim();
        let chars: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
        let mut vector = vec![0.0_f32; dim];
        let mut hashed = false;

        for n in 2..=4_usize {
            if chars.len() < n {
                continue;
            }
            for window in chars.windows(n) {
                if window.iter().all(|ch| ch.is_whitespace()) {
                    continue;
                }
                add_gram(&mut vector, n as u8, window);
                hashed = true;
            }
        }
        if !hashed {
            for ch in &chars {
                if ch.is_whitespace() {
                    continue;
                }
                add_gram(&mut vector, 1, std::slice::from_ref(ch));
                hashed = true;
            }
        }
        if hashed {
            l2_normalize(&mut vector);
        } else {
            vector[0] = 1.0;
        }
        vector
    }
}

#[async_trait]
impl EmbeddingProvider for HashingEmbeddingProvider {
    fn manifest(&self) -> ModelManifest {
        ModelManifest::new(self.quality.model_id(), self.quality.dim())
    }

    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, VectorError> {
        Ok(texts.iter().map(|text| self.embed_one(text)).collect())
    }

    fn provider_for_quality(
        &self,
        quality: EmbeddingQuality,
    ) -> Option<Arc<dyn EmbeddingProvider>> {
        Some(Arc::new(Self::new(quality)))
    }
}

fn add_gram(vector: &mut [f32], tag: u8, gram: &[char]) {
    let mut hasher = Fnv1a::new();
    hasher.write(&[tag]);
    for ch in gram {
        let mut buffer = [0_u8; 4];
        hasher.write(ch.encode_utf8(&mut buffer).as_bytes());
        // A separator keeps `ab` + `c` distinct from `a` + `bc` windows.
        hasher.write(&[0]);
    }
    let hash = hasher.finish();
    let index = (hash as usize) % vector.len();
    if hash >> 63 == 0 {
        vector[index] += 1.0;
    } else {
        vector[index] -= 1.0;
    }
}

fn l2_normalize(vector: &mut [f32]) {
    let norm = vector.iter().map(|value| value * value).sum::<f32>().sqrt();
    if norm > f32::EPSILON {
        for value in vector.iter_mut() {
            *value /= norm;
        }
    } else {
        // Cancellation can only occur from hash collisions; stay normalized.
        vector.fill(0.0);
        vector[0] = 1.0;
    }
}

struct Fnv1a(u64);

impl Fnv1a {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;

    fn new() -> Self {
        Self(Self::OFFSET)
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(Self::PRIME);
        }
    }

    fn finish(self) -> u64 {
        self.0
    }
}
