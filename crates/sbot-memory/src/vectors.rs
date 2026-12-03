//! Vector recall, quality switching and hybrid BM25+vector search (M1-H12).
//!
//! Recall uses brute-force cosine similarity over the vectors stored in
//! SQLite. At M1 scale (tens of thousands of memories) this is fast enough and
//! keeps the storage dependency-free; an ANN index can replace the scan behind
//! the same service later.
//!
//! Quality switching follows MEMORY.md 10.7:
//!
//! 1. `set_quality` records the target model, marks the workspace rebuilding
//!    and starts a background job.
//! 2. The job embeds active, non-secret memories in batches of at most 32 and
//!    upserts vectors for the new model while the old model keeps serving.
//! 3. On success the workspace settings switch atomically and the old model
//!    becomes the rollback target. On failure the old model stays active and
//!    the status records `failed`.
//!
//! SQLite locks are only taken per batch/upsert, never while embedding.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;

use sbot_domain::{Memory, MemoryId, MemoryState, Sensitivity, WorkspaceId};
use sbot_store::{Store, VectorRecord};

use crate::embeddings::{EmbeddingProvider, EmbeddingQuality, VectorError};

/// Workspace setting holding the active embedding model id.
pub const ACTIVE_MODEL_KEY: &str = "memory.active_embedding_model";
/// Workspace setting holding the rollback embedding model id.
pub const PREVIOUS_MODEL_KEY: &str = "memory.previous_embedding_model";

/// Maximum number of memories embedded per provider call.
pub const EMBED_BATCH_SIZE: usize = 32;
const CANDIDATE_LIMIT: usize = 50;
const RRF_K: f32 = 60.0;

/// Lifecycle of the per-workspace vector index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VectorState {
    /// No active model; recall falls back to BM25.
    #[default]
    Idle,
    Rebuilding {
        done: usize,
        total: usize,
    },
    Ready,
    Failed {
        message: String,
    },
}

/// Snapshot returned by [`MemoryVectorService::status`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VectorStatus {
    pub active_model: Option<String>,
    pub previous_model: Option<String>,
    pub state: VectorState,
    pub dim: usize,
    pub vectors: u64,
}

/// Which retrieval channel produced a hybrid result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Fts,
    Vector,
    Both,
}

impl Source {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fts => "fts",
            Self::Vector => "vector",
            Self::Both => "both",
        }
    }
}

/// RRF-fused hybrid search result.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HybridResult {
    /// `(memory, rrf_score, source)` sorted best first.
    pub memories: Vec<(Memory, f32, Source)>,
    /// True when the vector channel was unavailable and only BM25 ran.
    pub degraded: bool,
}

/// Counts from one synchronous rebuild.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RebuildReport {
    pub model_id: String,
    pub total: usize,
    pub embedded: usize,
    pub skipped: usize,
    pub removed: usize,
}

/// Handle returned by [`MemoryVectorService::set_quality`].
///
/// The initial status is `rebuilding`; awaiting [`QualitySwitch::wait`] returns
/// the terminal status (`ready` or `failed`). Callers may instead poll
/// [`MemoryVectorService::status`].
#[derive(Debug)]
pub struct QualitySwitch {
    pub target_model: String,
    pub dim: usize,
    pub status: VectorStatus,
    completion: oneshot::Receiver<VectorStatus>,
}

impl QualitySwitch {
    pub async fn wait(self) -> VectorStatus {
        let Self {
            status, completion, ..
        } = self;
        completion.await.unwrap_or(status)
    }
}

/// Text embedded for a memory: title and content, matching the FTS projection.
pub fn memory_embedding_text(memory: &Memory) -> String {
    format!("{}\n{}", memory.title, memory.content)
}

/// Stable content hash used to skip unchanged vectors during rebuilds.
pub fn memory_content_hash(memory: &Memory) -> String {
    let text = memory_embedding_text(memory);
    hex::encode(Sha256::digest(text.as_bytes()))
}

/// Map a known offline fallback model id back to its quality level.
pub fn quality_for_model_id(model_id: &str) -> Option<EmbeddingQuality> {
    if model_id == EmbeddingQuality::Low.model_id() {
        Some(EmbeddingQuality::Low)
    } else if model_id == EmbeddingQuality::High.model_id() {
        Some(EmbeddingQuality::High)
    } else {
        None
    }
}

