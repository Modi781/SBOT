//! End-to-end memory governance against the real SQLite store: deletion must
//! remove the row, the FTS index, and all future recall results.

use std::sync::Arc;

use chrono::Utc;
use sbot_domain::{
    Memory, MemoryId, MemoryKind, MemoryScope, MemorySource, MemoryState, MemoryTier, Sensitivity,
    WorkspaceId,
};
use sbot_memory::{
    CONFLICT_THRESHOLD, MemoryService, MemorySettings, StoreMemoryRepository, conflict_score,
};
use sbot_store::Store;

fn memory(workspace: WorkspaceId, content: &str, tier: MemoryTier) -> Memory {
    let now = Utc::now();
    Memory {
        id: MemoryId::new(),
        workspace_id: workspace,
        project_id: None,
        scope: MemoryScope::Workspace,
        scope_id: workspace.to_string(),
        tier,
        kind: MemoryKind::Fact,
        title: content.chars().take(32).collect(),
        content: content.to_owned(),
        source: MemorySource::User,
        source_ref: Some("test:conversation".to_owned()),
        confidence: 0.9,
        sensitivity: Sensitivity::Internal,
        state: MemoryState::Active,
        pinned: false,
        superseded_by: None,
        valid_from: Some(now),
        valid_to: None,
        created_at: now,
        updated_at: now,
    }
}

