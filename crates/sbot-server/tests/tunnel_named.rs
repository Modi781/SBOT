//! Named Tunnel tests that do not require a real `cloudflared` binary.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use sbot_server::{NamedTunnelConfig, TunnelError, TunnelManager, TunnelState};

/// A uniquely named environment variable, removed when the guard is dropped.
///
/// Tests run in parallel, so every test uses its own variable name. In edition
/// 2024 mutating the process environment is unsafe because other threads may be
/// reading it; the unique name isolates this test from the rest of the suite.
struct TokenEnvVar {
    name: String,
}

impl TokenEnvVar {
    fn set(value: &str) -> Self {
        let name = unique_name();
        unsafe { std::env::set_var(&name, value) };
        Self { name }
    }

    /// Reserve a name that is guaranteed not to be present.
    fn unset() -> Self {
        let name = unique_name();
        unsafe { std::env::remove_var(&name) };
        Self { name }
    }

    fn name(&self) -> &str {
        &self.name
    }
}

impl Drop for TokenEnvVar {
    fn drop(&mut self) {
        unsafe { std::env::remove_var(&self.name) };
    }
}

fn unique_name() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    format!(
        "SBOT_TEST_NAMED_TOKEN_{}_{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

fn nonexistent_binary() -> PathBuf {
    let directory = tempfile::tempdir().expect("tempdir");
    directory.path().join("missing-cloudflared")
}

#[cfg(unix)]
fn write_executable_script(path: &std::path::Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;

    // Write beside the target and rename after the write handle is closed.
    // Executing a file that another thread still has open for writing triggers
    // ETXTBSY on Linux when a concurrent fork inherits the descriptor.
    let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&temporary, body).expect("write fake cloudflared");
    std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o755))
        .expect("chmod fake cloudflared");
    std::fs::rename(&temporary, path).expect("install fake cloudflared");
}