#[derive(Clone)]
struct PendingTarget {
    provider: Arc<dyn EmbeddingProvider>,
    model_id: String,
    dim: usize,
}

struct WorkspaceRuntime {
    state: VectorState,
    pending: Option<PendingTarget>,
    providers: HashMap<String, Arc<dyn EmbeddingProvider>>,
}

impl WorkspaceRuntime {
    fn new() -> Self {
        Self {
            state: VectorState::Idle,
            pending: None,
            providers: HashMap::new(),
        }
    }
}

/// Vector memory service over the SQLite store and an embedding provider.
#[derive(Clone)]
pub struct MemoryVectorService {
    store: Arc<Store>,
    provider: Arc<dyn EmbeddingProvider>,
    runtime: Arc<Mutex<HashMap<WorkspaceId, WorkspaceRuntime>>>,
    rebuild_lock: Arc<tokio::sync::Mutex<()>>,
}

impl MemoryVectorService {
    /// Build a service with one provider (its manifest is the initial model).
    pub fn new(store: Arc<Store>, provider: impl EmbeddingProvider + 'static) -> Self {
        Self::from_arc(store, Arc::new(provider))
    }

    /// Build a service from an already type-erased provider.
    pub fn from_arc(store: Arc<Store>, provider: Arc<dyn EmbeddingProvider>) -> Self {
        Self {
            store,
            provider,
            runtime: Arc::new(Mutex::new(HashMap::new())),
            rebuild_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    pub fn provider(&self) -> &Arc<dyn EmbeddingProvider> {
        &self.provider
    }

    fn runtime_with<T>(
        &self,
        workspace: WorkspaceId,
        f: impl FnOnce(&mut WorkspaceRuntime) -> T,
    ) -> T {
        let mut runtime = self.runtime.lock().unwrap();
        let entry = runtime
            .entry(workspace)
            .or_insert_with(WorkspaceRuntime::new);
        f(entry)
    }

    fn set_state(&self, workspace: WorkspaceId, state: VectorState) {
        self.runtime_with(workspace, |runtime| runtime.state = state);
    }

    fn state_snapshot(&self, workspace: WorkspaceId) -> Option<VectorState> {
        self.runtime
            .lock()
            .unwrap()
            .get(&workspace)
            .map(|runtime| runtime.state.clone())
    }

    fn set_pending(&self, workspace: WorkspaceId, target: PendingTarget) {
        self.runtime_with(workspace, |runtime| runtime.pending = Some(target));
    }

    fn take_pending(&self, workspace: WorkspaceId) -> Option<PendingTarget> {
        self.runtime_with(workspace, |runtime| runtime.pending.take())
    }

    fn register_provider(&self, workspace: WorkspaceId, provider: &Arc<dyn EmbeddingProvider>) {
        let manifest = provider.manifest();
        self.runtime_with(workspace, |runtime| {
            runtime.providers.insert(manifest.id, Arc::clone(provider));
        });
    }

    fn provider_for_model(
        &self,
        workspace: WorkspaceId,
        model_id: &str,
    ) -> Option<Arc<dyn EmbeddingProvider>> {
        if let Some(provider) = self
            .runtime
            .lock()
            .unwrap()
            .get(&workspace)
            .and_then(|runtime| runtime.providers.get(model_id).cloned())
        {
            return Some(provider);
        }
        if self.provider.manifest().id == model_id {
            return Some(Arc::clone(&self.provider));
        }
        let quality = quality_for_model_id(model_id)?;
        let provider = self.provider.provider_for_quality(quality)?;
        self.register_provider(workspace, &provider);
        Some(provider)
    }

    fn resolve_quality_provider(
        &self,
        quality: EmbeddingQuality,
    ) -> Result<Arc<dyn EmbeddingProvider>, VectorError> {
        let current = self.provider.manifest();
        let target = if current.id == quality.model_id() {
            Arc::clone(&self.provider)
        } else if let Some(provider) = self.provider.provider_for_quality(quality) {
            provider
        } else if current.dim == quality.dim() {
            // A real provider instantiated for this level without a factory.
            Arc::clone(&self.provider)
        } else {
            return Err(VectorError::ProviderUnavailable(
                quality.model_id().to_owned(),
            ));
        };
        if target.manifest().dim != quality.dim() {
            return Err(VectorError::InvalidVector(format!(
                "provider `{}` returned dim {} for {} quality, expected {}",
                target.manifest().id,
                target.manifest().dim,
                quality.as_str(),
                quality.dim()
            )));
        }
        Ok(target)
    }

    async fn read_models(
        &self,
        workspace: WorkspaceId,
    ) -> Result<(Option<String>, Option<String>), VectorError> {
        let settings = self.store.get_settings(workspace).await?;
        Ok((
            settings_string(settings.get(ACTIVE_MODEL_KEY)),
            settings_string(settings.get(PREVIOUS_MODEL_KEY)),
        ))
    }

    async fn write_models(
        &self,
        workspace: WorkspaceId,
        active: Option<&str>,
        previous: Option<&str>,
    ) -> Result<(), VectorError> {
        let mut settings = self.store.get_settings(workspace).await?;
        let object = settings
            .as_object_mut()
            .ok_or_else(|| VectorError::Provider("workspace settings is not an object".into()))?;
        object.insert(ACTIVE_MODEL_KEY.to_owned(), model_value(active));
        object.insert(PREVIOUS_MODEL_KEY.to_owned(), model_value(previous));
        self.store.set_settings(workspace, settings).await?;
        Ok(())
    }

    async fn eligible_memories(&self, workspace: WorkspaceId) -> Result<Vec<Memory>, VectorError> {
        let memories = self
            .store
            .list_memories(workspace, Some(MemoryState::Active))
            .await?;
        Ok(memories.into_iter().filter(is_vector_eligible).collect())
    }

    async fn model_dim(&self, workspace: WorkspaceId, model: &str) -> Result<usize, VectorError> {
        if let Some(quality) = quality_for_model_id(model) {
            return Ok(quality.dim());
        }
        if let Some(provider) = self.provider_for_model(workspace, model) {
            return Ok(provider.manifest().dim);
        }
        let first = self
            .store
            .list_memory_vectors(workspace, model, 1, 0)
            .await?;
        Ok(first.first().map(|record| record.dim).unwrap_or(0))
    }

    /// Current active/previous models, rebuild state, dimension and row count.
    ///
    /// This snapshot is infallible: when workspace settings cannot be read the
    /// state is reported as `failed` instead of surfacing a store error.
    pub async fn status(&self, workspace: WorkspaceId) -> VectorStatus {
        self.try_status(workspace)
            .await
            .unwrap_or_else(|err| VectorStatus {
                active_model: None,
                previous_model: None,
                state: VectorState::Failed {
                    message: err.to_string(),
                },
                dim: 0,
                vectors: 0,
            })
    }

    /// Fallible status snapshot for callers that need the underlying error.
    pub async fn try_status(&self, workspace: WorkspaceId) -> Result<VectorStatus, VectorError> {
        let (active_model, previous_model) = self.read_models(workspace).await?;
        let state = self.state_snapshot(workspace).unwrap_or_else(|| {
            if active_model.is_some() {
                VectorState::Ready
            } else {
                VectorState::Idle
            }
        });
        let (dim, vectors) = match active_model.as_deref() {
            Some(model) => (
                self.model_dim(workspace, model).await?,
                self.store.count_memory_vectors(workspace, model).await?,
            ),
            None => (0, 0),
        };
        Ok(VectorStatus {
            active_model,
            previous_model,
            state,
            dim,
            vectors,
        })
    }

    /// Start a background rebuild for `quality` and return a completion handle.
    ///
    /// The old model remains active until the new model's vectors are complete.
    /// Calling this while another rebuild runs for the same workspace replaces
    /// the pending target; the earlier task still finishes and may switch to
    /// its own target, so callers should serialize quality changes.
    pub async fn set_quality(
        &self,
        workspace: WorkspaceId,
        quality: EmbeddingQuality,
    ) -> Result<QualitySwitch, VectorError> {
        let target = self.resolve_quality_provider(quality)?;
        let manifest = target.manifest();
        let total = self.eligible_memories(workspace).await?.len();
        self.register_provider(workspace, &target);
        self.set_pending(
            workspace,
            PendingTarget {
                provider: Arc::clone(&target),
                model_id: manifest.id.clone(),
                dim: manifest.dim,
            },
        );
        self.set_state(workspace, VectorState::Rebuilding { done: 0, total });
        let status = self.try_status(workspace).await?;

        let (sender, completion) = oneshot::channel();
        let service = self.clone();
        tokio::spawn(async move {
            let _ = service.rebuild_now(workspace).await;
            let final_status = service.status(workspace).await;
            let _ = sender.send(final_status);
        });

        Ok(QualitySwitch {
            target_model: manifest.id,
            dim: manifest.dim,
            status,
            completion,
        })
    }

    /// Deterministic, synchronous quality switch (used by tests and callers
    /// that cannot run a background job).
    pub async fn set_quality_now(
        &self,
        workspace: WorkspaceId,
        quality: EmbeddingQuality,
    ) -> Result<RebuildReport, VectorError> {
        let target = self.resolve_quality_provider(quality)?;
        let manifest = target.manifest();
        self.register_provider(workspace, &target);
        self.set_pending(
            workspace,
            PendingTarget {
                provider: target,
                model_id: manifest.id,
                dim: manifest.dim,
            },
        );
        self.rebuild_now(workspace).await
    }

    /// Rebuild vectors synchronously.
    ///
    /// Uses the pending quality target when one was recorded, otherwise
    /// rebuilds the currently active model (or activates the provider's model
    /// when no model is active yet). On success the active model switches
    /// atomically; on failure the old model stays active and the state is
    /// `failed`. Rebuilds are serialized within the service, so a manual
    /// `rebuild_now` can safely follow `set_quality`.
    pub async fn rebuild_now(&self, workspace: WorkspaceId) -> Result<RebuildReport, VectorError> {
        let _rebuild_guard = self.rebuild_lock.lock().await;
        let pending = self.take_pending(workspace);
        let (active, _) = self.read_models(workspace).await?;
        let target = match pending {
            Some(target) => target,
            None => {
                let model_id = active
                    .clone()
                    .unwrap_or_else(|| self.provider.manifest().id);
                let provider = self
                    .provider_for_model(workspace, &model_id)
                    .ok_or_else(|| VectorError::ProviderUnavailable(model_id.clone()))?;
                let manifest = provider.manifest();
                PendingTarget {
                    provider,
                    model_id: manifest.id,
                    dim: manifest.dim,
                }
            }
        };
        self.register_provider(workspace, &target.provider);

        match self.rebuild_vectors(workspace, &target).await {
            Ok(report) => {
                if let Err(err) = self
                    .commit_active(workspace, &target, active.as_deref())
                    .await
                {
                    self.set_state(
                        workspace,
                        VectorState::Failed {
                            message: err.to_string(),
                        },
                    );
                    return Err(err);
                }
                self.set_state(workspace, VectorState::Ready);
                Ok(report)
            }
            Err(err) => {
                self.set_state(
                    workspace,
                    VectorState::Failed {
                        message: err.to_string(),
                    },
                );
                Err(err)
            }
        }
    }

    async fn commit_active(
        &self,
        workspace: WorkspaceId,
        target: &PendingTarget,
        old_active: Option<&str>,
    ) -> Result<(), VectorError> {
        let previous = old_active.filter(|model| *model != target.model_id);
        let previous = match previous {
            Some(model) => Some(model.to_owned()),
            None => self.read_models(workspace).await?.1,
        };
        self.write_models(workspace, Some(&target.model_id), previous.as_deref())
            .await
    }

    async fn rebuild_vectors(
        &self,
        workspace: WorkspaceId,
        target: &PendingTarget,
    ) -> Result<RebuildReport, VectorError> {
        let memories = self.eligible_memories(workspace).await?;
        let total = memories.len();
        self.set_state(workspace, VectorState::Rebuilding { done: 0, total });

        let existing = self
            .store
            .list_memory_vectors(workspace, &target.model_id, usize::MAX, 0)
            .await?;
        let existing: HashMap<MemoryId, VectorRecord> = existing
            .into_iter()
            .map(|record| (record.memory_id, record))
            .collect();
        let eligible: HashSet<MemoryId> = memories.iter().map(|memory| memory.id).collect();

        let mut changed = Vec::new();
        let mut skipped = 0;
        for memory in &memories {
            let hash = memory_content_hash(memory);
            match existing.get(&memory.id) {
                Some(record) if record.content_hash == hash && record.dim == target.dim => {
                    skipped += 1;
                }
                _ => changed.push(memory.clone()),
            }
        }

        let mut embedded = 0;
        for batch in changed.chunks(EMBED_BATCH_SIZE) {
            let texts: Vec<String> = batch.iter().map(memory_embedding_text).collect();
            // No SQLite lock is held while the provider runs.
            let vectors = target.provider.embed(&texts).await?;
            if vectors.len() != texts.len() {
                return Err(VectorError::InvalidVector(format!(
                    "provider returned {} vectors for {} texts",
                    vectors.len(),
                    texts.len()
                )));
            }
            for (memory, vector) in batch.iter().zip(vectors) {
                validate_embedding(&vector, target.dim)?;
                self.store
                    .upsert_memory_vector(VectorRecord {
                        memory_id: memory.id,
                        workspace_id: workspace,
                        model_id: target.model_id.clone(),
                        dim: target.dim,
                        content_hash: memory_content_hash(memory),
                        embedding: vector,
                        updated_at: Utc::now(),
                    })
                    .await?;
                embedded += 1;
            }
            self.set_state(
                workspace,
                VectorState::Rebuilding {
                    done: skipped + embedded,
                    total,
                },
            );
        }

        let mut removed = 0;
        for record in existing.values() {
            if !eligible.contains(&record.memory_id) {
                self.store
                    .delete_memory_vector(record.memory_id, &target.model_id)
                    .await?;
                removed += 1;
            }
        }

        Ok(RebuildReport {
            model_id: target.model_id.clone(),
            total,
            embedded,
            skipped,
            removed,
        })
    }

    /// Switch back to the previous model when it still has vectors.
    ///
    /// Returns `false` when no previous model is recorded. Returns an error
    /// when the previous model has no vectors (rebuild it first).
    pub async fn rollback(&self, workspace: WorkspaceId) -> Result<bool, VectorError> {
        let (active, previous) = self.read_models(workspace).await?;
        let Some(previous) = previous else {
            return Ok(false);
        };
        let vectors = self
            .store
            .count_memory_vectors(workspace, &previous)
            .await?;
        if vectors == 0 {
            return Err(VectorError::NoRollbackTarget(workspace.to_string()));
        }
        self.write_models(workspace, Some(&previous), active.as_deref())
            .await?;
        if let Some(provider) = self.provider_for_model(workspace, &previous) {
            self.register_provider(workspace, &provider);
        }
        self.take_pending(workspace);
        self.set_state(workspace, VectorState::Ready);
        Ok(true)
    }

    /// Disable vector recall for the workspace; memories and vectors are kept.
    /// The active model becomes `None` and recall uses BM25 only.
    pub async fn disable(&self, workspace: WorkspaceId) -> Result<(), VectorError> {
        let (active, previous) = self.read_models(workspace).await?;
        let rollback = active.or(previous);
        self.write_models(workspace, None, rollback.as_deref())
            .await?;
        self.take_pending(workspace);
        self.set_state(workspace, VectorState::Idle);
        Ok(())
    }

    /// Remove a memory from the active and previous model indexes.
    ///
    /// Hard deletion already cascades through the foreign key; this helper is
    /// for callers that remove a row without `Store::delete_memory` or want the
    /// index cleaned before the row disappears.
    pub async fn remove_from_index(&self, memory_id: MemoryId) -> Result<(), VectorError> {
        let Some(memory) = self.store.get_memory(memory_id).await? else {
            return Ok(());
        };
        let (active, previous) = self.read_models(memory.workspace_id).await?;
        let models: HashSet<String> = active.into_iter().chain(previous).collect();
        for model in models {
            self.store.delete_memory_vector(memory_id, &model).await?;
        }
        Ok(())
    }

    /// Nearest active, non-secret memories by cosine similarity.
    ///
    /// Returns an empty result when no model is active or the provider/store
    /// fails; use [`MemoryVectorService::hybrid_search`] to observe degradation.
    pub async fn search_similar(
        &self,
        workspace: WorkspaceId,
        query: &str,
        limit: usize,
    ) -> Vec<(Memory, f32)> {
        self.try_search_similar(workspace, query, limit)
            .await
            .unwrap_or_default()
    }

    async fn try_search_similar(
        &self,
        workspace: WorkspaceId,
        query: &str,
        limit: usize,
    ) -> Result<Vec<(Memory, f32)>, VectorError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let (active, _) = self.read_models(workspace).await?;
        let Some(model) = active else {
            return Ok(Vec::new());
        };
        let provider = self
            .provider_for_model(workspace, &model)
            .ok_or_else(|| VectorError::ProviderUnavailable(model.clone()))?;
        let dim = provider.manifest().dim;
        let mut query_vectors = provider.embed(&[query.to_owned()]).await?;
        if query_vectors.len() != 1 {
            return Err(VectorError::InvalidVector(format!(
                "provider returned {} query vectors, expected 1",
                query_vectors.len()
            )));
        }
        let query_vector = query_vectors.remove(0);
        validate_embedding(&query_vector, dim)?;

        let records = self
            .store
            .list_memory_vectors(workspace, &model, usize::MAX, 0)
            .await?;
        let mut scored = Vec::new();
        for record in records {
            if record.dim != dim {
                continue;
            }
            let Some(memory) = self.store.get_memory(record.memory_id).await? else {
                continue;
            };
            if memory.workspace_id != workspace || !is_vector_eligible(&memory) {
                continue;
            }
            let score = cosine_similarity(&query_vector, &record.embedding);
            if score.is_finite() {
                scored.push((memory, score));
            }
        }
        scored.sort_by(|left, right| {
            right
                .1
                .total_cmp(&left.1)
                .then_with(|| right.0.updated_at.cmp(&left.0.updated_at))
                .then_with(|| left.0.id.cmp(&right.0.id))
        });
        scored.truncate(limit);
        Ok(scored)
    }

    /// Hybrid BM25 (FTS5) + vector search fused with reciprocal rank fusion.
    ///
    /// Both channels contribute their top 50 candidates, scores are
    /// `1 / (60 + rank)`, and duplicates are merged with a `Source` tag. Any
    /// vector-side failure (disabled, no vectors, provider error) degrades to
    /// FTS-only with `degraded = true`; search never fails because of vectors.
    pub async fn hybrid_search(
        &self,
        workspace: WorkspaceId,
        query: &str,
        limit: usize,
    ) -> HybridResult {
        if limit == 0 {
            return HybridResult {
                memories: Vec::new(),
                degraded: false,
            };
        }

        let mut degraded = false;
        let fts = match self
            .store
            .search_memories(workspace, query, CANDIDATE_LIMIT)
            .await
        {
            Ok(memories) => memories,
            Err(_) => {
                degraded = true;
                Vec::new()
            }
        };
        let (active, _) = match self.read_models(workspace).await {
            Ok(models) => models,
            Err(_) => {
                degraded = true;
                (None, None)
            }
        };
        let vector = match active.as_deref() {
            Some(model) => match self
                .try_search_similar(workspace, query, CANDIDATE_LIMIT)
                .await
            {
                Ok(memories) => {
                    match self.store.count_memory_vectors(workspace, model).await {
                        Ok(0) => degraded = true,
                        Ok(_) if memories.is_empty() => degraded = true,
                        Ok(_) => {}
                        Err(_) => degraded = true,
                    }
                    memories
                }
                Err(_) => {
                    degraded = true;
                    Vec::new()
                }
            },
            None => {
                degraded = true;
                Vec::new()
            }
        };

        let mut fused: HashMap<MemoryId, (Memory, f32, bool, bool)> = HashMap::new();
        for (rank, memory) in fts.into_iter().enumerate() {
            if memory.workspace_id != workspace || !is_vector_eligible(&memory) {
                continue;
            }
            let contribution = 1.0 / (RRF_K + rank as f32 + 1.0);
            let entry = fused
                .entry(memory.id)
                .or_insert_with(|| (memory.clone(), 0.0, false, false));
            entry.1 += contribution;
            entry.2 = true;
        }
        for (rank, (memory, _)) in vector.into_iter().enumerate() {
            if !is_vector_eligible(&memory) {
                continue;
            }
            let contribution = 1.0 / (RRF_K + rank as f32 + 1.0);
            let entry = fused
                .entry(memory.id)
                .or_insert_with(|| (memory.clone(), 0.0, false, false));
            entry.1 += contribution;
            entry.3 = true;
        }

        let mut memories: Vec<(Memory, f32, Source)> = fused
            .into_values()
            .map(|(memory, score, from_fts, from_vector)| {
                let source = match (from_fts, from_vector) {
                    (true, true) => Source::Both,
                    (true, false) => Source::Fts,
                    (false, true) => Source::Vector,
                    (false, false) => Source::Fts,
                };
                (memory, score, source)
            })
            .collect();
        memories.sort_by(|left, right| {
            right
                .1
                .total_cmp(&left.1)
                .then_with(|| left.0.id.cmp(&right.0.id))
        });
        memories.truncate(limit);

        HybridResult { memories, degraded }
    }
}

fn settings_string(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(model)) if !model.trim().is_empty() => Some(model.clone()),
        _ => None,
    }
}

