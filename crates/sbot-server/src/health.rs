//! Health center aggregation and bounded connectivity probes.
//!
//! `health.status` assembles a read-only snapshot from the store, the engine
//! API, the pairing manager and the local SQLite file. `health.test` runs one
//! bounded probe at a time. Neither path returns channel configuration,
//! credentials, prompts, file contents or full provider error bodies.

use std::time::{Duration, Instant};

use chrono::Utc;
use sbot_domain::{Channel, ChannelKind, Device, DeviceStatus, WorkspaceId};
use sbot_engine::{EngineMetricsSnapshot, LatencySnapshot, ModelProbe, ModelRoleView};
use sbot_protocol::params::{
    HealthChannelView, HealthDeviceSummary, HealthDeviceView, HealthLatencyBucket,
    HealthLatencyView, HealthMetricsView, HealthModelProbe, HealthModelRole,
    HealthPairingController, HealthPairingView, HealthServerView, HealthStatusResult,
    HealthStorageView, HealthTestResult, HealthWatchdogView,
};

use crate::server::ServerState;

/// A device is stale when it is still marked online but its last heartbeat is
/// older than this window. Matches the engine watchdog's device health pass.
pub(crate) const DEVICE_STALE_AFTER_SECS: i64 = 90;
/// Upper bound for the status device list; counters still cover every device.
pub(crate) const MAX_DEVICE_ROWS: usize = 50;
/// Every probe is bounded so a stuck provider or disk never blocks the console.
pub(crate) const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Why a probe target could not be accepted. Probe failures (a missing channel,
/// an offline device, a provider error) are normal `ok: false` results instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct InvalidTarget;

/// Parsed probe target. Parsing happens before the timeout so a malformed
/// target is always a protocol error, never a timeout.
enum ProbeTarget {
    Model,
    Tunnel,
    Storage,
    Channel(sbot_domain::ChannelId),
    Device(sbot_domain::DeviceId),
}

/// Build the aggregated health snapshot for one workspace.
pub(crate) async fn status(
    state: &ServerState,
    workspace_id: WorkspaceId,
    role: &str,
) -> HealthStatusResult {
    let mut warnings = Vec::new();

    let mut providers: Vec<HealthModelRole> = state
        .engine
        .model_roles()
        .iter()
        .map(model_role_view)
        .collect();
    if providers.is_empty() {
        if let Some(model) = state.model_name.as_ref() {
            providers.push(HealthModelRole {
                role: "default".to_owned(),
                model: Some(model.clone()),
            });
        }
    } else if providers.iter().all(|role| role.model.is_none())
        && let Some(model) = state.model_name.as_ref()
    {
        if let Some(default) = providers.iter_mut().find(|role| role.role == "default") {
            default.model = Some(model.clone());
        } else {
            providers.push(HealthModelRole {
                role: "default".to_owned(),
                model: Some(model.clone()),
            });
        }
    }

    let channels = match state.store.list_channels(workspace_id).await {
        Ok(channels) => channels.iter().map(channel_view).collect(),
        Err(_) => {
            warnings.push("channels unavailable".to_owned());
            Vec::new()
        }
    };

    let devices = match state.store.list_devices(workspace_id).await {
        Ok(devices) => device_summary(&devices),
        Err(_) => {
            warnings.push("devices unavailable".to_owned());
            HealthDeviceSummary::default()
        }
    };

    let watchdog = match state.engine.watchdog_status().await {
        Ok(snapshot) => HealthWatchdogView {
            running: snapshot.running,
            last_tick_at: snapshot.last_tick_at,
            active_runs: snapshot.active_runs,
            alerts: snapshot.alerts.len(),
        },
        Err(_) => {
            warnings.push("watchdog status unavailable".to_owned());
            HealthWatchdogView {
                running: false,
                last_tick_at: None,
                active_runs: 0,
                alerts: 0,
            }
        }
    };

    let storage = match tokio::time::timeout(PROBE_TIMEOUT, state.store.integrity_check()).await {
        Ok(Ok(report)) => storage_view(state, report.ok, report.foreign_key_violations),
        Ok(Err(_)) | Err(_) => {
            warnings.push("storage integrity check failed".to_owned());
            storage_view(state, false, 0)
        }
    };

    let pairing = match state.authorizer.pairing().control_snapshot() {
        Ok(snapshot) => HealthPairingView {
            role: role.to_owned(),
            controller: snapshot
                .controller
                .map(|controller| HealthPairingController {
                    client_id: controller.client_id,
                    name: controller.name,
                    since: controller.since,
                }),
            viewers: snapshot.viewers,
            stale: snapshot.stale,
        },
        Err(_) => {
            warnings.push("pairing status unavailable".to_owned());
            HealthPairingView {
                role: role.to_owned(),
                controller: None,
                viewers: 0,
                stale: false,
            }
        }
    };

    HealthStatusResult {
        generated_at: Utc::now(),
        server: HealthServerView {
            uptime_secs: state.started_at.elapsed().as_secs(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            tls: state.tls,
            tunnel_mode: state.tunnel_mode.clone(),
            tunnel_demo_only: state.tunnel_demo_only,
            model_name: state.model_name.clone(),
        },
        providers,
        channels,
        devices,
        watchdog,
        metrics: metrics_view(state.engine.metrics_snapshot().await),
        storage,
        pairing,
        warnings,
    }
}

/// Run one bounded probe. `target` must be `model`, `channel:<id>`,
/// `device:<id>`, `tunnel` or `storage`.
pub(crate) async fn probe(
    state: &ServerState,
    workspace_id: WorkspaceId,
    target: &str,
) -> Result<HealthTestResult, InvalidTarget> {
    let target = target.trim();
    let parsed = parse_target(target)?;
    let probe = async {
        match parsed {
            ProbeTarget::Model => model_probe(state, target).await,
            ProbeTarget::Tunnel => tunnel_probe(state, target),
            ProbeTarget::Storage => storage_probe(state, target).await,
            ProbeTarget::Channel(channel_id) => {
                channel_probe(state, workspace_id, target, channel_id).await
            }
            ProbeTarget::Device(device_id) => {
                device_probe(state, workspace_id, target, device_id).await
            }
        }
    };
    match tokio::time::timeout(PROBE_TIMEOUT, probe).await {
        Ok(result) => Ok(result),
        Err(_) => Ok(HealthTestResult {
            target: target.to_owned(),
            ok: false,
            latency_ms: u64::try_from(PROBE_TIMEOUT.as_millis()).unwrap_or(u64::MAX),
            detail: "probe timed out after 5s".to_owned(),
        }),
    }
}

fn parse_target(target: &str) -> Result<ProbeTarget, InvalidTarget> {
    if target == "model" {
        return Ok(ProbeTarget::Model);
    }
    if target == "tunnel" {
        return Ok(ProbeTarget::Tunnel);
    }
    if target == "storage" {
        return Ok(ProbeTarget::Storage);
    }
    if let Some(id) = target.strip_prefix("channel:") {
        return id
            .trim()
            .parse::<sbot_domain::ChannelId>()
            .map(ProbeTarget::Channel)
            .map_err(|_| InvalidTarget);
    }
    if let Some(id) = target.strip_prefix("device:") {
        return id
            .trim()
            .parse::<sbot_domain::DeviceId>()
            .map(ProbeTarget::Device)
            .map_err(|_| InvalidTarget);
    }
    Err(InvalidTarget)
}

fn channel_view(channel: &Channel) -> HealthChannelView {
    HealthChannelView {
        id: channel.id,
        kind: channel.kind.as_str().to_owned(),
        name: channel_display_name(channel),
        enabled: channel.enabled,
        status: if channel.enabled {
            "enabled".to_owned()
        } else {
            "disabled".to_owned()
        },
    }
}

/// Only an explicit display name is copied; the rest of `config` may hold
/// credentials and is never serialized.
fn channel_display_name(channel: &Channel) -> Option<String> {
    ["name", "label"]
        .iter()
        .find_map(|key| channel.config.get(*key).and_then(serde_json::Value::as_str))
        .map(|name| truncate(name.trim(), 80))
        .filter(|name| !name.is_empty())
}

fn device_summary(devices: &[Device]) -> HealthDeviceSummary {
    let now = Utc::now();
    let mut summary = HealthDeviceSummary {
        total: devices.len(),
        ..HealthDeviceSummary::default()
    };
    for device in devices {
        match device.status {
            DeviceStatus::Online => summary.online += 1,
            DeviceStatus::Offline => summary.offline += 1,
            DeviceStatus::Revoked => summary.revoked += 1,
        }
        if is_stale(device, now) {
            summary.stale += 1;
        }
        if summary.devices.len() < MAX_DEVICE_ROWS {
            summary.devices.push(device_view(device));
        }
    }
    summary
}

fn device_view(device: &Device) -> HealthDeviceView {
    HealthDeviceView {
        id: device.id,
        name: device.name.clone(),
        status: status_label(device.status).to_owned(),
        last_seen_at: device.last_seen_at,
        capabilities: device.capabilities.clone(),
    }
}

fn is_stale(device: &Device, now: chrono::DateTime<Utc>) -> bool {
    device.status == DeviceStatus::Online
        && device
            .last_seen_at
            .is_none_or(|last_seen| (now - last_seen).num_seconds() > DEVICE_STALE_AFTER_SECS)
}

fn status_label(status: DeviceStatus) -> &'static str {
    match status {
        DeviceStatus::Online => "online",
        DeviceStatus::Offline => "offline",
        DeviceStatus::Revoked => "revoked",
    }
}

fn model_role_view(role: &ModelRoleView) -> HealthModelRole {
    HealthModelRole {
        role: role.role.clone(),
        model: role.model.clone(),
    }
}

fn metrics_view(snapshot: EngineMetricsSnapshot) -> HealthMetricsView {
    HealthMetricsView {
        runs_started: snapshot.runs_started,
        runs_completed: snapshot.runs_completed,
        runs_failed: snapshot.runs_failed,
        runs_cancelled: snapshot.runs_cancelled,
        tool_calls: snapshot.tool_calls,
        model_errors: snapshot.model_errors,
        approvals_requested: snapshot.approvals_requested,
        approvals_approved: snapshot.approvals_approved,
        approvals_rejected: snapshot.approvals_rejected,
        tokens_input: snapshot.tokens_input,
        tokens_output: snapshot.tokens_output,
        cost_micros: snapshot.cost_micros,
        queue_depth: snapshot.queue_depth,
        run_latency: latency_view(&snapshot.run_latency),
        tool_latency: latency_view(&snapshot.tool_latency),
        model_latency: latency_view(&snapshot.model_latency),
    }
}

fn latency_view(snapshot: &LatencySnapshot) -> HealthLatencyView {
    HealthLatencyView {
        buckets: snapshot
            .buckets
            .iter()
            .map(|bucket| HealthLatencyBucket {
                le_ms: bucket.le_ms,
                count: bucket.count,
            })
            .collect(),
        sum_ms: snapshot.sum_ms,
        count: snapshot.count,
    }
}

fn model_probe_view(probe: ModelProbe) -> HealthModelProbe {
    HealthModelProbe {
        ok: probe.ok,
        model: probe.model,
        latency_ms: probe.latency_ms,
        detail: probe.detail,
    }
}

fn storage_view(
    state: &ServerState,
    integrity_ok: bool,
    foreign_key_violations: usize,
) -> HealthStorageView {
    HealthStorageView {
        integrity_ok,
        foreign_key_violations,
        db_bytes: database_bytes(state),
        data_dir: state
            .data_dir
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned()),
        workspace_root: state.workspace_root.to_string_lossy().into_owned(),
    }
}

