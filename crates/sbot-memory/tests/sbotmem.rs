//! Integration tests for `.sbotmem` archive export/import.

use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use sbot_domain::{
    Memory, MemoryId, MemoryKind, MemoryScope, MemorySource, MemoryState, MemoryTier, Sensitivity,
    Workspace, WorkspaceId,
};
use sbot_memory::archive::{
    ArchiveError, ExportOptions, ImportMode, ImportOptions, MemoryArchiveService,
};
use sbot_store::Store;
use tempfile::TempDir;

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn workspace(name: &str) -> Workspace {
    Workspace {
        id: WorkspaceId::new(),
        name: name.to_owned(),
        settings: serde_json::json!({}),
        created_at: Utc::now(),
    }
}

async fn setup() -> (Arc<Store>, Workspace) {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let workspace = store.create_workspace(workspace("test")).await.unwrap();
    (store, workspace)
}

fn memory(
    workspace_id: WorkspaceId,
    title: &str,
    content: &str,
    state: MemoryState,
    sensitivity: Sensitivity,
) -> Memory {
    let now = Utc::now();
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
        source_ref: Some("conv_test".to_owned()),
        confidence: 0.9,
        sensitivity,
        state,
        pinned: false,
        superseded_by: None,
        valid_from: Some(now),
        valid_to: None,
        created_at: now,
        updated_at: now,
    }
}

async fn export_to(
    service: &MemoryArchiveService,
    workspace_id: WorkspaceId,
    dir: &TempDir,
    options: ExportOptions,
) -> PathBuf {
    let path = dir.path().join("test.sbotmem");
    service.export(workspace_id, &path, options).await.unwrap();
    path
}

fn manifest(workspace_id: WorkspaceId, schema_version: u32) -> serde_json::Value {
    serde_json::json!({
        "format": "sbotmem",
        "schema_version": schema_version,
        "exported_at": Utc::now(),
        "source": "test",
        "workspace_id": workspace_id.to_string(),
        "counts": {"memories": 0, "turns": 0, "skills": 0},
        "encrypted": false
    })
}

fn record_json(origin_id: &str, content: &str) -> serde_json::Value {
    serde_json::json!({
        "origin_id": origin_id,
        "title": content,
        "content": content,
        "kind": "fact",
        "tier": "semantic",
        "scope": "workspace",
        "scope_id": "scope-test",
        "confidence": 0.5,
        "sensitivity": "internal",
        "state": "active",
        "pinned": false,
        "source": "user",
        "source_ref": null,
        "created_at": Utc::now(),
        "updated_at": Utc::now(),
        "content_hash": sha256_hex(content.as_bytes()),
    })
}

