//! Integration tests for the `git.*` tools.
//!
//! These tests require `git` on PATH (CI provides it). If git is missing the
//! `git` helper panics with a clear message rather than silently skipping.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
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

fn git(dir: &Path, args: &[&str]) -> Output {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap_or_else(|err| {
            panic!("git is required for git.* tool tests (`git --version` failed): {err}")
        });
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn init_git(path: &Path) {
    git(path, &["init", "-q"]);
    git(path, &["config", "user.email", "sbot-tests@example.com"]);
    git(path, &["config", "user.name", "SBOT Tests"]);
}

fn init_repo() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().to_path_buf();
    init_git(&ws);
    (dir, ws)
}

async fn execute(
    registry: &ToolRegistry,
    ctx: &ToolContext,
    tool: &str,
    args: Value,
) -> ToolOutput {
    registry
        .execute(tool, ctx.clone(), args)
        .await
        .unwrap_or_else(|err| panic!("{tool} failed: {err}"))
}

fn parse_body(output: &ToolOutput) -> Value {
    serde_json::from_str(&output.content)
        .unwrap_or_else(|err| panic!("invalid JSON body {:?}: {err}", output.content))
}

fn entry<'a>(body: &'a Value, path: &str) -> &'a Value {
    body["entries"]
        .as_array()
        .expect("entries array")
        .iter()
        .find(|entry| entry["path"] == path)
        .unwrap_or_else(|| panic!("no status entry for {path}: {body}"))
}

#[tokio::test]
async fn status_reports_branch_untracked_and_modified() {
    let (_guard, ws) = init_repo();
    let registry = ToolRegistry::builtin();
    let ctx = context(&ws);
    std::fs::write(ws.join("a.txt"), "one").unwrap();

    let status = execute(&registry, &ctx, "git.status", json!({})).await;
    let body = parse_body(&status);
    let branch = body["branch"].as_str().expect("branch");
    assert!(!branch.is_empty());
    assert_eq!(body["detached"], false);
    let untracked = entry(&body, "a.txt");
    assert_eq!(untracked["status"], "untracked");
    assert_eq!(untracked["x"], "?");
    assert_eq!(untracked["y"], "?");
    assert_eq!(status.metadata["clean"], false);
    assert_eq!(status.metadata["repo"], ".");

    git(&ws, &["add", "a.txt"]);
    git(&ws, &["commit", "-q", "-m", "initial"]);
    std::fs::write(ws.join("a.txt"), "two").unwrap();

    let status = execute(&registry, &ctx, "git.status", json!({})).await;
    let body = parse_body(&status);
    let modified = entry(&body, "a.txt");
    assert_eq!(modified["x"], " ");
    assert_eq!(modified["y"], "M");
    assert_eq!(modified["status"], "M");
    assert_eq!(status.metadata["clean"], false);

    git(&ws, &["add", "a.txt"]);
    git(&ws, &["commit", "-q", "-m", "clean"]);
    let status = execute(&registry, &ctx, "git.status", json!({})).await;
    assert_eq!(status.metadata["clean"], true);
}

#[tokio::test]
async fn add_stages_paths_and_status_reflects_it() {
    let (_guard, ws) = init_repo();
    std::fs::create_dir(ws.join("dir")).unwrap();
    std::fs::write(ws.join("a.txt"), "a").unwrap();
    std::fs::write(ws.join("dir/b.txt"), "b").unwrap();

    let registry = ToolRegistry::builtin();
    let ctx = context(&ws);
    let added = execute(
        &registry,
        &ctx,
        "git.add",
        json!({ "paths": ["a.txt", "dir/b.txt"] }),
    )
    .await;
    let body = parse_body(&added);
    for path in ["a.txt", "dir/b.txt"] {
        let staged = entry(&body, path);
        assert_eq!(staged["x"], "A");
        assert_eq!(staged["y"], " ");
        assert_eq!(staged["status"], "A");
    }
    assert_eq!(added.metadata["repo_paths"], json!(["a.txt", "dir/b.txt"]));
    assert!(!added.reversible);

    let porcelain = git(&ws, &["status", "--porcelain"]);
    let porcelain = String::from_utf8_lossy(&porcelain.stdout);
    assert!(porcelain.contains("A  a.txt"), "{porcelain}");
    assert!(porcelain.contains("A  dir/b.txt"), "{porcelain}");
}

