//! Integration tests for the M1-D3 document tools.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use sbot_domain::RiskLevel;
use sbot_tools::{ToolContext, ToolError, ToolOutput, ToolRegistry};

fn context(root: &Path) -> ToolContext {
    ToolContext::builder(root)
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap()
}

async fn run(registry: &ToolRegistry, ctx: &ToolContext, tool: &str, args: Value) -> ToolOutput {
    registry
        .execute(tool, ctx.clone(), args)
        .await
        .unwrap_or_else(|err| panic!("{tool} failed: {err}"))
}

async fn expect_error(
    registry: &ToolRegistry,
    ctx: &ToolContext,
    tool: &str,
    args: Value,
) -> ToolError {
    match registry.execute(tool, ctx.clone(), args).await {
        Ok(output) => panic!("{tool} unexpectedly succeeded: {}", output.content),
        Err(err) => err,
    }
}

fn rows_of(output: &ToolOutput) -> Value {
    serde_json::from_str(&output.content).expect("rows json")
}

fn slides_of(output: &ToolOutput) -> Value {
    serde_json::from_str(&output.content).expect("slides json")
}

#[tokio::test]
async fn docx_write_read_roundtrip_and_restore() {
    let dir = tempfile::tempdir().unwrap();
    let registry = ToolRegistry::builtin();
    let ctx = context(dir.path());

    let first = vec![
        "第一段 <tag> & \"quoted\" 'apos'".to_owned(),
        "Second paragraph with > and < symbols".to_owned(),
    ];
    let write = run(
        &registry,
        &ctx,
        "docx.write",
        json!({ "path": "notes/roundtrip.docx", "paragraphs": first }),
    )
    .await;
    assert_eq!(write.affected.as_deref(), Some("notes/roundtrip.docx"));
    assert!(write.reversible);
    assert_eq!(write.compensator.as_deref(), Some("fs.restore"));
    assert_eq!(write.metadata["format"], "docx");
    assert_eq!(write.metadata["paragraphs"].as_u64(), Some(2));
    let first_backup = write.metadata["backup_path"].as_str().unwrap().to_owned();
    assert!(first_backup.starts_with(".sbot/undo/"));
    assert!(dir.path().join(&first_backup).is_file());

    let read = run(
        &registry,
        &ctx,
        "docx.read",
        json!({ "path": "notes/roundtrip.docx" }),
    )
    .await;
    assert_eq!(read.content, first.join("\n"));
    assert_eq!(read.metadata["paragraphs"].as_u64(), Some(2));
    assert_eq!(read.metadata["truncated"], false);
    assert!(read.metadata["bytes"].as_u64().unwrap() > 0);
    assert_eq!(read.metadata["format"], "docx");

    let overwrite = run(
        &registry,
        &ctx,
        "docx.write",
        json!({ "path": "notes/roundtrip.docx", "paragraphs": ["replacement"] }),
    )
    .await;
    let backup = overwrite.metadata["backup_path"]
        .as_str()
        .expect("backup path")
        .to_owned();
    assert_eq!(overwrite.metadata["created"], false);
    assert!(overwrite.metadata["previous_sha256"].is_string());
    assert!(dir.path().join(&backup).is_file());

    let replaced = run(
        &registry,
        &ctx,
        "docx.read",
        json!({ "path": "notes/roundtrip.docx" }),
    )
    .await;
    assert_eq!(replaced.content, "replacement");

    let restore = run(
        &registry,
        &ctx,
        "fs.restore",
        json!({ "backup": backup, "path": "notes/roundtrip.docx" }),
    )
    .await;
    assert_eq!(restore.metadata["restored"], true);

    let restored = run(
        &registry,
        &ctx,
        "docx.read",
        json!({ "path": "notes/roundtrip.docx" }),
    )
    .await;
    assert_eq!(restored.content, first.join("\n"));
}