/// Size the active database file reported by the daemon. No filename is
/// assumed here: a missing path simply yields `None`.
fn database_bytes(state: &ServerState) -> Option<u64> {
    let path = state.database_path.as_ref()?;
    std::fs::metadata(path).ok().map(|metadata| metadata.len())
}

async fn model_probe(state: &ServerState, target: &str) -> HealthTestResult {
    let started = Instant::now();
    match state.engine.test_model().await {
        Ok(probe) => {
            let probe = model_probe_view(probe);
            let detail = match probe.model.as_deref() {
                Some(model) => format!("{} · model {model}", probe.detail),
                None => probe.detail,
            };
            HealthTestResult {
                target: target.to_owned(),
                ok: probe.ok,
                latency_ms: if probe.latency_ms == 0 {
                    elapsed_ms(started)
                } else {
                    probe.latency_ms
                },
                detail,
            }
        }
        Err(_) => HealthTestResult {
            target: target.to_owned(),
            ok: false,
            latency_ms: elapsed_ms(started),
            detail: "model probe is not supported by this engine".to_owned(),
        },
    }
}

fn tunnel_probe(state: &ServerState, target: &str) -> HealthTestResult {
    let started = Instant::now();
    let mode = state
        .tunnel_mode
        .as_deref()
        .map(str::trim)
        .filter(|mode| !mode.is_empty())
        .unwrap_or("off");
    let (ok, detail) = if mode.eq_ignore_ascii_case("off") {
        (
            true,
            "tunnel off; server is reachable on loopback only".to_owned(),
        )
    } else if !matches!(mode.to_ascii_lowercase().as_str(), "quick" | "named") {
        (false, format!("unknown tunnel mode '{mode}'"))
    } else {
        let demo = state.tunnel_demo_only || mode.eq_ignore_ascii_case("quick");
        match state.public_endpoint.as_deref() {
            Some(endpoint) => (
                true,
                format!(
                    "mode {mode}{} · endpoint {endpoint}",
                    if demo { " (demo-only)" } else { "" }
                ),
            ),
            None => (
                false,
                format!("mode {mode} selected but no public endpoint is available"),
            ),
        }
    };
    HealthTestResult {
        target: target.to_owned(),
        ok,
        latency_ms: elapsed_ms(started),
        detail,
    }
}

