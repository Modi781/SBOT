//! Integration tests for M1-H12 vector memory: providers, manifests, quality
//! switching, hybrid retrieval and the synthetic recall golden set.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use serde_json::json;
use sha2::{Digest, Sha256};

use sbot_domain::{
    Memory, MemoryId, MemoryKind, MemoryScope, MemorySource, MemoryState, MemoryTier, Sensitivity,
    Workspace, WorkspaceId,
};
use sbot_memory::embeddings::{
    EmbeddingProvider, EmbeddingQuality, HashingEmbeddingProvider, ModelManifest, VectorError,
    verify_model_file,
};
use sbot_memory::vectors::{
    ACTIVE_MODEL_KEY, MemoryVectorService, Source, memory_content_hash, memory_embedding_text,
};
use sbot_store::{Store, VectorRecord};

const LOW: EmbeddingQuality = EmbeddingQuality::Low;
const HIGH: EmbeddingQuality = EmbeddingQuality::High;

async fn setup() -> (Arc<Store>, Workspace) {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let workspace = store
        .create_workspace(Workspace {
            id: WorkspaceId::new(),
            name: "vectors".to_owned(),
            settings: json!({}),
            created_at: Utc::now(),
        })
        .await
        .unwrap();
    (store, workspace)
}

fn memory(
    workspace_id: WorkspaceId,
    title: &str,
    content: &str,
    state: MemoryState,
    sensitivity: Sensitivity,
) -> Memory {
    Memory {
        id: MemoryId::new(),
        workspace_id,
        project_id: None,
        scope: MemoryScope::Workspace,
        scope_id: workspace_id.to_string(),
        tier: MemoryTier::Semantic,
        kind: MemoryKind::Fact,
        title: title.to_owned(),
        content: content.to_owned(),
        source: MemorySource::User,
        source_ref: Some("test:vectors".to_owned()),
        confidence: 0.9,
        sensitivity,
        state,
        pinned: false,
        superseded_by: None,
        valid_from: Some(Utc::now()),
        valid_to: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    }
}

async fn insert_active(store: &Store, memory: &Memory) {
    store.insert_memory(memory.clone()).await.unwrap();
}

/// Controlled provider: every text must have an explicit vector.
struct MapProvider {
    manifest: ModelManifest,
    embeddings: HashMap<String, Vec<f32>>,
}

impl MapProvider {
    fn new(id: &str, dim: usize, entries: Vec<(String, Vec<f32>)>) -> Self {
        assert!(
            entries
                .iter()
                .all(|(_, vector)| vector.len() == dim && vector.iter().any(|value| *value != 0.0))
        );
        Self {
            manifest: ModelManifest::new(id, dim),
            embeddings: entries.into_iter().collect(),
        }
    }
}

#[async_trait]
impl EmbeddingProvider for MapProvider {
    fn manifest(&self) -> ModelManifest {
        self.manifest.clone()
    }

    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, VectorError> {
        texts
            .iter()
            .map(|text| {
                self.embeddings.get(text).cloned().ok_or_else(|| {
                    VectorError::Provider(format!("no controlled vector for `{text}`"))
                })
            })
            .collect()
    }
}

struct FailingProvider {
    manifest: ModelManifest,
}

#[async_trait]
impl EmbeddingProvider for FailingProvider {
    fn manifest(&self) -> ModelManifest {
        self.manifest.clone()
    }

    async fn embed(&self, _texts: &[String]) -> Result<Vec<Vec<f32>>, VectorError> {
        Err(VectorError::Provider("boom".to_owned()))
    }
}

/// Low-quality hashing provider whose high-quality upgrade always fails.
struct LowWithFailingHigh {
    low: HashingEmbeddingProvider,
    failing: Arc<dyn EmbeddingProvider>,
}

impl LowWithFailingHigh {
    fn new() -> Self {
        Self {
            low: HashingEmbeddingProvider::new(LOW),
            failing: Arc::new(FailingProvider {
                manifest: ModelManifest::new("failing-512", 512),
            }),
        }
    }
}

#[async_trait]
impl EmbeddingProvider for LowWithFailingHigh {
    fn manifest(&self) -> ModelManifest {
        self.low.manifest()
    }

    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, VectorError> {
        self.low.embed(texts).await
    }

    fn provider_for_quality(
        &self,
        quality: EmbeddingQuality,
    ) -> Option<Arc<dyn EmbeddingProvider>> {
        match quality {
            HIGH => Some(Arc::clone(&self.failing)),
            LOW => Some(Arc::new(HashingEmbeddingProvider::new(LOW))),
        }
    }
}