#[tokio::test]
async fn docx_new_file_backup_removes_file_on_restore() {
    let dir = tempfile::tempdir().unwrap();
    let registry = ToolRegistry::builtin();
    let ctx = context(dir.path());

    let write = run(
        &registry,
        &ctx,
        "docx.write",
        json!({ "path": "fresh.docx", "content": "line one\nline two" }),
    )
    .await;
    assert_eq!(write.metadata["created"], true);
    let backup = write.metadata["backup_path"].as_str().unwrap().to_owned();

    let read = run(
        &registry,
        &ctx,
        "docx.read",
        json!({ "path": "fresh.docx" }),
    )
    .await;
    assert_eq!(read.content, "line one\nline two");

    let restore = run(
        &registry,
        &ctx,
        "fs.restore",
        json!({ "backup": backup, "path": "fresh.docx" }),
    )
    .await;
    assert_eq!(restore.metadata["removed"], true);
    assert!(!dir.path().join("fresh.docx").exists());
}

#[tokio::test]
async fn xlsx_write_read_roundtrip_with_gaps_and_bools() {
    let dir = tempfile::tempdir().unwrap();
    let registry = ToolRegistry::builtin();
    let ctx = context(dir.path());

    let write = run(
        &registry,
        &ctx,
        "xlsx.write",
        json!({
            "path": "books/data.xlsx",
            "sheets": [
                {
                    "name": "Data",
                    "rows": [
                        ["name", "score", "ok"],
                        ["alice", 42, true],
                        ["bob", 3.5, false],
                        [null, "x"],
                        [null, null, "gap"]
                    ]
                },
                {
                    "name": "Second & More",
                    "rows": [[1, 2], [3]]
                }
            ]
        }),
    )
    .await;
    assert_eq!(write.affected.as_deref(), Some("books/data.xlsx"));
    assert!(write.reversible);
    assert_eq!(write.compensator.as_deref(), Some("fs.restore"));
    assert_eq!(write.metadata["sheets"].as_u64(), Some(2));
    assert_eq!(write.metadata["rows"].as_u64(), Some(7));

    let first = run(
        &registry,
        &ctx,
        "xlsx.read",
        json!({ "path": "books/data.xlsx" }),
    )
    .await;
    assert_eq!(first.metadata["sheet"], "Data");
    assert_eq!(first.metadata["sheet_index"].as_u64(), Some(0));
    assert_eq!(first.metadata["rows"].as_u64(), Some(5));
    assert_eq!(
        rows_of(&first),
        json!([
            ["name", "score", "ok"],
            ["alice", 42, true],
            ["bob", 3.5, false],
            [null, "x"],
            [null, null, "gap"]
        ])
    );

    let by_name = run(
        &registry,
        &ctx,
        "xlsx.read",
        json!({ "path": "books/data.xlsx", "sheet": "Second & More" }),
    )
    .await;
    assert_eq!(by_name.metadata["sheet"], "Second & More");
    assert_eq!(by_name.metadata["sheet_index"].as_u64(), Some(1));
    assert_eq!(rows_of(&by_name), json!([[1, 2], [3]]));

    let by_index = run(
        &registry,
        &ctx,
        "xlsx.read",
        json!({ "path": "books/data.xlsx", "sheet": 1 }),
    )
    .await;
    assert_eq!(rows_of(&by_index), rows_of(&by_name));

    let limited = run(
        &registry,
        &ctx,
        "xlsx.read",
        json!({ "path": "books/data.xlsx", "max_rows": 2 }),
    )
    .await;
    assert_eq!(limited.metadata["rows"].as_u64(), Some(2));
    assert_eq!(limited.metadata["truncated"], true);
    assert_eq!(
        rows_of(&limited),
        json!([["name", "score", "ok"], ["alice", 42, true]])
    );

    let missing = expect_error(
        &registry,
        &ctx,
        "xlsx.read",
        json!({ "path": "books/data.xlsx", "sheet": "Nope" }),
    )
    .await;
    assert!(missing.to_string().contains("not found"));
}