#[tokio::test]
async fn commit_returns_hash_log_and_empty_diff() {
    let (_guard, ws) = init_repo();
    std::fs::write(ws.join("a.txt"), "hello\n").unwrap();

    let registry = ToolRegistry::builtin();
    let ctx = context(&ws);
    execute(&registry, &ctx, "git.add", json!({ "paths": ["a.txt"] })).await;

    let commit = execute(&registry, &ctx, "git.commit", json!({ "message": "add a" })).await;
    let body = parse_body(&commit);
    let hash = body["hash"].as_str().expect("hash").to_owned();
    assert!(
        (40..=64).contains(&hash.len()) && hash.chars().all(|ch| ch.is_ascii_hexdigit()),
        "unexpected hash: {hash}"
    );
    assert_eq!(commit.metadata["hash"], hash);
    assert_eq!(body["summary"], "add a");
    assert_eq!(commit.metadata["summary"], "add a");
    assert!(!commit.reversible);

    let log = execute(&registry, &ctx, "git.log", json!({ "limit": 5 })).await;
    let log_body = parse_body(&log);
    let entries = log_body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["hash"], hash);
    assert_eq!(entries[0]["subject"], "add a");

    let diff = execute(&registry, &ctx, "git.diff", json!({})).await;
    assert!(diff.content.trim().is_empty(), "{:?}", diff.content);
    assert_eq!(diff.metadata["truncated"], false);

    let staged = execute(&registry, &ctx, "git.diff", json!({ "staged": true })).await;
    assert!(staged.content.trim().is_empty());

    let status = execute(&registry, &ctx, "git.status", json!({})).await;
    assert_eq!(status.metadata["clean"], true);
}

#[tokio::test]
async fn commit_all_stages_untracked_changes() {
    let (_guard, ws) = init_repo();
    std::fs::write(ws.join("a.txt"), "a").unwrap();
    std::fs::write(ws.join("b.txt"), "b").unwrap();

    let registry = ToolRegistry::builtin();
    let ctx = context(&ws);
    let commit = execute(
        &registry,
        &ctx,
        "git.commit",
        json!({ "message": "initial import", "all": true }),
    )
    .await;
    let body = parse_body(&commit);
    assert_eq!(body["summary"], "initial import");
    assert_eq!(commit.metadata["all"], true);

    let status = execute(&registry, &ctx, "git.status", json!({})).await;
    assert_eq!(status.metadata["clean"], true);
    let log = execute(&registry, &ctx, "git.log", json!({})).await;
    assert_eq!(parse_body(&log)["entries"][0]["subject"], "initial import");
}

#[tokio::test]
async fn log_limit_and_show_head() {
    let (_guard, ws) = init_repo();
    for (index, message) in ["one", "two", "three"].iter().enumerate() {
        std::fs::write(ws.join("a.txt"), format!("{index}\n")).unwrap();
        git(&ws, &["add", "a.txt"]);
        git(&ws, &["commit", "-q", "-m", message]);
    }

    let registry = ToolRegistry::builtin();
    let ctx = context(&ws);

    let log = execute(&registry, &ctx, "git.log", json!({ "limit": 2 })).await;
    let body = parse_body(&log);
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["subject"], "three");
    assert_eq!(entries[1]["subject"], "two");
    assert_eq!(log.metadata["limit"], 2);
    assert_eq!(log.metadata["count"], 2);

    let all = execute(&registry, &ctx, "git.log", json!({})).await;
    assert_eq!(parse_body(&all)["entries"].as_array().unwrap().len(), 3);

    let show = execute(&registry, &ctx, "git.show", json!({ "rev": "HEAD" })).await;
    assert!(show.content.contains("three"), "{}", show.content);
    assert!(show.content.contains("a.txt"), "{}", show.content);
    assert_eq!(show.metadata["rev"], "HEAD");
    assert_eq!(show.metadata["truncated"], false);

    let err = registry
        .execute("git.show", ctx.clone(), json!({ "rev": "-x" }))
        .await
        .unwrap_err();
    assert!(matches!(err, ToolError::InvalidArguments { .. }), "{err:?}");
    assert!(err.to_string().contains("must not start with '-'"));

    let err = registry
        .execute("git.log", ctx, json!({ "limit": 0 }))
        .await
        .unwrap_err();
    assert!(matches!(err, ToolError::InvalidArguments { .. }));
}