/// Build a ZIP with a manifest whose checksums cover every provided file.
fn write_archive(path: &Path, manifest: &serde_json::Value, files: &[(&str, &[u8])]) {
    let mut manifest = manifest.clone();
    let mut checksums = serde_json::Map::new();
    for (name, bytes) in files {
        checksums.insert(
            (*name).to_owned(),
            serde_json::Value::String(sha256_hex(bytes)),
        );
    }
    manifest["checksums"] = serde_json::Value::Object(checksums);

    let mut writer = ZipWriter::new(File::create(path).unwrap());
    let options = SimpleFileOptions::default();
    writer.start_file("manifest.json", options).unwrap();
    writer
        .write_all(&serde_json::to_vec(&manifest).unwrap())
        .unwrap();
    for (name, bytes) in files {
        writer.start_file(*name, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap();
}

/// Copy an archive while replacing one entry, leaving the manifest unchanged.
fn rewrite_archive(source: &Path, target: &Path, entry: &str, replacement: &[u8]) {
    let mut archive = ZipArchive::new(File::open(source).unwrap()).unwrap();
    let names: Vec<String> = (0..archive.len())
        .map(|index| archive.by_index(index).unwrap().name().unwrap().to_string())
        .collect();
    let mut entries = Vec::new();
    for name in names {
        let mut file = archive.by_name(&name).unwrap();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        if name == entry {
            bytes = replacement.to_vec();
        }
        entries.push((name, bytes));
    }
    drop(archive);

    let mut writer = ZipWriter::new(File::create(target).unwrap());
    for (name, bytes) in entries {
        writer
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(&bytes).unwrap();
    }
    writer.finish().unwrap();
}

#[tokio::test]
async fn export_manifest_counts_and_secret_exclusion() {
    let (store, ws) = setup().await;
    store
        .insert_memory(memory(
            ws.id,
            "Active title",
            "active body",
            MemoryState::Active,
            Sensitivity::Internal,
        ))
        .await
        .unwrap();
    store
        .insert_memory(memory(
            ws.id,
            "Archived title",
            "archived body",
            MemoryState::Archived,
            Sensitivity::Internal,
        ))
        .await
        .unwrap();
    store
        .insert_memory(memory(
            ws.id,
            "Secret title",
            "secret body",
            MemoryState::Active,
            Sensitivity::Secret,
        ))
        .await
        .unwrap();
    store
        .set_settings(ws.id, serde_json::json!({"memory": {"enabled": true}}))
        .await
        .unwrap();

    let dir = TempDir::new().unwrap();
    let path = dir.path().join("test.sbotmem");
    let service = MemoryArchiveService::new(store.clone());
    let summary = service
        .export(ws.id, &path, ExportOptions::default())
        .await
        .unwrap();
    assert_eq!(summary.memories, 2);
    assert_eq!(summary.skipped_secret, 1);
    assert_eq!(summary.manifest.counts.memories, 2);
    assert_eq!(summary.manifest.counts.turns, 0);

    let inspected = service.inspect(&path).unwrap();
    assert_eq!(inspected.format, "sbotmem");
    assert_eq!(inspected.schema_version, 1);
    assert_eq!(inspected.checksums.len(), 2);
    assert!(inspected.checksums.contains_key("memories.jsonl"));
    assert!(inspected.checksums.contains_key("settings.json"));
    assert_eq!(inspected.checksums["memories.jsonl"].len(), 64);

    // A default import must not surface the excluded secret.
    let (target, target_ws) = setup().await;
    let target_service = MemoryArchiveService::new(target.clone());
    let imported = target_service
        .import(
            target_ws.id,
            &path,
            ImportOptions {
                promote_imported: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(imported.inserted, 2);
    let memories = target.list_memories(target_ws.id, None).await.unwrap();
    assert_eq!(memories.len(), 2);
    assert!(
        memories
            .iter()
            .all(|memory| memory.sensitivity != Sensitivity::Secret)
    );
    assert!(
        memories
            .iter()
            .any(|memory| memory.state == MemoryState::Archived)
    );
}

#[tokio::test]
async fn dry_run_reports_without_writing() {
    let (store, ws) = setup().await;
    store
        .insert_memory(memory(
            ws.id,
            "Active",
            "active body",
            MemoryState::Active,
            Sensitivity::Internal,
        ))
        .await
        .unwrap();
    store
        .insert_memory(memory(
            ws.id,
            "Archived",
            "archived body",
            MemoryState::Archived,
            Sensitivity::Internal,
        ))
        .await
        .unwrap();

    let dir = TempDir::new().unwrap();
    let service = MemoryArchiveService::new(store.clone());
    let path = export_to(&service, ws.id, &dir, ExportOptions::default()).await;

    let (target, target_ws) = setup().await;
    let target_service = MemoryArchiveService::new(target.clone());
    let summary = target_service
        .import(
            target_ws.id,
            &path,
            ImportOptions {
                mode: ImportMode::DryRun,
                promote_imported: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(summary.mode, ImportMode::DryRun);
    assert_eq!(summary.read, 2);
    assert_eq!(summary.inserted, 2);
    assert_eq!(summary.duplicates, 0);
    assert_eq!(summary.quarantined, 0);
    assert_eq!(summary.replaced, 0);
    assert!(summary.errors.is_empty());
    assert!(
        target
            .list_memories(target_ws.id, None)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn merge_promote_restores_content_and_assigns_new_ids() {
    let (store, ws) = setup().await;
    let active = memory(
        ws.id,
        "Pricing",
        "Pricing is $19",
        MemoryState::Active,
        Sensitivity::Internal,
    );
    let archived = memory(
        ws.id,
        "Archive",
        "old archived fact",
        MemoryState::Archived,
        Sensitivity::Internal,
    );
    let original_ids: HashSet<MemoryId> = [active.id, archived.id].into_iter().collect();
    store.insert_memory(active.clone()).await.unwrap();
    store.insert_memory(archived.clone()).await.unwrap();

    let dir = TempDir::new().unwrap();
    let service = MemoryArchiveService::new(store.clone());
    let path = export_to(&service, ws.id, &dir, ExportOptions::default()).await;

    store.delete_memory(active.id).await.unwrap();
    store.delete_memory(archived.id).await.unwrap();

    let summary = service
        .import(
            ws.id,
            &path,
            ImportOptions {
                promote_imported: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(summary.read, 2);
    assert_eq!(summary.inserted, 2);
    assert_eq!(summary.quarantined, 0);

    let memories = store.list_memories(ws.id, None).await.unwrap();
    assert_eq!(memories.len(), 2);
    assert!(
        memories
            .iter()
            .all(|memory| !original_ids.contains(&memory.id))
    );

    let pricing = memories
        .iter()
        .find(|memory| memory.title == "Pricing")
        .unwrap();
    assert_eq!(pricing.content, "Pricing is $19");
    assert_eq!(pricing.scope, MemoryScope::Workspace);
    assert_eq!(pricing.source, MemorySource::Import);
    assert_eq!(pricing.source_ref.as_deref(), Some("conv_test"));
    assert_eq!(pricing.state, MemoryState::Active);

    let restored_archive = memories
        .iter()
        .find(|memory| memory.title == "Archive")
        .unwrap();
    assert_eq!(restored_archive.state, MemoryState::Archived);
}

#[tokio::test]
async fn reimport_skips_duplicates() {
    let (store, ws) = setup().await;
    let original = memory(
        ws.id,
        "Durable",
        "durable fact",
        MemoryState::Active,
        Sensitivity::Internal,
    );
    store.insert_memory(original.clone()).await.unwrap();

    let dir = TempDir::new().unwrap();
    let service = MemoryArchiveService::new(store.clone());
    let path = export_to(&service, ws.id, &dir, ExportOptions::default()).await;

    // Remove the rows, then restore through the import pipeline. A second
    // import of the same archive must be recognized as duplicates.
    store.delete_memory(original.id).await.unwrap();
    let options = ImportOptions {
        promote_imported: true,
        ..Default::default()
    };
    let first = service.import(ws.id, &path, options.clone()).await.unwrap();
    assert_eq!(first.inserted, 1);

    let second = service.import(ws.id, &path, options).await.unwrap();
    assert_eq!(second.read, 1);
    assert_eq!(second.inserted, 0);
    assert_eq!(second.duplicates, 1);
    assert_eq!(store.list_memories(ws.id, None).await.unwrap().len(), 1);
}

#[tokio::test]
async fn replace_scope_requires_confirmation_and_replaces() {
    let (store, ws) = setup().await;
    let archived = memory(
        ws.id,
        "Kept",
        "kept archived content",
        MemoryState::Active,
        Sensitivity::Internal,
    );
    store.insert_memory(archived.clone()).await.unwrap();

    let dir = TempDir::new().unwrap();
    let service = MemoryArchiveService::new(store.clone());
    let path = export_to(&service, ws.id, &dir, ExportOptions::default()).await;

    let local_only = memory(
        ws.id,
        "Old local",
        "local only content",
        MemoryState::Active,
        Sensitivity::Internal,
    );
    store.insert_memory(local_only).await.unwrap();

    let wrong = service
        .import(
            ws.id,
            &path,
            ImportOptions {
                mode: ImportMode::ReplaceScope,
                confirm: Some("ws_not_mine".to_owned()),
                ..Default::default()
            },
        )
        .await;
    assert!(matches!(wrong, Err(ArchiveError::ConfirmationMismatch)));

    let missing = service
        .import(
            ws.id,
            &path,
            ImportOptions {
                mode: ImportMode::ReplaceScope,
                confirm: None,
                ..Default::default()
            },
        )
        .await;
    assert!(matches!(missing, Err(ArchiveError::ConfirmationRequired)));
    assert_eq!(store.list_memories(ws.id, None).await.unwrap().len(), 2);

    let summary = service
        .import(
            ws.id,
            &path,
            ImportOptions {
                mode: ImportMode::ReplaceScope,
                promote_imported: true,
                confirm: Some(ws.id.to_string()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(summary.replaced, 2);
    assert_eq!(summary.inserted, 1);

    let memories = store.list_memories(ws.id, None).await.unwrap();
    assert_eq!(memories.len(), 1);
    assert_eq!(memories[0].content, "kept archived content");
    assert_ne!(memories[0].id, archived.id);
}

#[tokio::test]
async fn corrupt_archive_is_rejected_before_writes() {
    let (store, ws) = setup().await;
    store
        .insert_memory(memory(
            ws.id,
            "Integrity",
            "integrity content",
            MemoryState::Active,
            Sensitivity::Internal,
        ))
        .await
        .unwrap();

    let dir = TempDir::new().unwrap();
    let service = MemoryArchiveService::new(store.clone());
    let path = export_to(&service, ws.id, &dir, ExportOptions::default()).await;

    let corrupt = dir.path().join("corrupt.sbotmem");
    rewrite_archive(
        &path,
        &corrupt,
        "memories.jsonl",
        b"{\"origin_id\":\"tampered\"}\n",
    );

    let (target, target_ws) = setup().await;
    let target_service = MemoryArchiveService::new(target.clone());
    let err = target_service
        .import(
            target_ws.id,
            &corrupt,
            ImportOptions {
                promote_imported: true,
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, ArchiveError::ChecksumMismatch { .. }));
    assert!(
        target
            .list_memories(target_ws.id, None)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn future_schema_version_is_rejected() {
    let (store, ws) = setup().await;
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("future.sbotmem");

    let mut jsonl = serde_json::to_vec(&record_json("mem_future", "future content")).unwrap();
    jsonl.push(b'\n');
    write_archive(
        &path,
        &manifest(ws.id, 2),
        &[("memories.jsonl", jsonl.as_slice())],
    );

    let service = MemoryArchiveService::new(store.clone());
    let err = service
        .import(ws.id, &path, ImportOptions::default())
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        ArchiveError::UnsupportedVersion { found: 2, max: 1 }
    ));
    assert!(service.inspect(&path).is_err());
    assert!(store.list_memories(ws.id, None).await.unwrap().is_empty());
}

#[tokio::test]
async fn secret_entries_require_opt_in_and_stay_quarantined() {
    let (store, ws) = setup().await;
    store
        .insert_memory(memory(
            ws.id,
            "Normal",
            "normal content",
            MemoryState::Active,
            Sensitivity::Internal,
        ))
        .await
        .unwrap();
    store
        .insert_memory(memory(
            ws.id,
            "Credential",
            "credential content",
            MemoryState::Active,
            Sensitivity::Secret,
        ))
        .await
        .unwrap();

    let dir = TempDir::new().unwrap();
    let service = MemoryArchiveService::new(store.clone());
    let path = export_to(
        &service,
        ws.id,
        &dir,
        ExportOptions {
            include_secret: true,
            ..Default::default()
        },
    )
    .await;
    let inspected = service.inspect(&path).unwrap();
    assert_eq!(inspected.counts.memories, 2);

    // Default import skips the secret entry entirely.
    let (skip_store, skip_ws) = setup().await;
    let skip_service = MemoryArchiveService::new(skip_store.clone());
    let skipped = skip_service
        .import(
            skip_ws.id,
            &path,
            ImportOptions {
                promote_imported: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(skipped.inserted, 1);
    assert!(
        skip_store
            .list_memories(skip_ws.id, None)
            .await
            .unwrap()
            .iter()
            .all(|memory| memory.sensitivity != Sensitivity::Secret)
    );

    // Opting in imports the secret as quarantined `candidate`, never active.
    let (include_store, include_ws) = setup().await;
    let include_service = MemoryArchiveService::new(include_store.clone());
    let included = include_service
        .import(
            include_ws.id,
            &path,
            ImportOptions {
                include_secret: true,
                promote_imported: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(included.inserted, 2);
    assert_eq!(included.quarantined, 1);

    let memories = include_store
        .list_memories(include_ws.id, None)
        .await
        .unwrap();
    let secret = memories
        .iter()
        .find(|memory| memory.sensitivity == Sensitivity::Secret)
        .unwrap();
    assert_eq!(secret.state, MemoryState::Candidate);
}

#[tokio::test]
async fn invalid_memory_line_reports_error_and_keeps_valid_entries() {
    let (store, ws) = setup().await;
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("invalid-line.sbotmem");

    let first = serde_json::to_string(&record_json("mem_one", "first valid body")).unwrap();
    let second = serde_json::to_string(&record_json("mem_two", "second valid body")).unwrap();
    let jsonl = format!("{first}\n{{ not json\n{second}\n");
    write_archive(
        &path,
        &manifest(ws.id, 1),
        &[("memories.jsonl", jsonl.as_bytes())],
    );

    let service = MemoryArchiveService::new(store.clone());
    let summary = service
        .import(
            ws.id,
            &path,
            ImportOptions {
                promote_imported: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(summary.read, 2);
    assert_eq!(summary.inserted, 2);
    assert_eq!(summary.errors.len(), 1);
    assert!(summary.errors[0].contains("line 2"));
    let memories = store.list_memories(ws.id, None).await.unwrap();
    assert_eq!(memories.len(), 2);
    let first = memories
        .iter()
        .find(|memory| memory.content == "first valid body")
        .unwrap();
    assert_eq!(first.source_ref.as_deref(), Some("import:mem_one"));
    assert_eq!(first.source, MemorySource::Import);
}
