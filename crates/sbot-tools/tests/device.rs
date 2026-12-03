//! Device tools (`clipboard.*`, `screenshot.capture`) with injected backends.
//!
//! Every backend here is a temporary shell script, so the tests never touch a
//! real clipboard, display or `PATH`. Tests that execute scripts are Unix-only;
//! registry/validation assertions run everywhere.

#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::json;

use sbot_domain::RiskLevel;
#[cfg(unix)]
use sbot_tools::MAX_CLIPBOARD_BYTES;
use sbot_tools::{
    CaptureRegion, ClipboardBackend, ClipboardReadTool, ClipboardWriteTool,
    CommandClipboardBackend, CommandScreenshotBackend, CommandSpec, DeviceTools, ScreenshotBackend,
    ToolContext, ToolError, ToolRegistry,
};

#[cfg(unix)]
const TINY_PNG: [u8; 70] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0x64, 0x60, 0xf8, 0x5f,
    0x0f, 0x00, 0x02, 0x87, 0x01, 0x80, 0xeb, 0x47, 0xba, 0x92, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

fn registry_with(device: DeviceTools) -> ToolRegistry {
    let mut registry = ToolRegistry::new();
    registry.register(device.clipboard_read());
    registry.register(device.clipboard_write());
    registry.register(device.screenshot_capture());
    registry
}

#[cfg(unix)]
fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    // Install via temp+rename so a concurrent fork cannot inherit a writable
    // descriptor for the final path and make exec fail with ETXTBSY.
    let temporary = dir.join(format!(".{name}.tmp-{}", std::process::id()));
    std::fs::write(&temporary, format!("#!/bin/sh\n{body}\n")).unwrap();
    let mut permissions = std::fs::metadata(&temporary).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&temporary, permissions).unwrap();
    std::fs::rename(&temporary, &path).unwrap();
    path
}

#[cfg(unix)]
fn clipboard_device(read: CommandSpec, write: CommandSpec) -> DeviceTools {
    DeviceTools::new().with_clipboard_backend(Arc::new(CommandClipboardBackend::new(read, write)))
}

#[cfg(unix)]
fn screenshot_device(spec: CommandSpec) -> DeviceTools {
    DeviceTools::new().with_screenshot_backend(Arc::new(CommandScreenshotBackend::new(spec)))
}

#[cfg(unix)]
fn png_2x3() -> Vec<u8> {
    let mut png = TINY_PNG.to_vec();
    png[16..20].copy_from_slice(&2u32.to_be_bytes());
    png[20..24].copy_from_slice(&3u32.to_be_bytes());
    png
}

#[cfg(unix)]
#[tokio::test]
async fn clipboard_read_returns_text_and_metadata() {
    let scripts = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let read = write_script(scripts.path(), "fake-wl-paste", "printf 'hello clipboard'");
    let write = write_script(scripts.path(), "fake-wl-copy", "cat >/dev/null");
    let registry = registry_with(clipboard_device(
        CommandSpec::new(read),
        CommandSpec::new(write),
    ));
    let ctx = ToolContext::new(workspace.path()).unwrap();

    let output = registry
        .execute("clipboard.read", ctx, json!({}))
        .await
        .unwrap();
    assert_eq!(output.content, "hello clipboard");
    assert_eq!(output.metadata["length"], 15);
    assert_eq!(output.metadata["truncated"], false);
    assert_eq!(output.metadata["backend"], "fake-wl-paste");
    assert!(output.affected.is_none());
    assert!(!output.reversible);
}

#[cfg(unix)]
#[tokio::test]
async fn clipboard_read_truncates_at_one_mib() {
    let scripts = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let big = scripts.path().join("big.txt");
    std::fs::write(&big, vec![b'a'; MAX_CLIPBOARD_BYTES + 32]).unwrap();
    let read = write_script(scripts.path(), "read-big", "cat \"$1\"");
    let write = write_script(scripts.path(), "write", "cat >/dev/null");
    let registry = registry_with(clipboard_device(
        CommandSpec::new(read).arg(big),
        CommandSpec::new(write),
    ));
    let ctx = ToolContext::new(workspace.path()).unwrap();

    let output = registry
        .execute("clipboard.read", ctx, json!({}))
        .await
        .unwrap();
    assert_eq!(output.content.len(), MAX_CLIPBOARD_BYTES);
    assert_eq!(output.metadata["length"], MAX_CLIPBOARD_BYTES);
    assert_eq!(output.metadata["truncated"], true);
    assert!(output.content.bytes().all(|byte| byte == b'a'));
}

