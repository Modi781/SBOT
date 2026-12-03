//! Tests for `SandboxPolicy` validation, macOS profile generation, Linux
//! Landlock enforcement, Unix limits metadata and `shell.exec` integration.

use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
use std::time::Duration;

use serde_json::json;

#[cfg(target_os = "macos")]
use sbot_tools::seatbelt_profile;
use sbot_tools::{
    NetworkPolicy, Sandbox, SandboxPolicy, ToolContext, ToolOutput, ToolRegistry,
    default_read_roots, default_write_roots,
};

fn context(root: &Path, policy: SandboxPolicy) -> ToolContext {
    ToolContext::builder(root)
        .timeout(Duration::from_secs(10))
        .sandbox(policy)
        .build()
        .unwrap()
}

async fn run(registry: &ToolRegistry, ctx: &ToolContext, command: &str) -> ToolOutput {
    registry
        .execute("shell.exec", ctx.clone(), json!({ "command": command }))
        .await
        .unwrap()
}

fn mechanism() -> &'static str {
    #[cfg(target_os = "linux")]
    {
        "landlock"
    }
    #[cfg(target_os = "macos")]
    {
        "seatbelt"
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        "none"
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    a == b
        || std::fs::canonicalize(a)
            .map(|canonical| canonical == b)
            .unwrap_or(false)
        || std::fs::canonicalize(b)
            .map(|canonical| canonical == a)
            .unwrap_or(false)
}

/// Policy that allows only the workspace plus system read roots. Neither the
/// temp dir nor other workspace siblings are readable or writable.
#[cfg(target_os = "linux")]
fn confined_policy(workspace: &Path) -> SandboxPolicy {
    let mut read_roots = vec![workspace.to_path_buf()];
    read_roots.extend(sbot_tools::system_read_roots());
    SandboxPolicy {
        read_roots,
        write_roots: vec![workspace.to_path_buf()],
        ..SandboxPolicy::default()
    }
}

#[test]
fn default_policy_is_enabled_and_serde_friendly() {
    let policy = SandboxPolicy::default();
    assert!(policy.enabled);
    assert_eq!(policy.network, NetworkPolicy::Deny);
    assert_eq!(policy.max_memory_mb, Some(1024));
    assert_eq!(policy.max_cpu_secs, Some(60));
    assert_eq!(policy.max_processes, Some(256));
    assert!(policy.allow_exec);

    let temp = std::env::temp_dir();
    assert!(policy.read_roots.iter().any(|root| same_path(root, &temp)));
    assert!(policy.write_roots.iter().any(|root| same_path(root, &temp)));
    assert!(!policy.read_roots.is_empty());
    assert!(!policy.write_roots.is_empty());

    let encoded = serde_json::to_value(&policy).unwrap();
    let decoded: SandboxPolicy = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded, policy);

    assert!(default_read_roots().contains(&std::env::temp_dir()));
    assert_eq!(default_write_roots(), vec![std::env::temp_dir()]);
}

#[test]
fn validation_rejects_empty_missing_and_root_roots() {
    let dir = tempfile::tempdir().unwrap();

    let mut policy = SandboxPolicy::default();
    policy.read_roots.clear();
    assert!(policy.validate(dir.path()).is_err());

    let mut policy = SandboxPolicy::default();
    policy.write_roots.clear();
    assert!(policy.validate(dir.path()).is_err());

    let missing = dir.path().join("does-not-exist");
    assert!(SandboxPolicy::default().validate(&missing).is_err());
    assert!(
        Sandbox::new(SandboxPolicy::default(), &missing)
            .reason
            .is_some()
    );

    let mut policy = SandboxPolicy::default();
    policy.read_roots.push(missing.clone());
    assert!(policy.validate(dir.path()).is_err());

    let policy = SandboxPolicy {
        max_memory_mb: Some(0),
        ..SandboxPolicy::default()
    };
    assert!(policy.validate(dir.path()).is_err());

    let policy = SandboxPolicy {
        network: NetworkPolicy::Allowlist(vec!["bad host".to_string()]),
        ..SandboxPolicy::default()
    };
    assert!(policy.validate(dir.path()).is_err());

    #[cfg(unix)]
    {
        let policy = SandboxPolicy {
            write_roots: vec![PathBuf::from("/")],
            ..SandboxPolicy::default()
        };
        assert!(policy.validate(dir.path()).is_err());
        assert!(Sandbox::build(policy, dir.path()).policy_error().is_some());
    }
}