#[tokio::test]
async fn hashing_provider_is_deterministic_normalized_and_dimensioned() {
    for quality in [LOW, HIGH] {
        let provider = HashingEmbeddingProvider::new(quality);
        let manifest = provider.manifest();
        assert_eq!(manifest.id, quality.model_id());
        assert_eq!(manifest.dim, quality.dim());
        assert_eq!(
            manifest.dim,
            match quality {
                LOW => 384,
                HIGH => 512,
            }
        );
        assert!(manifest.sha256.is_none());
        assert!(manifest.source_url.is_none());

        let texts = vec![
            "Hello multilingual memory".to_owned(),
            "你好，记忆系统需要跨语言".to_owned(),
            "   ".to_owned(),
        ];
        let first = provider.embed(&texts).await.unwrap();
        let second = provider.embed(&texts).await.unwrap();
        assert_eq!(first, second, "hashing must be deterministic");
        for vector in &first {
            assert_eq!(vector.len(), quality.dim());
            let norm = vector.iter().map(|value| value * value).sum::<f32>().sqrt();
            assert!((norm - 1.0).abs() < 1e-4, "vectors must be L2-normalized");
        }
        assert_ne!(first[0], first[1], "different texts must not collide");
    }
}

#[test]
fn model_manifest_verification_detects_valid_size_and_corrupt_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("model.bin");
    let contents = b"model-weights-v1";
    std::fs::write(&path, contents).unwrap();
    let digest = hex::encode(Sha256::digest(contents));
    let manifest = ModelManifest {
        id: "multilingual-e5-small".to_owned(),
        dim: 384,
        source_url: Some("https://example.invalid/model".to_owned()),
        sha256: Some(digest.clone()),
        size_bytes: Some(contents.len() as u64),
    };

    let check = verify_model_file(&path, &manifest).unwrap();
    assert_eq!(check.sha256, digest);
    assert_eq!(check.size_bytes, contents.len() as u64);

    let size_mismatch = ModelManifest {
        size_bytes: Some(contents.len() as u64 + 1),
        ..manifest.clone()
    };
    assert!(matches!(
        verify_model_file(&path, &size_mismatch),
        Err(VectorError::SizeMismatch { .. })
    ));

    std::fs::write(&path, b"model-weights-v2").unwrap();
    assert!(matches!(
        verify_model_file(&path, &manifest),
        Err(VectorError::ChecksumMismatch { .. })
    ));

    let unverified = ModelManifest {
        sha256: None,
        ..manifest
    };
    assert!(matches!(
        verify_model_file(&path, &unverified),
        Err(VectorError::Manifest(_))
    ));
}

#[tokio::test]
async fn search_similar_returns_nearest_neighbours_in_order() {
    let (store, workspace) = setup().await;
    let near = memory(
        workspace.id,
        "near",
        "near content",
        MemoryState::Active,
        Sensitivity::Internal,
    );
    let middle = memory(
        workspace.id,
        "middle",
        "middle content",
        MemoryState::Active,
        Sensitivity::Internal,
    );
    let far = memory(
        workspace.id,
        "far",
        "far content",
        MemoryState::Active,
        Sensitivity::Internal,
    );
    for item in [&near, &middle, &far] {
        insert_active(&store, item).await;
    }

    let provider = MapProvider::new(
        "test-order",
        3,
        vec![
            ("query".to_owned(), vec![1.0, 0.0, 0.0]),
            (memory_embedding_text(&near), vec![0.98, 0.15, 0.0]),
            (memory_embedding_text(&middle), vec![0.6, 0.8, 0.0]),
            (memory_embedding_text(&far), vec![0.0, 1.0, 0.0]),
        ],
    );
    let service = MemoryVectorService::new(store.clone(), provider);
    let report = service.rebuild_now(workspace.id).await.unwrap();
    assert_eq!(report.embedded, 3);
    assert_eq!(report.total, 3);

    let results = service.search_similar(workspace.id, "query", 3).await;
    let ids: Vec<MemoryId> = results.iter().map(|(memory, _)| memory.id).collect();
    assert_eq!(ids, vec![near.id, middle.id, far.id]);
    assert!(results[0].1 > results[1].1 && results[1].1 > results[2].1);
}