#[tokio::test]
async fn rejects_non_repo_and_repos_outside_workspace() {
    let base = tempfile::tempdir().unwrap();
    let ws = base.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let registry = ToolRegistry::builtin();

    let err = registry
        .execute("git.status", context(&ws), json!({}))
        .await
        .unwrap_err();
    assert!(matches!(err, ToolError::InvalidArguments { .. }), "{err:?}");
    assert!(err.to_string().contains("not a git repository"), "{err}");

    let outside = base.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    init_git(&outside);
    let err = registry
        .execute("git.status", context(&ws), json!({ "repo": "../outside" }))
        .await
        .unwrap_err();
    assert!(
        matches!(err, ToolError::PathOutsideWorkspace { .. }),
        "{err:?}"
    );

    // A workspace nested inside a larger repository must not silently widen the
    // boundary to that repository's root.
    let parent = base.path().join("parent");
    std::fs::create_dir(&parent).unwrap();
    init_git(&parent);
    let child = parent.join("child");
    std::fs::create_dir(&child).unwrap();
    let err = registry
        .execute("git.status", context(&child), json!({}))
        .await
        .unwrap_err();
    assert!(
        matches!(err, ToolError::PathOutsideWorkspace { .. }),
        "{err:?}"
    );

    // A repository in a subdirectory of the workspace is accepted.
    let nested = ws.join("project");
    std::fs::create_dir(&nested).unwrap();
    init_git(&nested);
    let status = execute(
        &registry,
        &context(&ws),
        "git.status",
        json!({ "repo": "project" }),
    )
    .await;
    assert_eq!(status.metadata["repo"], "project");
}

#[tokio::test]
async fn add_rejects_escapes_absolute_and_outside_repo_paths() {
    let (base, ws) = init_repo();
    let repo = ws.join("repo");
    std::fs::create_dir(&repo).unwrap();
    init_git(&repo);
    std::fs::create_dir(ws.join("other")).unwrap();
    std::fs::write(ws.join("other/x.txt"), "x").unwrap();
    std::fs::write(base.path().join("outside.txt"), "outside").unwrap();

    let registry = ToolRegistry::builtin();
    let ctx = context(&ws);

    let err = registry
        .execute(
            "git.add",
            ctx.clone(),
            json!({ "repo": "repo", "paths": ["../outside.txt"] }),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, ToolError::PathOutsideWorkspace { .. }),
        "{err:?}"
    );

    let absolute = repo.join("a.txt").to_string_lossy().to_string();
    let err = registry
        .execute(
            "git.add",
            ctx.clone(),
            json!({ "repo": "repo", "paths": [absolute] }),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, ToolError::InvalidArguments { .. }), "{err:?}");
    assert!(err.to_string().contains("workspace-relative"), "{err}");

    let err = registry
        .execute(
            "git.add",
            ctx.clone(),
            json!({ "repo": "repo", "paths": ["other/x.txt"] }),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, ToolError::InvalidArguments { .. }), "{err:?}");
    assert!(err.to_string().contains("outside repository"), "{err}");

    let err = registry
        .execute("git.add", ctx, json!({ "repo": "repo", "paths": [] }))
        .await
        .unwrap_err();
    assert!(matches!(err, ToolError::InvalidArguments { .. }));

    let porcelain = git(&repo, &["status", "--porcelain"]);
    assert!(porcelain.stdout.is_empty());
}

#[test]
fn registry_exposes_git_tools_with_expected_risk() {
    let registry = ToolRegistry::builtin();
    for name in [
        "git.status",
        "git.diff",
        "git.log",
        "git.show",
        "git.add",
        "git.commit",
    ] {
        assert!(registry.contains(name), "missing {name}");
        let definition = registry.definition(name).expect("definition");
        assert_eq!(definition["parameters"]["type"], "object");
        assert_eq!(definition["parameters"]["additionalProperties"], false);
    }

    for name in ["git.status", "git.diff", "git.log", "git.show"] {
        assert_eq!(registry.risk(name, &json!({})), RiskLevel::R0, "{name}");
    }
    assert_eq!(
        registry.risk("git.add", &json!({ "paths": ["a"] })),
        RiskLevel::R1
    );
    assert_eq!(
        registry.risk("git.commit", &json!({ "message": "x" })),
        RiskLevel::R2
    );
    assert_eq!(
        registry.risk("git.commit", &json!({ "message": "x", "all": true })),
        RiskLevel::R2
    );
}