async fn storage_probe(state: &ServerState, target: &str) -> HealthTestResult {
    let started = Instant::now();
    match tokio::time::timeout(PROBE_TIMEOUT, state.store.integrity_check()).await {
        Ok(Ok(report)) => {
            let bytes = database_bytes(state)
                .map(|bytes| format!(" · database {bytes} bytes"))
                .unwrap_or_default();
            HealthTestResult {
                target: target.to_owned(),
                ok: report.ok,
                latency_ms: elapsed_ms(started),
                detail: format!(
                    "quick_check {} · {} foreign key violations{}",
                    if report.quick_check == "ok" {
                        "ok"
                    } else {
                        "failed"
                    },
                    report.foreign_key_violations,
                    bytes
                ),
            }
        }
        Ok(Err(_)) => HealthTestResult {
            target: target.to_owned(),
            ok: false,
            latency_ms: elapsed_ms(started),
            detail: "storage integrity check failed".to_owned(),
        },
        Err(_) => HealthTestResult {
            target: target.to_owned(),
            ok: false,
            latency_ms: elapsed_ms(started),
            detail: "storage integrity check timed out".to_owned(),
        },
    }
}

async fn channel_probe(
    state: &ServerState,
    workspace_id: WorkspaceId,
    target: &str,
    channel_id: sbot_domain::ChannelId,
) -> HealthTestResult {
    let started = Instant::now();
    let channel = match state.store.get_channel(channel_id).await {
        Ok(Some(channel)) if channel.workspace_id == workspace_id => channel,
        Ok(_) => {
            return HealthTestResult {
                target: target.to_owned(),
                ok: false,
                latency_ms: elapsed_ms(started),
                detail: "channel not found in this workspace".to_owned(),
            };
        }
        Err(_) => {
            return HealthTestResult {
                target: target.to_owned(),
                ok: false,
                latency_ms: elapsed_ms(started),
                detail: "channel lookup failed".to_owned(),
            };
        }
    };

    let kind = channel.kind.as_str().to_owned();
    let name = channel_display_name(&channel).unwrap_or_else(|| kind.clone());
    let (adapter_configured, adapter_detail) = channel_adapter_status(state, channel.kind);
    let ok = channel.enabled && adapter_configured;
    let mut detail = format!(
        "{name} · {kind} adapter {} · inbound/outbound is not exercised (configuration probe only)",
        if adapter_configured {
            "configured"
        } else {
            "not configured"
        }
    );
    if let Some(adapter_detail) = adapter_detail {
        detail.push_str(" · ");
        detail.push_str(&adapter_detail);
    }
    if !channel.enabled {
        detail.push_str(" · channel disabled");
    }
    HealthTestResult {
        target: target.to_owned(),
        ok,
        latency_ms: elapsed_ms(started),
        detail,
    }
}