#[tokio::test]
async fn vector_search_skips_archived_candidate_and_secret_and_honours_deletion() {
    let (store, workspace) = setup().await;
    let active = memory(
        workspace.id,
        "active",
        "active content",
        MemoryState::Active,
        Sensitivity::Internal,
    );
    let archived = memory(
        workspace.id,
        "archived",
        "archived content",
        MemoryState::Archived,
        Sensitivity::Internal,
    );
    let candidate = memory(
        workspace.id,
        "candidate",
        "candidate content",
        MemoryState::Candidate,
        Sensitivity::Internal,
    );
    let secret = memory(
        workspace.id,
        "secret",
        "secret content",
        MemoryState::Active,
        Sensitivity::Secret,
    );
    for item in [&active, &archived, &candidate, &secret] {
        insert_active(&store, item).await;
    }

    let provider = MapProvider::new(
        "test-filter",
        3,
        vec![
            ("query".to_owned(), vec![1.0, 0.0, 0.0]),
            (memory_embedding_text(&active), vec![1.0, 0.0, 0.0]),
        ],
    );
    let service = MemoryVectorService::new(store.clone(), provider);
    let report = service.rebuild_now(workspace.id).await.unwrap();
    // Only the active, non-secret memory is indexed by a rebuild.
    assert_eq!(report.total, 1);

    // Force vectors for ineligible rows to prove recall filters them too.
    let model = "test-filter";
    for item in [&archived, &candidate, &secret] {
        store
            .upsert_memory_vector(VectorRecord {
                memory_id: item.id,
                workspace_id: workspace.id,
                model_id: model.to_owned(),
                dim: 3,
                content_hash: memory_content_hash(item),
                embedding: vec![1.0, 0.0, 0.0],
                updated_at: Utc::now(),
            })
            .await
            .unwrap();
    }

    let results = service.search_similar(workspace.id, "query", 10).await;
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].0.id, active.id);

    store.delete_memory(active.id).await.unwrap();
    assert!(
        store
            .get_memory_vector(active.id, model)
            .await
            .unwrap()
            .is_none(),
        "deleting a memory cascades its vectors"
    );
    assert!(
        service
            .search_similar(workspace.id, "query", 10)
            .await
            .is_empty(),
        "deleted memories must not be recalled"
    );
}

#[tokio::test]
async fn hybrid_search_fuses_fts_and_vector_and_dedupes() {
    let (store, workspace) = setup().await;
    let both = memory(
        workspace.id,
        "Rust runtime",
        "rust async runtime with tokio",
        MemoryState::Active,
        Sensitivity::Internal,
    );
    let vector_only = memory(
        workspace.id,
        "Vector neighbour",
        "semantic neighbour without the query term",
        MemoryState::Active,
        Sensitivity::Internal,
    );
    insert_active(&store, &both).await;
    insert_active(&store, &vector_only).await;

    let provider = MapProvider::new(
        "test-hybrid",
        3,
        vec![
            ("rust".to_owned(), vec![1.0, 0.0, 0.0]),
            (memory_embedding_text(&both), vec![0.9, 0.2, 0.0]),
            (memory_embedding_text(&vector_only), vec![0.98, 0.1, 0.0]),
        ],
    );
    let service = MemoryVectorService::new(store.clone(), provider);
    service.rebuild_now(workspace.id).await.unwrap();

    // Inserted after the rebuild, so it is FTS-only.
    let fts_only = memory(
        workspace.id,
        "Rust compiler",
        "release notes for the rust compiler",
        MemoryState::Active,
        Sensitivity::Internal,
    );
    insert_active(&store, &fts_only).await;

    let hybrid = service.hybrid_search(workspace.id, "rust", 10).await;
    assert!(!hybrid.degraded);
    assert_eq!(hybrid.memories.len(), 3, "results are deduped by memory id");

    let by_id: HashMap<MemoryId, (f32, Source)> = hybrid
        .memories
        .iter()
        .map(|(memory, score, source)| (memory.id, (*score, *source)))
        .collect();
    assert_eq!(by_id[&both.id].1, Source::Both);
    assert_eq!(by_id[&fts_only.id].1, Source::Fts);
    assert_eq!(by_id[&vector_only.id].1, Source::Vector);
    assert!(by_id[&both.id].0 > by_id[&fts_only.id].0);
}