#[cfg(unix)]
async fn wait_for_contents(path: &std::path::Path, expected: &str) {
    use std::time::{Duration, Instant};

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if std::fs::read_to_string(path)
            .map(|contents| contents == expected)
            .unwrap_or(false)
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{} did not contain the expected token",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[test]
fn validates_named_hostnames() {
    for hostname in [
        "sbot.example.com",
        "a-b.example.co.uk",
        "xn--bcher-kva.example",
    ] {
        let config = NamedTunnelConfig::new(hostname);
        assert!(
            config.validate().is_ok(),
            "{hostname:?} should be a valid hostname"
        );
    }

    for hostname in [
        "",
        "sbot",
        "localhost",
        "SBOT.example.com",
        "sbot.example.com/path",
        "http://sbot.example.com",
        "sbot example.com",
        "127.0.0.1",
        "999.999.999.999",
        "-sbot.example.com",
        "sbot-.example.com",
        "sbot..example.com",
        "sbot.example.com.",
        "sbot_example.com",
        "sbot.example.com:443",
        "sbot@example.com",
    ] {
        let config = NamedTunnelConfig::new(hostname);
        assert!(
            matches!(config.validate(), Err(TunnelError::Config(_))),
            "{hostname:?} should be rejected"
        );
    }
}

#[test]
fn rejects_token_related_extra_args() {
    for argument in [
        "--token",
        "--token=secret",
        "--TOKEN=secret",
        "--token-file",
        "--token-file=/tmp/token",
        "token",
        "token=secret",
        "--origincert",
        "--origincert=/tmp/cert",
        "--config",
        "--config=/tmp/config",
        "-c",
        "-c=/tmp/config",
        "--credentials-file=/tmp/creds",
    ] {
        let config =
            NamedTunnelConfig::new("sbot.example.com").with_extra_args([argument.to_owned()]);
        assert!(
            matches!(config.validate(), Err(TunnelError::Config(_))),
            "{argument:?} should be rejected"
        );
    }

    let config = NamedTunnelConfig::new("sbot.example.com").with_extra_args([
        "--protocol".to_owned(),
        "quic".to_owned(),
        "--loglevel".to_owned(),
        "info".to_owned(),
    ]);
    assert!(config.validate().is_ok());

    let error = NamedTunnelConfig::new("sbot.example.com")
        .with_extra_args(["--token=inline-secret".to_owned()])
        .validate()
        .unwrap_err();
    assert!(!error.to_string().contains("inline-secret"));
}

#[tokio::test]
async fn missing_token_environment_variable_is_config_error() {
    let env = TokenEnvVar::unset();
    let config = NamedTunnelConfig::new("sbot.example.com").with_token_env(env.name());
    let manager = TunnelManager::new(8787);

    let error = manager.start_named(&config).await.unwrap_err();
    let rendered = format!("{error} {error:?}");
    assert!(matches!(error, TunnelError::Config(_)));
    assert!(rendered.contains(env.name()));
    assert_eq!(manager.named_status().state, TunnelState::Disabled);
}

#[tokio::test]
async fn missing_cloudflared_reports_unsupported() {
    let secret = "sbot-missing-binary-token-8f21";
    let env = TokenEnvVar::set(secret);
    let config = NamedTunnelConfig::new("sbot.example.com")
        .with_token_env(env.name())
        .with_cloudflared_path(nonexistent_binary());
    let manager = TunnelManager::new(8787);

    let error = manager.start_named(&config).await.unwrap_err();
    assert!(matches!(error, TunnelError::Unsupported(_)));

    let status = manager.named_status();
    assert_eq!(status.state, TunnelState::Unsupported);
    assert_eq!(status.url, None);
    assert_eq!(status.hostname, "sbot.example.com");
    assert!(!format!("{status:?}").contains(secret));
}

#[tokio::test]
async fn token_is_redacted_from_debug_status_and_errors() {
    let secret = "sbot-test-secret-token-4c9e";
    let env = TokenEnvVar::set(secret);
    let config = NamedTunnelConfig::new("sbot.example.com")
        .with_token_env(env.name())
        .with_cloudflared_path(nonexistent_binary());
    let manager = TunnelManager::new(8787);

    assert!(!format!("{config:?}").contains(secret));

    let error = manager.start_named(&config).await.unwrap_err();
    assert!(!format!("{error}").contains(secret));
    assert!(!format!("{error:?}").contains(secret));

    let status = manager.status_named();
    assert!(!format!("{status:?}").contains(secret));
    let json = serde_json::to_string(&status).expect("status JSON");
    assert!(!json.contains(secret));
    assert!(!format!("{manager:?}").contains(secret));
}

#[cfg(unix)]
#[tokio::test]
async fn named_tunnel_reports_https_url_and_passes_token_via_environment() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    let secret = "sbot-fake-token-7a5d";
    let env = TokenEnvVar::set(secret);
    let directory = tempfile::tempdir().expect("tempdir");
    let binary = directory.path().join("cloudflared");
    let token_out = directory.path().join("token.txt");
    let args_out = directory.path().join("args.txt");
    let script = format!(
        "#!/bin/sh\nprintf '%s' \"$TUNNEL_TOKEN\" > \"{}\"\nprintf '%s\\n' \"$@\" > \"{}\"\nexec sleep 30\n",
        token_out.display(),
        args_out.display()
    );
    std::fs::write(&binary, script).expect("write fake cloudflared");
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755))
        .expect("chmod fake cloudflared");

    let config = NamedTunnelConfig::new("sbot.example.com")
        .with_token_env(env.name())
        .with_cloudflared_path(binary)
        .with_extra_args(["--protocol".to_owned(), "quic".to_owned()]);
    let manager = TunnelManager::new(8787);

    let status = manager.start_named(&config).await.expect("start named");
    assert_eq!(status.state, TunnelState::Running);
    assert_eq!(status.url.as_deref(), Some("https://sbot.example.com"));
    assert_eq!(status.hostname, "sbot.example.com");
    assert!(status.binary.is_some());

    let second = manager.start_named(&config).await.unwrap_err();
    assert!(matches!(second, TunnelError::AlreadyRunning));

    // The shell creates both files before writing them: wait for their
    // contents, not just their existence, so the read cannot see an empty file.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let (recorded_token, recorded_args) = loop {
        let token = std::fs::read_to_string(&token_out).unwrap_or_default();
        let args = std::fs::read_to_string(&args_out).unwrap_or_default();
        if token == secret && args.lines().any(|line| line == "tunnel") {
            break (token, args);
        }
        assert!(
            std::time::Instant::now() < deadline,
            "fake cloudflared did not record token and arguments"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };

    assert_eq!(recorded_token, secret);

    let arguments: Vec<&str> = recorded_args.lines().collect();
    assert!(arguments.contains(&"tunnel"));
    assert!(arguments.contains(&"--no-autoupdate"));
    assert!(arguments.contains(&"run"));
    assert!(arguments.contains(&"--protocol"));
    assert!(arguments.contains(&"quic"));
    assert!(!arguments.iter().any(|argument| argument.contains(secret)));
    assert!(
        !arguments
            .iter()
            .any(|argument| argument.starts_with("--token"))
    );

    manager.stop().expect("stop named tunnel");
    let stopped = manager.named_status();
    assert_eq!(stopped.state, TunnelState::Stopped);
    assert_eq!(stopped.url, None);
    assert_eq!(stopped.hostname, "sbot.example.com");
}

