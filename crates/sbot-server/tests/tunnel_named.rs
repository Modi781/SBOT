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

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !(token_out.exists() && args_out.exists()) {
        assert!(
            std::time::Instant::now() < deadline,
            "fake cloudflared did not record token and arguments"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let recorded_token = std::fs::read_to_string(&token_out).expect("read token file");
    assert_eq!(recorded_token, secret);

    let recorded_args = std::fs::read_to_string(&args_out).expect("read args file");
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