#[tokio::test]
async fn quality_switch_rebuild_rollback_and_disable() {
    let (store, workspace) = setup().await;
    for index in 0..3 {
        insert_active(
            &store,
            &memory(
                workspace.id,
                &format!("memory {index}"),
                &format!("durable fact number {index}"),
                MemoryState::Active,
                Sensitivity::Internal,
            ),
        )
        .await;
    }
    insert_active(
        &store,
        &memory(
            workspace.id,
            "archived",
            "old archived fact",
            MemoryState::Archived,
            Sensitivity::Internal,
        ),
    )
    .await;
    insert_active(
        &store,
        &memory(
            workspace.id,
            "secret",
            "secret fact",
            MemoryState::Active,
            Sensitivity::Secret,
        ),
    )
    .await;

    let service = MemoryVectorService::new(store.clone(), HashingEmbeddingProvider::new(LOW));
    let low_report = service.rebuild_now(workspace.id).await.unwrap();
    assert_eq!(low_report.model_id, LOW.model_id());
    assert_eq!(low_report.total, 3, "archived and secret are not embedded");
    assert_eq!(low_report.embedded, 3);

    let status = service.status(workspace.id).await;
    assert_eq!(status.active_model.as_deref(), Some(LOW.model_id()));
    assert_eq!(status.previous_model, None);
    assert_eq!(status.dim, 384);
    assert_eq!(status.vectors, 3);
    assert_eq!(status.state, sbot_memory::VectorState::Ready);

    let switch = service.set_quality(workspace.id, HIGH).await.unwrap();
    assert_eq!(switch.target_model, HIGH.model_id());
    assert_eq!(switch.dim, 512);
    assert!(matches!(
        switch.status.state,
        sbot_memory::VectorState::Rebuilding { .. }
    ));
    let final_status = switch.wait().await;
    assert_eq!(final_status.state, sbot_memory::VectorState::Ready);
    assert_eq!(final_status.active_model.as_deref(), Some(HIGH.model_id()));
    assert_eq!(final_status.previous_model.as_deref(), Some(LOW.model_id()));
    assert_eq!(final_status.dim, 512);
    assert_eq!(final_status.vectors, 3);
    assert_eq!(
        store
            .count_memory_vectors(workspace.id, LOW.model_id())
            .await
            .unwrap(),
        3,
        "old model vectors are kept for rollback"
    );

    // An in-place rebuild with the new active model skips unchanged content.
    let rerun = service.rebuild_now(workspace.id).await.unwrap();
    assert_eq!(rerun.model_id, HIGH.model_id());
    assert_eq!(rerun.skipped, 3);
    assert_eq!(rerun.embedded, 0);

    assert!(service.rollback(workspace.id).await.unwrap());
    let status = service.status(workspace.id).await;
    assert_eq!(status.active_model.as_deref(), Some(LOW.model_id()));
    assert_eq!(status.previous_model.as_deref(), Some(HIGH.model_id()));
    assert_eq!(status.dim, 384);
    assert_eq!(status.state, sbot_memory::VectorState::Ready);

    // Deterministic switch path used by callers that cannot spawn a task.
    let report = service.set_quality_now(workspace.id, HIGH).await.unwrap();
    assert_eq!(report.model_id, HIGH.model_id());
    assert_eq!(report.skipped, 3);
    assert_eq!(
        service.status(workspace.id).await.active_model.as_deref(),
        Some(HIGH.model_id())
    );

    service.disable(workspace.id).await.unwrap();
    let status = service.status(workspace.id).await;
    assert_eq!(status.active_model, None);
    assert_eq!(status.state, sbot_memory::VectorState::Idle);
    assert_eq!(status.vectors, 0);
}