#[tokio::test]
async fn pptx_write_read_roundtrip_across_slides() {
    let dir = tempfile::tempdir().unwrap();
    let registry = ToolRegistry::builtin();
    let ctx = context(dir.path());

    let write = run(
        &registry,
        &ctx,
        "pptx.write",
        json!({
            "path": "decks/demo.pptx",
            "slides": [
                { "title": "First <slide> & more", "bullets": ["one", "two"] },
                { "title": "Second 幻灯片", "bullets": ["three"] }
            ]
        }),
    )
    .await;
    assert_eq!(write.affected.as_deref(), Some("decks/demo.pptx"));
    assert!(write.reversible);
    assert_eq!(write.metadata["slides"].as_u64(), Some(2));

    let read = run(
        &registry,
        &ctx,
        "pptx.read",
        json!({ "path": "decks/demo.pptx" }),
    )
    .await;
    assert_eq!(read.metadata["slides"].as_u64(), Some(2));
    assert_eq!(read.metadata["truncated"], false);

    let slides = slides_of(&read);
    let slides = slides.as_array().expect("slides array");
    assert_eq!(slides.len(), 2);
    assert_eq!(slides[0]["slide"], 1);
    assert_eq!(slides[0]["title"], "First <slide> & more");
    assert_eq!(slides[0]["lines"], json!(["one", "two"]));
    assert_eq!(slides[1]["slide"], 2);
    assert_eq!(slides[1]["title"], "Second 幻灯片");
    assert_eq!(slides[1]["lines"], json!(["three"]));
}

#[tokio::test]
async fn pdf_write_read_roundtrip_and_non_pdf_error() {
    let dir = tempfile::tempdir().unwrap();
    let registry = ToolRegistry::builtin();
    let ctx = context(dir.path());

    let lines: Vec<String> = (1..=120)
        .map(|index| format!("Line {index} of the generated test document."))
        .collect();
    let write = run(
        &registry,
        &ctx,
        "pdf.write",
        json!({ "path": "reports/report.pdf", "title": "SBOT Report", "lines": lines }),
    )
    .await;
    assert_eq!(write.affected.as_deref(), Some("reports/report.pdf"));
    assert!(write.reversible);
    assert_eq!(write.compensator.as_deref(), Some("fs.restore"));
    assert!(write.metadata["pages"].as_u64().unwrap() > 1);

    let read = run(
        &registry,
        &ctx,
        "pdf.read",
        json!({ "path": "reports/report.pdf" }),
    )
    .await;
    assert!(read.content.contains("SBOT Report"));
    assert!(
        read.content
            .contains("Line 1 of the generated test document.")
    );
    assert!(
        read.content
            .contains("Line 120 of the generated test document.")
    );
    assert!(read.metadata["pages"].as_u64().unwrap() > 1);
    assert_eq!(read.metadata["truncated"], false);

    let limited = run(
        &registry,
        &ctx,
        "pdf.read",
        json!({ "path": "reports/report.pdf", "max_pages": 1 }),
    )
    .await;
    assert_eq!(limited.metadata["pages"].as_u64(), Some(1));
    assert_eq!(limited.metadata["truncated"], true);
    assert!(limited.content.contains("SBOT Report"));

    run(
        &registry,
        &ctx,
        "fs.write",
        json!({ "path": "not-a-pdf.txt", "content": "this is definitely not a pdf" }),
    )
    .await;
    let error = expect_error(
        &registry,
        &ctx,
        "pdf.read",
        json!({ "path": "not-a-pdf.txt" }),
    )
    .await;
    assert!(matches!(error, ToolError::InvalidArguments { .. }));
    assert!(error.to_string().contains("PDF"));
}