#[cfg(unix)]
#[tokio::test]
async fn clipboard_read_empty_clipboard_is_empty_content() {
    let scripts = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let empty = write_script(scripts.path(), "empty-read", "exit 0");
    let write = write_script(scripts.path(), "write", "cat >/dev/null");
    let registry = registry_with(clipboard_device(
        CommandSpec::new(empty),
        CommandSpec::new(write),
    ));
    let ctx = ToolContext::new(workspace.path()).unwrap();

    let output = registry
        .execute("clipboard.read", ctx, json!({}))
        .await
        .unwrap();
    assert_eq!(output.content, "");
    assert_eq!(output.metadata["length"], 0);
    assert_eq!(output.metadata["truncated"], false);
}

#[cfg(unix)]
#[tokio::test]
async fn clipboard_write_passes_text_on_stdin_without_leaking_it() {
    let scripts = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let captured = scripts.path().join("captured.txt");
    let write = write_script(scripts.path(), "fake-wl-copy", "cat > \"$1\"");
    let read = write_script(scripts.path(), "read", "exit 0");
    let registry = registry_with(clipboard_device(
        CommandSpec::new(read),
        CommandSpec::new(write).arg(captured.clone()),
    ));
    let ctx = ToolContext::new(workspace.path()).unwrap();
    let text = "secret clipboard text";

    let output = registry
        .execute("clipboard.write", ctx, json!({ "text": text }))
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(&captured).unwrap(), text);
    assert_eq!(output.metadata["length"], text.len());
    assert_eq!(output.metadata["backend"], "fake-wl-copy");
    // The payload is never echoed into model-facing content or metadata.
    assert!(!output.content.contains(text));
    assert!(
        !serde_json::to_string(&output.metadata)
            .unwrap()
            .contains(text)
    );
    assert!(output.affected.is_none());
    assert!(!output.reversible);
    assert!(output.compensator.is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn clipboard_write_failure_redacts_text_from_stderr() {
    let scripts = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let write = write_script(
        scripts.path(),
        "failing-write",
        "input=$(cat)\nprintf 'clipboard failed: %s' \"$input\" >&2\nexit 7",
    );
    let read = write_script(scripts.path(), "read", "exit 0");
    let registry = registry_with(clipboard_device(
        CommandSpec::new(read),
        CommandSpec::new(write),
    ));
    let ctx = ToolContext::new(workspace.path()).unwrap();
    let secret = "top-secret-clipboard-value";

    let error = registry
        .execute("clipboard.write", ctx, json!({ "text": secret }))
        .await
        .unwrap_err();
    assert!(matches!(error, ToolError::Internal(_)));
    let message = error.to_string();
    assert!(
        !message.contains(secret),
        "error leaked clipboard text: {message}"
    );
    assert!(
        message.contains("[redacted]"),
        "error was not redacted: {message}"
    );
    assert!(message.contains("code 7"));
}

#[tokio::test]
async fn clipboard_missing_backend_is_unsupported() {
    let workspace = tempfile::tempdir().unwrap();
    let registry = registry_with(DeviceTools::new().without_clipboard_backend());
    let ctx = ToolContext::new(workspace.path()).unwrap();

    for (tool, args) in [
        ("clipboard.read", json!({})),
        ("clipboard.write", json!({ "text": "x" })),
    ] {
        let error = registry.execute(tool, ctx.clone(), args).await.unwrap_err();
        assert!(matches!(error, ToolError::Unsupported(_)));
        let message = error.to_string();
        assert!(
            message.contains("desktop session") || message.contains("unavailable"),
            "unexpected message: {message}"
        );
        if cfg!(target_os = "linux") {
            assert!(message.contains("install wl-clipboard"), "{message}");
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn screenshot_capture_writes_png_metadata_and_cleans_temp() {
    let scripts = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let fixture = scripts.path().join("fixture.png");
    std::fs::write(&fixture, png_2x3()).unwrap();
    let record = scripts.path().join("temp-path.txt");
    let script = write_script(
        scripts.path(),
        "fake-screencapture",
        "cp \"$1\" \"$3\"\nprintf '%s' \"$3\" > \"$2\"",
    );
    let registry = registry_with(screenshot_device(
        CommandSpec::new(script)
            .with_label("fake-screenshot")
            .arg(fixture)
            .arg(record.clone()),
    ));
    let ctx = ToolContext::new(workspace.path()).unwrap();

    let output = registry
        .execute(
            "screenshot.capture",
            ctx,
            json!({
                "path": "shots/out.png",
                "region": { "x": 1, "y": 2, "width": 10, "height": 20 },
                "display": 0
            }),
        )
        .await
        .unwrap();

    let target = workspace.path().join("shots/out.png");
    let bytes = std::fs::read(&target).unwrap();
    assert_eq!(bytes, png_2x3());
    assert_eq!(&bytes[..8], &TINY_PNG[..8]);
    assert_eq!(output.metadata["path"], "shots/out.png");
    assert_eq!(output.metadata["bytes"], bytes.len());
    assert_eq!(output.metadata["width"], 2);
    assert_eq!(output.metadata["height"], 3);
    assert_eq!(output.metadata["backend"], "fake-screenshot");
    assert_eq!(output.metadata["region"]["width"], 10);
    assert_eq!(output.metadata["display"], 0);
    assert_eq!(output.metadata["sha256"].as_str().unwrap().len(), 64);
    assert!(output.metadata["backup_path"].as_str().is_some());
    assert_eq!(output.affected.as_deref(), Some("shots/out.png"));
    let preview = output.preview.expect("preview");
    assert!(preview.contains("2x3"), "{preview}");
    assert!(output.reversible);
    assert_eq!(output.compensator.as_deref(), Some("fs.restore"));

    let temp = std::fs::read_to_string(&record).unwrap();
    assert!(
        !Path::new(&temp).exists(),
        "temp file was not removed: {temp}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn screenshot_capture_backup_is_restorable_by_fs_restore() {
    let scripts = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let fixture = scripts.path().join("fixture.png");
    std::fs::write(&fixture, png_2x3()).unwrap();
    let old = TINY_PNG.to_vec();
    std::fs::write(workspace.path().join("shot.png"), &old).unwrap();
    let script = write_script(scripts.path(), "fake-shot", "cp \"$1\" \"$2\"");
    let registry = registry_with(screenshot_device(CommandSpec::new(script).arg(fixture)));
    let ctx = ToolContext::new(workspace.path()).unwrap();

    let output = registry
        .execute(
            "screenshot.capture",
            ctx.clone(),
            json!({ "path": "shot.png" }),
        )
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(workspace.path().join("shot.png")).unwrap(),
        png_2x3()
    );
    let backup = output.metadata["backup_path"].as_str().unwrap().to_owned();
    assert!(workspace.path().join(&backup).exists());

    ToolRegistry::builtin()
        .execute("fs.restore", ctx, json!({ "backup": backup }))
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(workspace.path().join("shot.png")).unwrap(),
        old
    );
}

#[cfg(unix)]
#[tokio::test]
async fn screenshot_capture_rejects_corrupt_backend_output() {
    let scripts = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let script = write_script(
        scripts.path(),
        "corrupt-shot",
        "printf 'not a png' > \"$1\"",
    );
    let registry = registry_with(screenshot_device(CommandSpec::new(script)));
    let ctx = ToolContext::new(workspace.path()).unwrap();

    let error = registry
        .execute("screenshot.capture", ctx, json!({ "path": "out.png" }))
        .await
        .unwrap_err();
    assert!(matches!(error, ToolError::Internal(_)));
    assert!(error.to_string().contains("PNG"), "{error}");
    assert!(!workspace.path().join("out.png").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn screenshot_capture_validates_region_path_and_display() {
    let scripts = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let script = write_script(scripts.path(), "noop-shot", "exit 0");
    let registry = registry_with(screenshot_device(CommandSpec::new(script)));
    let ctx = ToolContext::new(workspace.path()).unwrap();

    let cases = [
        json!({ "path": "../escape.png" }),
        json!({ "path": "out.jpg" }),
        json!({ "path": "out.png", "display": -1 }),
        json!({ "path": "out.png", "region": { "x": -1, "y": 0, "width": 1, "height": 1 } }),
        json!({ "path": "out.png", "region": { "x": 0, "y": 0, "width": 0, "height": 1 } }),
        json!({ "path": "out.png", "region": { "x": 0, "y": 0, "width": 1, "height": 10_001 } }),
        json!({ "path": "out.png", "region": { "x": 0, "y": 0, "width": 1, "height": 1, "z": 2 } }),
        json!({ "path": "out.png", "extra": true }),
    ];
    for args in cases {
        let error = registry
            .execute("screenshot.capture", ctx.clone(), args.clone())
            .await
            .unwrap_err();
        if args["path"] == "../escape.png" {
            assert!(
                matches!(error, ToolError::PathOutsideWorkspace { .. }),
                "{args}: {error}"
            );
        } else {
            assert!(
                matches!(error, ToolError::InvalidArguments { .. }),
                "{args}: {error}"
            );
        }
    }
}

#[tokio::test]
async fn screenshot_missing_backend_is_unsupported() {
    let workspace = tempfile::tempdir().unwrap();
    let registry = registry_with(DeviceTools::new().without_screenshot_backend());
    let ctx = ToolContext::new(workspace.path()).unwrap();

    let error = registry
        .execute("screenshot.capture", ctx, json!({ "path": "out.png" }))
        .await
        .unwrap_err();
    assert!(matches!(error, ToolError::Unsupported(_)));
    let message = error.to_string();
    assert!(
        message.contains("desktop session") || message.contains("unavailable"),
        "unexpected message: {message}"
    );
}

#[test]
fn registry_exposes_device_tools_with_risk_and_complete_schemas() {
    let registry = ToolRegistry::builtin();
    for name in ["clipboard.read", "clipboard.write", "screenshot.capture"] {
        assert!(registry.contains(name), "{name} missing");
        let definition = registry.definition(name).unwrap();
        assert_eq!(definition["parameters"]["type"], "object");
        assert_eq!(
            definition["parameters"]["additionalProperties"], false,
            "{name} schema must be closed"
        );
        assert!(
            definition["parameters"]["properties"]
                .get("selector")
                .is_none(),
            "{name} must not expose selectors"
        );
    }

    assert_eq!(registry.risk("clipboard.read", &json!({})), RiskLevel::R0);
    assert_eq!(
        registry.risk("clipboard.write", &json!({ "text": "x" })),
        RiskLevel::R1
    );
    assert_eq!(
        registry.risk("screenshot.capture", &json!({ "path": "x.png" })),
        RiskLevel::R1
    );
    assert_eq!(
        registry.definition("clipboard.write").unwrap()["parameters"]["required"],
        json!(["text"])
    );
    assert_eq!(
        registry.definition("screenshot.capture").unwrap()["parameters"]["required"],
        json!(["path"])
    );
}

#[test]
fn injected_backend_types_are_constructible() {
    let read = CommandSpec::new("read").with_label("read");
    let write = CommandSpec::new("write").with_label("write");
    let backend: Arc<dyn ClipboardBackend> =
        Arc::new(CommandClipboardBackend::new(read.clone(), write.clone()));
    assert_eq!(backend.read_label(), "read");

    let _: ClipboardReadTool = DeviceTools::new()
        .with_clipboard_backend(backend)
        .clipboard_read();
    let _: ClipboardWriteTool = DeviceTools::new()
        .with_clipboard_backend(Arc::new(CommandClipboardBackend::new(read, write)))
        .clipboard_write();
    let shot: Arc<dyn ScreenshotBackend> =
        Arc::new(CommandScreenshotBackend::new(CommandSpec::new("shot")));
    assert_eq!(shot.label(), "shot");
    let region = CaptureRegion {
        x: 0,
        y: 0,
        width: 1,
        height: 1,
    };
    assert_eq!(region.width, 1);
}
