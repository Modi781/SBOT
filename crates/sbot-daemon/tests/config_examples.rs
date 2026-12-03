//! The checked-in example configs must stay parseable as code evolves.

use std::path::PathBuf;

#[test]
fn daemon_example_config_parses() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../config/sbot.example.toml");
    let config = sbot_daemon::DaemonConfig::load(&path).expect("example daemon config");
    assert_eq!(config.engine.concurrency, 4);
    assert_eq!(config.attention.interruption_budget_per_day, 5);
    assert_eq!(config.tunnel.mode, "off");
}

#[test]
fn provider_example_config_parses_and_builds_gateway() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../config/providers.example.toml");
    let config = sbot_model::GatewayConfig::from_path(&path).expect("example provider config");
    assert!(config.providers.iter().any(|p| p.id == "opencode-go"));
    assert!(config.providers.iter().any(|p| p.id == "anthropic"));
    sbot_model::Gateway::new(config).expect("gateway from example");
}