/// Configuration-only adapter availability. No network call or message is
/// performed; secrets are only tested for presence.
fn channel_adapter_status(state: &ServerState, kind: ChannelKind) -> (bool, Option<String>) {
    match kind {
        ChannelKind::Cli | ChannelKind::Web | ChannelKind::Timer => {
            (true, Some("built-in adapter".to_owned()))
        }
        ChannelKind::Feishu => {
            let webhook = state.webhook_config().feishu_verification_token.is_some();
            let long_connection = env_present(sbot_channels::feishu_long::ENV_FEISHU_APP_ID)
                && env_present(sbot_channels::feishu_long::ENV_FEISHU_APP_SECRET);
            (
                webhook || long_connection,
                Some(match (webhook, long_connection) {
                    (true, true) => "webhook ingress and long connection configured".to_owned(),
                    (true, false) => "webhook ingress configured".to_owned(),
                    (false, true) => "long connection configured".to_owned(),
                    (false, false) => {
                        "set SBOT_FEISHU_VERIFICATION_TOKEN or SBOT_FEISHU_APP_ID/SECRET".to_owned()
                    }
                }),
            )
        }
        ChannelKind::Email => {
            let smtp = env_present(sbot_channels::email::ENV_SMTP_HOST)
                && env_present(sbot_channels::email::ENV_SMTP_FROM);
            let imap = env_present(sbot_channels::imap::ENV_IMAP_HOST);
            (
                smtp || imap,
                Some(match (smtp, imap) {
                    (true, true) => "SMTP egress and IMAP ingress configured".to_owned(),
                    (true, false) => "SMTP egress configured; IMAP ingress absent".to_owned(),
                    (false, true) => "IMAP ingress configured; SMTP egress absent".to_owned(),
                    (false, false) => {
                        "set SBOT_SMTP_HOST/SBOT_SMTP_FROM or SBOT_IMAP_HOST".to_owned()
                    }
                }),
            )
        }
        ChannelKind::Webhook | ChannelKind::GitHub => {
            let configured = state.webhook_config().generic_hmac_secret.is_some();
            (
                configured,
                Some(if configured {
                    "generic webhook HMAC secret configured".to_owned()
                } else {
                    "set SBOT_WEBHOOK_HMAC_SECRET".to_owned()
                }),
            )
        }
    }
}