#[cfg(target_os = "macos")]
#[test]
fn seatbelt_profile_escapes_paths_and_denies_network() {
    let policy = SandboxPolicy {
        read_roots: vec![PathBuf::from("/tmp/read & \"weird\" <dir>")],
        write_roots: vec![PathBuf::from("/tmp/write & \"weird\" <dir>")],
        ..SandboxPolicy::default()
    };
    let profile = seatbelt_profile(&policy);
    assert!(profile.contains("(deny default)"));
    assert!(profile.contains("(allow process*)"));
    assert!(profile.contains("(deny network*)"));
    assert!(profile.contains("file-read*"));
    assert!(profile.contains("file-write*"));
    assert!(profile.contains("&amp;"));
    assert!(profile.contains("&quot;"));
    assert!(profile.contains("&lt;dir&gt;"));
    assert!(!profile.contains("/tmp/read & \"weird\""));

    let allowlist = SandboxPolicy {
        network: NetworkPolicy::Allowlist(vec!["example.com".to_string()]),
        ..policy
    };
    let profile = seatbelt_profile(&allowlist);
    assert!(profile.contains("(allow network*)"));
    assert!(!profile.contains("(deny network*)"));

    let workspace = tempfile::tempdir().unwrap();
    let profile = SandboxPolicy::for_workspace(workspace.path()).seatbelt_profile();
    let workspace_text = workspace.path().display().to_string();
    assert!(
        profile.contains(&workspace_text) || {
            let canonical = std::fs::canonicalize(workspace.path()).unwrap();
            profile.contains(&canonical.display().to_string())
        }
    );
}

#[test]
fn status_and_metadata_are_explicit() {
    let dir = tempfile::tempdir().unwrap();
    let status = Sandbox::new(SandboxPolicy::default(), dir.path());
    assert_eq!(status.mechanism(), mechanism());
    assert_eq!(status.is_supported(), status.supported);

    let sandbox = Sandbox::build(SandboxPolicy::default(), dir.path());
    assert_eq!(sandbox.mechanism(), mechanism());
    assert_eq!(sandbox.is_supported(), sandbox.status().supported);
    let metadata = sandbox.metadata();
    assert!(metadata.enabled);
    assert_eq!(metadata.network_policy, "deny");
    assert_eq!(metadata.limits.memory_mb, Some(1024));
    assert_eq!(metadata.limits.cpu_secs, Some(60));
    assert_eq!(metadata.limits.processes, Some(256));
    #[cfg(unix)]
    assert!(metadata.limits_enforced);
    #[cfg(not(unix))]
    assert!(!metadata.limits_enforced);

    let disabled = Sandbox::build(
        SandboxPolicy {
            enabled: false,
            ..SandboxPolicy::default()
        },
        dir.path(),
    )
    .metadata();
    assert!(!disabled.enabled);
    assert_eq!(disabled.network, "disabled");
    assert!(!disabled.network_enforced);
    assert!(!disabled.filesystem_enforced);
    assert!(!disabled.enforced);
}

#[tokio::test]
async fn shell_metadata_reports_sandbox_policy_limits() {
    let dir = tempfile::tempdir().unwrap();
    let policy = SandboxPolicy {
        max_memory_mb: Some(512),
        max_cpu_secs: Some(10),
        max_processes: Some(64),
        ..SandboxPolicy::default()
    };
    let ctx = context(dir.path(), policy);
    let output = run(&ToolRegistry::builtin(), &ctx, "printf sandbox-metadata").await;
    assert!(output.content.contains("sandbox-metadata"));
    assert_eq!(output.metadata["exit_code"].as_i64(), Some(0));
    let sandbox = &output.metadata["sandbox"];
    assert_eq!(sandbox["enabled"].as_bool(), Some(true));
    assert_eq!(sandbox["mechanism"].as_str(), Some(mechanism()));
    assert_eq!(sandbox["limits"]["memory_mb"].as_u64(), Some(512));
    assert_eq!(sandbox["limits"]["cpu_secs"].as_u64(), Some(10));
    assert_eq!(sandbox["limits"]["processes"].as_u64(), Some(64));
    assert!(sandbox["network"].is_string());
}