fn model_value(model: Option<&str>) -> Value {
    match model {
        Some(model) => Value::String(model.to_owned()),
        None => Value::Null,
    }
}

fn is_vector_eligible(memory: &Memory) -> bool {
    memory.state == MemoryState::Active && memory.sensitivity != Sensitivity::Secret
}

fn validate_embedding(vector: &[f32], dim: usize) -> Result<(), VectorError> {
    if vector.len() != dim {
        return Err(VectorError::InvalidVector(format!(
            "embedding has dim {}, expected {dim}",
            vector.len()
        )));
    }
    if vector.iter().any(|value| !value.is_finite()) {
        return Err(VectorError::InvalidVector(
            "embedding contains a non-finite value".to_owned(),
        ));
    }
    if vector.iter().all(|value| *value == 0.0) {
        return Err(VectorError::InvalidVector(
            "embedding must not be all zeros".to_owned(),
        ));
    }
    Ok(())
}

fn cosine_similarity(left: &[f32], right: &[f32]) -> f32 {
    if left.len() != right.len() || left.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0_f32;
    let mut left_norm = 0.0_f32;
    let mut right_norm = 0.0_f32;
    for (left_value, right_value) in left.iter().zip(right) {
        dot += left_value * right_value;
        left_norm += left_value * left_value;
        right_norm += right_value * right_value;
    }
    if left_norm <= 0.0 || right_norm <= 0.0 {
        return 0.0;
    }
    (dot / (left_norm.sqrt() * right_norm.sqrt())).clamp(-1.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cosine_similarity_orders_vectors() {
        assert!((cosine_similarity(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < 1e-6);
        assert!(cosine_similarity(&[1.0, 0.0], &[0.0, 1.0]).abs() < 1e-6);
        assert!((cosine_similarity(&[1.0, 0.0], &[-1.0, 0.0]) + 1.0).abs() < 1e-6);
        assert_eq!(cosine_similarity(&[1.0], &[1.0, 2.0]), 0.0);
    }

    #[test]
    fn model_quality_ids_round_trip() {
        assert_eq!(
            quality_for_model_id(EmbeddingQuality::Low.model_id()),
            Some(EmbeddingQuality::Low)
        );
        assert_eq!(
            quality_for_model_id(EmbeddingQuality::High.model_id()),
            Some(EmbeddingQuality::High)
        );
        assert_eq!(quality_for_model_id("other"), None);
        assert_eq!(
            EmbeddingQuality::from_wire("high"),
            Some(EmbeddingQuality::High)
        );
    }

    #[test]
    fn zero_embeddings_are_rejected() {
        assert!(validate_embedding(&[0.0, 0.0], 2).is_err());
        assert!(validate_embedding(&[1.0, 0.0], 2).is_ok());
        assert!(validate_embedding(&[1.0], 2).is_err());
    }
}