#[tokio::test]
async fn document_tools_reject_paths_outside_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let registry = ToolRegistry::builtin();
    let ctx = context(dir.path());

    let outside_file = outside.path().join("escape.docx");
    std::fs::write(&outside_file, b"outside").unwrap();

    let read_cases = [
        ("docx.read", json!({ "path": "../escape.docx" })),
        ("xlsx.read", json!({ "path": "../escape.xlsx" })),
        ("pptx.read", json!({ "path": "../escape.pptx" })),
        ("pdf.read", json!({ "path": "../escape.pdf" })),
    ];
    for (tool, args) in read_cases {
        let error = expect_error(&registry, &ctx, tool, args).await;
        assert!(
            matches!(error, ToolError::PathOutsideWorkspace { .. }),
            "{tool}: {error}"
        );
    }

    let write_cases = [
        (
            "docx.write",
            json!({ "path": "../escape.docx", "paragraphs": ["x"] }),
        ),
        (
            "xlsx.write",
            json!({
                "path": "../escape.xlsx",
                "sheets": [{ "name": "S", "rows": [[1]] }]
            }),
        ),
        (
            "pptx.write",
            json!({
                "path": "../escape.pptx",
                "slides": [{ "title": "t", "bullets": ["b"] }]
            }),
        ),
        (
            "pdf.write",
            json!({ "path": "../escape.pdf", "content": "x" }),
        ),
    ];
    for (tool, args) in write_cases {
        let error = expect_error(&registry, &ctx, tool, args).await;
        assert!(
            matches!(error, ToolError::PathOutsideWorkspace { .. }),
            "{tool}: {error}"
        );
    }

    let absolute = outside_file.to_string_lossy().into_owned();
    let error = expect_error(
        &registry,
        &ctx,
        "docx.write",
        json!({ "path": absolute, "content": "x" }),
    )
    .await;
    assert!(matches!(error, ToolError::PathOutsideWorkspace { .. }));
}

#[tokio::test]
async fn document_tools_validate_extensions_on_write() {
    let dir = tempfile::tempdir().unwrap();
    let registry = ToolRegistry::builtin();
    let ctx = context(dir.path());

    let error = expect_error(
        &registry,
        &ctx,
        "docx.write",
        json!({ "path": "wrong.txt", "content": "x" }),
    )
    .await;
    assert!(matches!(error, ToolError::InvalidArguments { .. }));
    assert!(error.to_string().contains(".docx"));

    let error = expect_error(
        &registry,
        &ctx,
        "pdf.write",
        json!({ "path": "wrong.docx", "content": "x" }),
    )
    .await;
    assert!(matches!(error, ToolError::InvalidArguments { .. }));
    assert!(!dir.path().join("wrong.docx").exists());
}

#[tokio::test]
async fn registry_exposes_document_tools_with_risk_levels() {
    let registry = ToolRegistry::builtin();
    let reads = ["docx.read", "xlsx.read", "pptx.read", "pdf.read"];
    let writes = ["docx.write", "xlsx.write", "pptx.write", "pdf.write"];

    for name in reads.iter().chain(writes.iter()) {
        assert!(registry.contains(name), "missing tool {name}");
        let definition = registry.definition(name).expect("definition");
        assert_eq!(definition["name"], *name);
        assert_eq!(definition["parameters"]["type"], "object");
        let required = definition["parameters"]["required"]
            .as_array()
            .expect("required array");
        assert!(required.iter().any(|value| value == "path"));
    }

    for name in reads {
        assert_eq!(registry.risk(name, &json!({ "path": "x" })), RiskLevel::R0);
    }
    for name in writes {
        assert_eq!(registry.risk(name, &json!({ "path": "x" })), RiskLevel::R1);
    }

    let names = registry.names();
    for expected in [
        "docx.read",
        "docx.write",
        "fs.read",
        "fs.restore",
        "fs.write",
        "pdf.read",
        "pdf.write",
        "pptx.read",
        "pptx.write",
        "xlsx.read",
        "xlsx.write",
    ] {
        assert!(names.contains(&expected), "missing {expected}");
    }
}