#[cfg(unix)]
#[tokio::test]
async fn default_sandbox_keeps_builtins_and_pipes_working() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path(), SandboxPolicy::default());
    let output = run(
        &ToolRegistry::builtin(),
        &ctx,
        "echo hello; printf 'world'; pwd; echo piped | cat",
    )
    .await;
    assert_eq!(
        output.metadata["exit_code"].as_i64(),
        Some(0),
        "{}",
        output.content
    );
    assert!(output.content.contains("hello"));
    assert!(output.content.contains("world"));
    assert!(output.content.contains("piped"));
    assert!(
        output
            .content
            .contains(&ctx.workspace_root.display().to_string())
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn linux_landlock_allows_workspace_and_denies_outside_roots() {
    let workspace = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let outside_file = outside.path().join("secret.txt");
    std::fs::write(&outside_file, "outside-secret").unwrap();

    let policy = confined_policy(workspace.path());
    if !Sandbox::new(policy.clone(), workspace.path()).supported {
        eprintln!("skipping: Landlock is not supported on this kernel");
        return;
    }
    let ctx = context(workspace.path(), policy);
    let registry = ToolRegistry::builtin();

    let inside = run(
        &registry,
        &ctx,
        "printf 'inside-ok' > inside.txt && cat inside.txt",
    )
    .await;
    assert_eq!(
        inside.metadata["exit_code"].as_i64(),
        Some(0),
        "{}",
        inside.content
    );
    assert!(inside.content.contains("inside-ok"));
    assert_eq!(
        inside.metadata["sandbox"]["filesystem_enforced"].as_bool(),
        Some(true)
    );

    let read_outside = run(&registry, &ctx, &format!("cat {}", outside_file.display())).await;
    assert_ne!(
        read_outside.metadata["exit_code"].as_i64(),
        Some(0),
        "read outside roots should fail: {}",
        read_outside.content
    );
    assert!(!read_outside.content.contains("outside-secret"));

    let target = outside.path().join("written.txt");
    let write_outside = run(
        &registry,
        &ctx,
        &format!("printf nope > {}", target.display()),
    )
    .await;
    assert_ne!(
        write_outside.metadata["exit_code"].as_i64(),
        Some(0),
        "write outside roots should fail: {}",
        write_outside.content
    );
    assert!(!target.exists());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn disabling_the_sandbox_allows_outside_access() {
    let workspace = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let outside_file = outside.path().join("readable.txt");
    std::fs::write(&outside_file, "readable-secret").unwrap();

    let mut policy = confined_policy(workspace.path());
    policy.enabled = false;
    let ctx = context(workspace.path(), policy);
    let registry = ToolRegistry::builtin();

    let read = run(&registry, &ctx, &format!("cat {}", outside_file.display())).await;
    assert_eq!(
        read.metadata["exit_code"].as_i64(),
        Some(0),
        "{}",
        read.content
    );
    assert!(read.content.contains("readable-secret"));
    assert_eq!(read.metadata["sandbox"]["enabled"].as_bool(), Some(false));

    let target = outside.path().join("written.txt");
    let write = run(
        &registry,
        &ctx,
        &format!("printf allowed > {}", target.display()),
    )
    .await;
    assert_eq!(
        write.metadata["exit_code"].as_i64(),
        Some(0),
        "{}",
        write.content
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "allowed");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn network_deny_is_enforced_when_landlock_supports_it() {
    let workspace = tempfile::tempdir().unwrap();
    let policy = SandboxPolicy::default();
    let sandbox = Sandbox::build(policy.clone(), workspace.path());
    let metadata = sandbox.metadata();
    if !metadata.network_enforced {
        eprintln!(
            "skipping: network enforcement unsupported ({:?})",
            metadata.network_reason
        );
        return;
    }
    if std::process::Command::new("curl")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skipping: curl is not installed");
        return;
    }

    let ctx = context(workspace.path(), policy);
    let output = run(
        &ToolRegistry::builtin(),
        &ctx,
        "curl -sS --max-time 3 -o out.bin http://1.1.1.1/",
    )
    .await;
    assert_ne!(
        output.metadata["exit_code"].as_i64(),
        Some(0),
        "network connect should be denied: {}",
        output.content
    );
    assert_eq!(
        output.metadata["sandbox"]["network"].as_str(),
        Some("enforced")
    );
    assert_eq!(
        output.metadata["sandbox"]["network_enforced"].as_bool(),
        Some(true)
    );
}