#[tokio::test]
async fn deleted_memory_is_removed_from_store_and_recall() {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let workspace = store.get_or_create_default_workspace().await.unwrap();
    let service = MemoryService::new(
        Arc::new(StoreMemoryRepository::new(store.clone())),
        MemorySettings::default(),
    );

    let target = memory(
        workspace.id,
        "Project Aurora launch code is 7781",
        MemoryTier::Semantic,
    );
    let id = target.id;
    service.remember(target).await.unwrap();

    let recalled = service.recall(workspace.id, "Aurora", 2_000).await;
    assert_eq!(recalled.relevant.len(), 1);

    service.forget(id).await.unwrap();
    assert!(store.get_memory(id).await.unwrap().is_none());
    assert!(
        store
            .search_memories(workspace.id, "Aurora", 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        service
            .recall(workspace.id, "Aurora", 2_000)
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn core_memory_is_injected_every_recall() {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let workspace = store.get_or_create_default_workspace().await.unwrap();
    let service = MemoryService::new(
        Arc::new(StoreMemoryRepository::new(store.clone())),
        MemorySettings::default(),
    );

    service
        .remember(memory(
            workspace.id,
            "Always answer in Simplified Chinese",
            MemoryTier::Core,
        ))
        .await
        .unwrap();

    let recalled = service.recall(workspace.id, "unrelated query", 2_000).await;
    assert_eq!(recalled.core.len(), 1);
    let block = recalled.injection_block().unwrap();
    assert!(block.contains("Always answer in Simplified Chinese"));
    assert!(block.contains("core"));
}

fn service(store: &Arc<Store>) -> MemoryService<StoreMemoryRepository> {
    MemoryService::new(
        Arc::new(StoreMemoryRepository::new(store.clone())),
        MemorySettings::default(),
    )
}

#[tokio::test]
async fn candidate_review_and_core_promotion_are_versioned() {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let workspace = store.get_or_create_default_workspace().await.unwrap();
    let service = service(&store);

    let mut candidate = memory(workspace.id, "Prefers UTC timestamps", MemoryTier::Semantic);
    candidate.state = MemoryState::Candidate;
    let id = candidate.id;
    service.remember(candidate).await.unwrap();

    let reviewed = service.review_candidate(id, true, "alice").await.unwrap();
    assert_eq!(reviewed.memory.state, MemoryState::Active);
    assert_eq!(reviewed.memory.tier, MemoryTier::Semantic);
    assert!(reviewed.superseded.is_empty());
    assert!(reviewed.unresolved.is_empty());
    assert!(!reviewed.requires_user_decision);

    let promoted = service.promote_to_core(id, "alice").await.unwrap();
    assert_eq!(promoted.memory.tier, MemoryTier::Core);
    assert_eq!(promoted.memory.state, MemoryState::Active);
    assert!(promoted.memory.pinned);

    let versions = service.memory_versions(id, 10).await.unwrap();
    assert_eq!(
        versions.iter().map(|v| v.version).collect::<Vec<_>>(),
        vec![3, 2, 1]
    );
    assert_eq!(versions[2].state, MemoryState::Candidate);
    assert_eq!(versions[1].state, MemoryState::Active);
    assert_eq!(versions[0].tier, MemoryTier::Core);
    assert_eq!(versions[0].edited_by, "alice");
    assert_eq!(versions[0].reason.as_deref(), Some("promoted to core"));

    // Core memories are injected on every recall.
    let recalled = service.recall(workspace.id, "unrelated", 2_000).await;
    assert_eq!(recalled.core.len(), 1);
    assert_eq!(recalled.core[0].memory.id, id);
}

#[tokio::test]
async fn promotion_supersedes_conflicting_active_memory() {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let workspace = store.get_or_create_default_workspace().await.unwrap();
    let service = service(&store);

    let old = memory(
        workspace.id,
        "Deploy target is staging",
        MemoryTier::Semantic,
    );
    let old_id = old.id;
    let old = store.insert_memory(old).await.unwrap();
    let mut candidate = memory(
        workspace.id,
        "Deploy target is production",
        MemoryTier::Semantic,
    );
    candidate.state = MemoryState::Candidate;
    let candidate_id = candidate.id;
    store.insert_memory(candidate).await.unwrap();

    let outcome = service
        .review_candidate(candidate_id, true, "alice")
        .await
        .unwrap();
    assert_eq!(outcome.superseded, vec![old_id]);
    assert!(outcome.unresolved.is_empty());
    assert!(!outcome.requires_user_decision);
    assert_eq!(outcome.memory.state, MemoryState::Active);

    let predecessor = store.get_memory(old_id).await.unwrap().unwrap();
    assert_eq!(predecessor.state, MemoryState::Superseded);
    assert_eq!(predecessor.superseded_by, Some(candidate_id));
    assert_eq!(predecessor.valid_from, Some(old.created_at));
    assert_eq!(predecessor.valid_to, Some(outcome.memory.updated_at));

    let hits = store
        .search_memories(workspace.id, "Deploy", 10)
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, candidate_id);

    let recalled = service.recall(workspace.id, "Deploy", 2_000).await;
    assert_eq!(recalled.relevant.len(), 1);
    assert_eq!(recalled.relevant[0].memory.id, candidate_id);

    let events = store.events_since(workspace.id, 0, 100).await.unwrap();
    assert!(events.iter().any(|event| {
        event.kind == sbot_domain::EventKind::MemoryUpdated && event.aggregate_id == old_id.as_str()
    }));
}

#[tokio::test]
async fn promotion_keeps_core_and_pinned_conflicts_unresolved() {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let workspace = store.get_or_create_default_workspace().await.unwrap();
    let service = service(&store);

    let mut core = memory(workspace.id, "Deploy target is staging", MemoryTier::Core);
    core.pinned = true;
    let core_id = core.id;
    store.insert_memory(core).await.unwrap();

    let mut pinned = memory(
        workspace.id,
        "Deploy target is staging",
        MemoryTier::Semantic,
    );
    pinned.pinned = true;
    let pinned_id = pinned.id;
    store.insert_memory(pinned).await.unwrap();

    let normal = memory(
        workspace.id,
        "Deploy target is staging",
        MemoryTier::Semantic,
    );
    let normal_id = normal.id;
    store.insert_memory(normal).await.unwrap();

    let mut candidate = memory(
        workspace.id,
        "Deploy target is production",
        MemoryTier::Semantic,
    );
    candidate.state = MemoryState::Candidate;
    let candidate_id = candidate.id;
    store.insert_memory(candidate).await.unwrap();

    let outcome = service
        .review_candidate(candidate_id, true, "alice")
        .await
        .unwrap();
    assert_eq!(outcome.superseded, vec![normal_id]);
    assert_eq!(outcome.unresolved.len(), 2);
    assert!(outcome.requires_user_decision);
    let unresolved_ids = outcome
        .unresolved
        .iter()
        .map(|conflict| conflict.memory.id)
        .collect::<Vec<_>>();
    assert!(unresolved_ids.contains(&core_id));
    assert!(unresolved_ids.contains(&pinned_id));

    for protected in [core_id, pinned_id] {
        let memory = store.get_memory(protected).await.unwrap().unwrap();
        assert_eq!(memory.state, MemoryState::Active);
        assert_eq!(memory.superseded_by, None);
    }
    assert_eq!(
        store.get_memory(normal_id).await.unwrap().unwrap().state,
        MemoryState::Superseded
    );

    // Both protected memories and the new one stay recallable.
    let recalled = service.recall(workspace.id, "Deploy", 2_000).await;
    assert_eq!(recalled.core.len(), 1);
    assert_eq!(recalled.core[0].memory.id, core_id);
    assert!(
        recalled
            .relevant
            .iter()
            .any(|entry| entry.memory.id == candidate_id)
    );
}

#[tokio::test]
async fn consecutive_promotions_keep_a_chain_and_recall_only_the_newest() {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let workspace = store.get_or_create_default_workspace().await.unwrap();
    let service = service(&store);

    let a = memory(
        workspace.id,
        "Deploy target is staging",
        MemoryTier::Semantic,
    );
    let a_id = a.id;
    store.insert_memory(a).await.unwrap();

    let mut b = memory(
        workspace.id,
        "Deploy target is production",
        MemoryTier::Semantic,
    );
    b.state = MemoryState::Candidate;
    let b_id = b.id;
    store.insert_memory(b).await.unwrap();
    let first = service.review_candidate(b_id, true, "alice").await.unwrap();
    assert_eq!(first.superseded, vec![a_id]);

    let mut c = memory(
        workspace.id,
        "Deploy target is canary",
        MemoryTier::Semantic,
    );
    c.state = MemoryState::Candidate;
    let c_id = c.id;
    store.insert_memory(c).await.unwrap();
    let second = service.review_candidate(c_id, true, "alice").await.unwrap();
    assert_eq!(second.superseded, vec![b_id]);

    let a_stored = store.get_memory(a_id).await.unwrap().unwrap();
    let b_stored = store.get_memory(b_id).await.unwrap().unwrap();
    assert_eq!(a_stored.superseded_by, Some(b_id));
    assert_eq!(b_stored.superseded_by, Some(c_id));
    assert_eq!(a_stored.state, MemoryState::Superseded);
    assert_eq!(b_stored.state, MemoryState::Superseded);

    let hits = store
        .search_memories(workspace.id, "Deploy", 10)
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, c_id);
    let recalled = service.recall(workspace.id, "Deploy", 2_000).await;
    assert_eq!(recalled.relevant.len(), 1);
    assert_eq!(recalled.relevant[0].memory.id, c_id);
}

#[tokio::test]
async fn candidate_conflicts_only_returns_significant_same_kind_conflicts() {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let workspace = store.get_or_create_default_workspace().await.unwrap();
    let service = service(&store);

    let old = memory(
        workspace.id,
        "Deploy target is staging",
        MemoryTier::Semantic,
    );
    let old_id = old.id;
    store.insert_memory(old).await.unwrap();
    let unrelated = memory(
        workspace.id,
        "Lunch preference is vegetarian",
        MemoryTier::Semantic,
    );
    store.insert_memory(unrelated).await.unwrap();

    let mut candidate = memory(
        workspace.id,
        "Deploy target is production",
        MemoryTier::Semantic,
    );
    candidate.state = MemoryState::Candidate;
    let candidate_id = candidate.id;
    store.insert_memory(candidate).await.unwrap();

    let conflicts = service.candidate_conflicts(candidate_id).await.unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].memory.id, old_id);
    assert!(conflicts[0].score >= CONFLICT_THRESHOLD);
}