async fn device_probe(
    state: &ServerState,
    workspace_id: WorkspaceId,
    target: &str,
    device_id: sbot_domain::DeviceId,
) -> HealthTestResult {
    let started = Instant::now();
    let device = match state.store.get_device(device_id).await {
        Ok(Some(device)) if device.workspace_id == workspace_id => device,
        Ok(_) => {
            return HealthTestResult {
                target: target.to_owned(),
                ok: false,
                latency_ms: elapsed_ms(started),
                detail: "device not found in this workspace".to_owned(),
            };
        }
        Err(_) => {
            return HealthTestResult {
                target: target.to_owned(),
                ok: false,
                latency_ms: elapsed_ms(started),
                detail: "device lookup failed".to_owned(),
            };
        }
    };

    let age_secs = device
        .last_seen_at
        .map(|last_seen| (Utc::now() - last_seen).num_seconds().max(0));
    let online = device.status == DeviceStatus::Online;
    let fresh = age_secs.is_some_and(|age| age <= DEVICE_STALE_AFTER_SECS);
    let capabilities = if device.capabilities.is_empty() {
        "none".to_owned()
    } else {
        truncate(&device.capabilities.join(", "), 160)
    };
    let mut detail = format!(
        "{} · last heartbeat {} · capabilities: {capabilities}",
        status_label(device.status),
        match age_secs {
            Some(age) => format!("{age}s ago"),
            None => "never".to_owned(),
        }
    );
    if online && !fresh {
        detail.push_str(&format!(" · stale (threshold {DEVICE_STALE_AFTER_SECS}s)"));
    }
    HealthTestResult {
        target: target.to_owned(),
        ok: online && fresh,
        latency_ms: elapsed_ms(started),
        detail,
    }
}

