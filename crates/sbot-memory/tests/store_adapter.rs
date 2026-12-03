//! End-to-end memory governance against the real SQLite store: deletion must
//! remove the row, the FTS index, and all future recall results.

use std::sync::Arc;

use chrono::Utc;
use sbot_domain::{
    Memory, MemoryId, MemoryKind, MemoryScope, MemorySource, MemoryState, MemoryTier, Sensitivity,
    WorkspaceId,
};
use sbot_memory::{MemoryService, MemorySettings, StoreMemoryRepository};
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