#[test]
fn conflict_score_ranks_duplicates_paraphrases_and_unrelated_text() {
    assert_eq!(
        conflict_score(
            "Deploy target",
            "Deploy target is staging",
            "deploy target",
            "Deploy target is staging"
        ),
        1.0
    );
    assert!(
        conflict_score(
            "Deploy target",
            "Deploy target is staging",
            "Deploy target",
            "Deploy target is production"
        ) >= CONFLICT_THRESHOLD
    );
    assert!(
        conflict_score(
            "Deploy target",
            "Deploy target is staging",
            "Lunch preference",
            "User prefers vegetarian meals"
        ) < CONFLICT_THRESHOLD
    );
}

#[tokio::test]
async fn review_reject_archives_and_rejects_non_candidates() {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let workspace = store.get_or_create_default_workspace().await.unwrap();
    let service = service(&store);

    let mut candidate = memory(workspace.id, "Temporary guess", MemoryTier::Semantic);
    candidate.state = MemoryState::Candidate;
    let id = candidate.id;
    store.insert_memory(candidate).await.unwrap();

    let rejected = service.review_candidate(id, false, "bob").await.unwrap();
    assert_eq!(rejected.memory.state, MemoryState::Archived);
    assert!(rejected.superseded.is_empty());

    // Already archived: not a candidate anymore.
    let error = service.review_candidate(id, true, "bob").await.unwrap_err();
    assert!(matches!(error, sbot_memory::MemoryError::Validation(_)));

    assert!(matches!(
        service
            .review_candidate(MemoryId::new(), true, "bob")
            .await
            .unwrap_err(),
        sbot_memory::MemoryError::NotFound(_)
    ));
}