#[tokio::test]
async fn failed_quality_upgrade_keeps_old_model_active_and_reports_failed() {
    let (store, workspace) = setup().await;
    insert_active(
        &store,
        &memory(
            workspace.id,
            "memory",
            "durable fact",
            MemoryState::Active,
            Sensitivity::Internal,
        ),
    )
    .await;

    let service = MemoryVectorService::new(store.clone(), LowWithFailingHigh::new());
    service.rebuild_now(workspace.id).await.unwrap();
    let switch = service.set_quality(workspace.id, HIGH).await.unwrap();
    let final_status = switch.wait().await;

    assert!(matches!(
        final_status.state,
        sbot_memory::VectorState::Failed { .. }
    ));
    assert_eq!(final_status.active_model.as_deref(), Some(LOW.model_id()));
    assert_eq!(final_status.previous_model, None);
    assert_eq!(final_status.vectors, 1);

    let status = service.status(workspace.id).await;
    assert!(matches!(
        status.state,
        sbot_memory::VectorState::Failed { .. }
    ));
    assert_eq!(
        store
            .count_memory_vectors(workspace.id, "failing-512")
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn bm25_fallback_is_degraded_for_disabled_empty_and_unavailable_vectors() {
    let (store, workspace) = setup().await;
    insert_active(
        &store,
        &memory(
            workspace.id,
            "Rust runtime",
            "rust async runtime",
            MemoryState::Active,
            Sensitivity::Internal,
        ),
    )
    .await;
    let service = MemoryVectorService::new(store.clone(), HashingEmbeddingProvider::new(LOW));
    service.rebuild_now(workspace.id).await.unwrap();

    service.disable(workspace.id).await.unwrap();
    assert!(
        service
            .search_similar(workspace.id, "rust", 5)
            .await
            .is_empty()
    );
    let disabled = service.hybrid_search(workspace.id, "rust", 5).await;
    assert!(disabled.degraded);
    assert_eq!(disabled.memories.len(), 1);
    assert_eq!(disabled.memories[0].2, Source::Fts);

    // Active model configured but no vectors yet.
    let empty_workspace = store
        .create_workspace(Workspace {
            id: WorkspaceId::new(),
            name: "empty".to_owned(),
            settings: json!({}),
            created_at: Utc::now(),
        })
        .await
        .unwrap();
    insert_active(
        &store,
        &memory(
            empty_workspace.id,
            "Rust compiler",
            "rust compiler release",
            MemoryState::Active,
            Sensitivity::Internal,
        ),
    )
    .await;
    store
        .set_setting(empty_workspace.id, ACTIVE_MODEL_KEY, json!(LOW.model_id()))
        .await
        .unwrap();
    let empty = service.hybrid_search(empty_workspace.id, "rust", 5).await;
    assert!(empty.degraded);
    assert_eq!(empty.memories.len(), 1);

    // Active model whose provider cannot be resolved.
    let broken_workspace = store
        .create_workspace(Workspace {
            id: WorkspaceId::new(),
            name: "broken".to_owned(),
            settings: json!({}),
            created_at: Utc::now(),
        })
        .await
        .unwrap();
    insert_active(
        &store,
        &memory(
            broken_workspace.id,
            "Rust tooling",
            "rust tooling notes",
            MemoryState::Active,
            Sensitivity::Internal,
        ),
    )
    .await;
    store
        .set_setting(
            broken_workspace.id,
            ACTIVE_MODEL_KEY,
            json!("missing-model"),
        )
        .await
        .unwrap();
    let broken = service.hybrid_search(broken_workspace.id, "rust", 5).await;
    assert!(broken.degraded);
    assert_eq!(broken.memories.len(), 1);
}

#[tokio::test]
async fn synthetic_golden_set_reaches_recall_at_5_of_one() {
    // Synthetic harness only: controlled one-hot vectors from `MapProvider`,
    // not the real multilingual-e5-small / Qwen3 golden set described in
    // MEMORY.md 10.6. It pins the ranking/recall plumbing, not model quality.
    let (store, workspace) = setup().await;
    let mut expected = Vec::new();
    let mut entries = Vec::new();
    for index in 0..10_usize {
        let item = memory(
            workspace.id,
            &format!("golden memory {index}"),
            &format!("golden fact number {index}"),
            MemoryState::Active,
            Sensitivity::Internal,
        );
        insert_active(&store, &item).await;
        let mut vector = vec![0.0_f32; 16];
        vector[index] = 1.0;
        entries.push((
            format!("golden query {index}"),
            memory_embedding_text(&item),
            vector,
        ));
        expected.push(item.id);
    }
    let provider = MapProvider::new(
        "test-golden",
        16,
        entries
            .iter()
            .flat_map(|(query, text, vector)| {
                [
                    (query.clone(), vector.clone()),
                    (text.clone(), vector.clone()),
                ]
            })
            .collect(),
    );
    let service = MemoryVectorService::new(store.clone(), provider);
    let report = service.rebuild_now(workspace.id).await.unwrap();
    assert_eq!(report.embedded, 10);

    let mut vector_hits = 0;
    let mut hybrid_hits = 0;
    for (index, id) in expected.iter().enumerate() {
        let query = format!("golden query {index}");
        let results = service.search_similar(workspace.id, &query, 5).await;
        if results.iter().any(|(memory, _)| memory.id == *id) {
            vector_hits += 1;
        }
        let hybrid = service.hybrid_search(workspace.id, &query, 5).await;
        assert!(!hybrid.degraded);
        if hybrid
            .memories
            .iter()
            .any(|(memory, _, _)| memory.id == *id)
        {
            hybrid_hits += 1;
        }
    }
    let recall = vector_hits as f32 / expected.len() as f32;
    let hybrid_recall = hybrid_hits as f32 / expected.len() as f32;
    assert!((recall - 1.0).abs() < f32::EPSILON, "Recall@5 = {recall}");
    assert!(
        (hybrid_recall - 1.0).abs() < f32::EPSILON,
        "hybrid Recall@5 = {hybrid_recall}"
    );
}