fn env_present(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sbot_domain::{ChannelId, DeviceId};
    use serde_json::json;

    fn channel(kind: ChannelKind, config: serde_json::Value) -> Channel {
        Channel {
            id: ChannelId::new(),
            workspace_id: WorkspaceId::new(),
            kind,
            config,
            enabled: true,
            read_position: None,
            created_at: Utc::now(),
        }
    }

    fn device(status: DeviceStatus, last_seen_at: Option<chrono::DateTime<Utc>>) -> Device {
        Device {
            id: DeviceId::new(),
            workspace_id: WorkspaceId::new(),
            name: "Laptop".to_owned(),
            platform: "linux".to_owned(),
            public_key: String::new(),
            capabilities: vec!["shell".to_owned()],
            status,
            last_seen_at,
            max_concurrent_tasks: 1,
            max_daily_tasks: 0,
        }
    }

    #[test]
    fn channel_view_never_serializes_config() {
        let view = channel_view(&channel(
            ChannelKind::Feishu,
            json!({"name": "Alerts", "app_secret": "CHANNEL-SECRET"}),
        ));
        assert_eq!(view.kind, "feishu");
        assert_eq!(view.name.as_deref(), Some("Alerts"));
        let encoded = serde_json::to_string(&view).unwrap();
        assert!(!encoded.contains("CHANNEL-SECRET"));
        assert!(!encoded.contains("app_secret"));
    }

    #[test]
    fn device_summary_counts_stale_and_revoked() {
        let now = Utc::now();
        let devices = vec![
            device(DeviceStatus::Online, Some(now)),
            device(
                DeviceStatus::Online,
                Some(now - chrono::Duration::seconds(120)),
            ),
            device(DeviceStatus::Offline, None),
            device(DeviceStatus::Revoked, None),
        ];
        let summary = device_summary(&devices);
        assert_eq!(summary.total, 4);
        assert_eq!(summary.online, 2);
        assert_eq!(summary.offline, 1);
        assert_eq!(summary.revoked, 1);
        assert_eq!(summary.stale, 1, "only the old online heartbeat is stale");
    }

    #[test]
    fn device_summary_caps_the_short_list() {
        let devices: Vec<Device> = (0..MAX_DEVICE_ROWS + 5)
            .map(|_| device(DeviceStatus::Offline, None))
            .collect();
        let summary = device_summary(&devices);
        assert_eq!(summary.total, MAX_DEVICE_ROWS + 5);
        assert_eq!(summary.devices.len(), MAX_DEVICE_ROWS);
    }
}