#[cfg(unix)]
#[tokio::test]
async fn exited_named_child_is_restarted_with_backoff() {
    use std::time::{Duration, Instant};

    let secret = "sbot-supervisor-restart-token-3d1f";
    let env = TokenEnvVar::set(secret);
    let directory = tempfile::tempdir().expect("tempdir");
    let binary = directory.path().join("cloudflared");
    let runs = directory.path().join("runs.txt");
    let script = format!(
        "#!/bin/sh\nprintf 'run\\n' >> \"{}\"\nexit 1\n",
        runs.display()
    );
    write_executable_script(&binary, &script);

    let config = NamedTunnelConfig::new("sbot.example.com")
        .with_token_env(env.name())
        .with_cloudflared_path(&binary)
        .with_auto_restart(true)
        // An empty path without an explicit URL disables health probing, so
        // this test exercises only the exit-driven restart path.
        .with_health_path("")
        .with_health_interval(Duration::from_millis(50))
        .with_restart_backoff(Duration::from_millis(10))
        .with_max_restarts(2);
    let manager = TunnelManager::new(8787);

    let started = manager.start_named(&config).await.expect("start named");
    assert_eq!(started.state, TunnelState::Running);
    assert_eq!(started.restarts, 0);
    assert_eq!(started.last_restart_at, None);
    assert_eq!(started.last_error, None);

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut restarted = false;
    while Instant::now() < deadline {
        let status = manager.named_status();
        if status.restarts >= 1 {
            assert!(
                status.last_error.is_some(),
                "a restart should record the exit reason"
            );
            assert!(
                status.last_restart_at.is_some(),
                "a restart should record its timestamp"
            );
            restarted = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        restarted,
        "supervisor did not restart the exited cloudflared child"
    );

    // `restarts` is recorded before the replacement child is spawned, so poll
    // the run log instead of assuming the second process has already started.
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut recorded = String::new();
    while Instant::now() < deadline {
        recorded = std::fs::read_to_string(&runs).unwrap_or_default();
        if recorded.lines().count() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        recorded.lines().count() >= 2,
        "fake cloudflared should run at least twice, got {recorded:?}"
    );

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut final_status = None;
    while Instant::now() < deadline {
        let status = manager.named_status();
        let hit_limit = status
            .last_error
            .as_deref()
            .is_some_and(|error| error.contains("restart limit"));
        if status.state == TunnelState::Failed && status.restarts == 2 && hit_limit {
            final_status = Some(status);
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let status = final_status.expect("supervisor should give up after max_restarts");
    assert_eq!(status.url, None);
    assert!(!status.healthy);
    assert!(
        status
            .last_error
            .as_deref()
            .is_some_and(|error| error.contains("restart limit")),
        "unexpected last error: {:?}",
        status.last_error
    );
    assert!(!format!("{status:?}").contains(secret));
    assert!(
        !serde_json::to_string(&status)
            .expect("status JSON")
            .contains(secret)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn stop_cancels_supervisor_and_restarts() {
    use std::time::{Duration, Instant};

    let env = TokenEnvVar::set("sbot-supervisor-stop-token-7b2c");
    let directory = tempfile::tempdir().expect("tempdir");
    let binary = directory.path().join("cloudflared");
    let script = "#!/bin/sh\nexit 1\n";
    write_executable_script(&binary, script);

    let config = NamedTunnelConfig::new("sbot.example.com")
        .with_token_env(env.name())
        .with_cloudflared_path(&binary)
        .with_health_path("")
        .with_health_interval(Duration::from_millis(50))
        .with_restart_backoff(Duration::from_millis(10))
        .with_max_restarts(10);
    let manager = TunnelManager::new(8787);

    manager.start_named(&config).await.expect("start named");

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if manager.named_status().restarts >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        manager.named_status().restarts >= 1,
        "supervisor should have restarted before stop"
    );

    manager.stop().expect("stop named tunnel");
    let stopped = manager.named_status();
    assert_eq!(stopped.state, TunnelState::Stopped);
    let restarts_at_stop = stopped.restarts;

    tokio::time::sleep(Duration::from_millis(200)).await;
    let after = manager.named_status();
    assert_eq!(after.state, TunnelState::Stopped);
    assert_eq!(after.url, None);
    assert_eq!(after.restarts, restarts_at_stop);
    assert!(!after.healthy);
}

#[cfg(unix)]
#[tokio::test]
async fn health_failures_trigger_restart() {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    let env = TokenEnvVar::set("sbot-supervisor-health-token-9a4e");
    let directory = tempfile::tempdir().expect("tempdir");
    let binary = directory.path().join("cloudflared");
    write_executable_script(&binary, "#!/bin/sh\nexec sleep 30\n");

    let healthy = Arc::new(AtomicBool::new(false));
    let app = {
        let healthy = Arc::clone(&healthy);
        axum::Router::new().route(
            "/health",
            axum::routing::get(move || {
                let healthy = Arc::clone(&healthy);
                async move {
                    if healthy.load(Ordering::SeqCst) {
                        axum::http::StatusCode::OK
                    } else {
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR
                    }
                }
            }),
        )
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind health server");
    let address = listener.local_addr().expect("health server address");
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve health");
    });

    let manager = TunnelManager::new(8787);
    let config = NamedTunnelConfig::new("sbot.example.com")
        .with_token_env(env.name())
        .with_cloudflared_path(&binary)
        .with_health_url(format!("http://{address}/health"))
        .with_health_interval(Duration::from_millis(50))
        .with_health_failures(1)
        .with_max_restarts(1)
        .with_restart_backoff(Duration::from_millis(10));

    manager.start_named(&config).await.expect("start named");

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut restarted = false;
    while Instant::now() < deadline {
        if manager.named_status().restarts >= 1 {
            restarted = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(restarted, "a failed health probe should trigger a restart");

    // Flip the endpoint before the next probe so the replacement child is
    // reported healthy.
    healthy.store(true, Ordering::SeqCst);

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut recovered = false;
    while Instant::now() < deadline {
        let status = manager.named_status();
        if status.state == TunnelState::Running && status.healthy {
            recovered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        recovered,
        "health status should recover after the endpoint returns 200"
    );

    manager.stop().expect("stop named tunnel");
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn rotate_saves_new_token_and_restarts_with_it() {
    use std::time::Duration;

    let env = TokenEnvVar::unset();
    let directory = tempfile::tempdir().expect("tempdir");
    let binary = directory.path().join("cloudflared");
    let token_out = directory.path().join("token.txt");
    let runs = directory.path().join("runs.txt");
    let script = format!(
        "#!/bin/sh\nprintf '%s' \"$TUNNEL_TOKEN\" > \"{}\"\nprintf 'run\\n' >> \"{}\"\nexec sleep 30\n",
        token_out.display(),
        runs.display()
    );
    write_executable_script(&binary, &script);

    let token_file = directory.path().join("stored-token");
    std::fs::write(&token_file, "token-a\n").expect("write initial token");
    let config = NamedTunnelConfig::new("sbot.example.com")
        .with_token_env(env.name())
        .with_token_file(&token_file)
        .with_keychain(false)
        .with_cloudflared_path(&binary)
        // No health probe: this test only exercises rotation.
        .with_health_path("")
        .with_health_interval(Duration::from_millis(50))
        .with_restart_backoff(Duration::from_millis(10));
    let manager = TunnelManager::new(8787);

    let started = manager.start_named(&config).await.expect("start named");
    assert_eq!(started.state, TunnelState::Running);
    wait_for_contents(&token_out, "token-a").await;

    // A stale environment value must not win over the explicit rotated token.
    unsafe { std::env::set_var(env.name(), "stale-env-token") };
    let rotated = manager
        .rotate_named_token(&config, "  token-b  ")
        .await
        .expect("rotate token");
    assert_eq!(rotated.state, TunnelState::Running);
    assert_eq!(rotated.restarts, 0);
    assert!(!format!("{rotated:?}").contains("token-b"));

    // The rotated process writes the token before its run marker; wait for
    // both so the restart count below cannot read the first process only.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let recorded = loop {
        let token = std::fs::read_to_string(&token_out).unwrap_or_default();
        let runs = std::fs::read_to_string(&runs).unwrap_or_default();
        if token == "token-b" && runs.lines().count() >= 2 {
            break runs;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "rotated cloudflared did not record its token and run"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(
        std::fs::read_to_string(&token_file).expect("read saved token"),
        "token-b"
    );
    assert!(
        recorded.lines().count() >= 2,
        "cloudflared should have started twice, got {recorded:?}"
    );

    manager.stop().expect("stop named tunnel");
    assert_eq!(manager.named_status().state, TunnelState::Stopped);
}

#[cfg(unix)]
#[tokio::test]
async fn revoke_stops_tunnel_and_deletes_the_token() {
    use std::time::Duration;

    let env = TokenEnvVar::unset();
    let directory = tempfile::tempdir().expect("tempdir");
    let binary = directory.path().join("cloudflared");
    write_executable_script(&binary, "#!/bin/sh\nexec sleep 30\n");

    let token_file = directory.path().join("stored-token");
    std::fs::write(&token_file, "revoke-token").expect("write initial token");
    let config = NamedTunnelConfig::new("sbot.example.com")
        .with_token_env(env.name())
        .with_token_file(&token_file)
        .with_keychain(false)
        .with_cloudflared_path(&binary)
        .with_health_path("")
        .with_health_interval(Duration::from_millis(50));
    let manager = TunnelManager::new(8787);

    let started = manager.start_named(&config).await.expect("start named");
    assert_eq!(started.state, TunnelState::Running);
    assert_eq!(started.restarts, 0);

    let revoked = manager
        .revoke_named_token(&config)
        .await
        .expect("revoke token");
    assert_eq!(revoked.state, TunnelState::Stopped);
    assert_eq!(revoked.url, None);
    assert!(!revoked.healthy);
    assert_eq!(revoked.hostname, "sbot.example.com");
    assert_eq!(revoked.restarts, started.restarts);
    assert!(!token_file.exists(), "revoke must delete the token file");
    assert!(!format!("{revoked:?}").contains("revoke-token"));
}