#[tokio::test]
async fn core_promotion_requires_provenance_and_allowed_state() {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let workspace = store.get_or_create_default_workspace().await.unwrap();
    let service = service(&store);

    // No source reference: explicit promotion must fail.
    let mut unprovenanced = memory(workspace.id, "Rumored fact", MemoryTier::Semantic);
    unprovenanced.source_ref = None;
    let unprovenanced_id = unprovenanced.id;
    store.insert_memory(unprovenanced).await.unwrap();
    let error = service
        .promote_to_core(unprovenanced_id, "alice")
        .await
        .unwrap_err();
    assert!(matches!(error, sbot_memory::MemoryError::Validation(_)));
    assert_eq!(
        store
            .get_memory(unprovenanced_id)
            .await
            .unwrap()
            .unwrap()
            .tier,
        MemoryTier::Semantic
    );

    // Empty source reference is also rejected.
    let mut blank = memory(workspace.id, "Blank source", MemoryTier::Semantic);
    blank.source_ref = Some("   ".to_owned());
    let blank_id = blank.id;
    store.insert_memory(blank).await.unwrap();
    assert!(matches!(
        service
            .promote_to_core(blank_id, "alice")
            .await
            .unwrap_err(),
        sbot_memory::MemoryError::Validation(_)
    ));

    // Archived memories cannot be promoted.
    let mut archived = memory(workspace.id, "Old fact", MemoryTier::Semantic);
    archived.state = MemoryState::Archived;
    let archived_id = archived.id;
    store.insert_memory(archived).await.unwrap();
    assert!(matches!(
        service
            .promote_to_core(archived_id, "alice")
            .await
            .unwrap_err(),
        sbot_memory::MemoryError::Validation(_)
    ));

    // Empty actor is rejected.
    let active = memory(workspace.id, "Valid fact", MemoryTier::Semantic);
    let active_id = active.id;
    store.insert_memory(active).await.unwrap();
    assert!(matches!(
        service.promote_to_core(active_id, "  ").await.unwrap_err(),
        sbot_memory::MemoryError::Validation(_)
    ));
}

#[tokio::test]
async fn rollback_through_service_restores_and_appends_version() {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let workspace = store.get_or_create_default_workspace().await.unwrap();
    let service = service(&store);

    let original = memory(
        workspace.id,
        "Deploy target is staging",
        MemoryTier::Semantic,
    );
    let id = original.id;
    store.insert_memory(original.clone()).await.unwrap();

    let mut edited = store.get_memory(id).await.unwrap().unwrap();
    edited.content = "Deploy target is production".to_owned();
    store
        .update_memory_audited(edited, "native", Some("bad extraction".to_owned()))
        .await
        .unwrap();

    let restored = service
        .rollback(id, 1, "carol", Some("restore original"))
        .await
        .unwrap();
    assert_eq!(restored.content, "Deploy target is staging");

    let versions = service.memory_versions(id, 10).await.unwrap();
    assert_eq!(versions.len(), 3);
    assert_eq!(versions[0].version, 3);
    assert_eq!(versions[0].content, "Deploy target is staging");
    assert_eq!(versions[0].edited_by, "carol");
    assert_eq!(versions[0].reason.as_deref(), Some("restore original"));
    assert_eq!(versions[1].content, "Deploy target is production");
}

#[tokio::test]
async fn versions_and_rollback_for_unknown_memory_are_not_found() {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let service = service(&store);
    let missing = MemoryId::new();

    assert!(matches!(
        service.memory_versions(missing, 10).await.unwrap_err(),
        sbot_memory::MemoryError::NotFound(_)
    ));
    assert!(matches!(
        service
            .rollback(missing, 1, "carol", None)
            .await
            .unwrap_err(),
        sbot_memory::MemoryError::NotFound(_)
    ));
}
