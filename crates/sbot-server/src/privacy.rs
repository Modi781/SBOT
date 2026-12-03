//! Local-first privacy posture surfaced by `privacy.status`.
//!
//! M1 ships no telemetry code. The status response is assembled from static
//! guarantees plus the cleanup retention environment variable, so the server
//! crate does not need a dependency on the daemon crate that owns scheduled
//! cleanup.

use sbot_protocol::params::PrivacyStatus;

/// Environment variable shared with `sbotd` scheduled cleanup.
pub(crate) const ENV_CLEANUP_DAYS: &str = "SBOT_CLEANUP_DAYS";
/// Default retention used by scheduled cleanup when the variable is unset.
pub(crate) const DEFAULT_CLEANUP_DAYS: u64 = 30;

/// Exact policy statement returned to clients.
pub(crate) const MODEL_DATA_POLICY: &str = "Only task input, selected context/memory and tool results needed for a run are sent to the configured model provider; no background file uploads.";

/// Read `SBOT_CLEANUP_DAYS` (default 30). `0` disables scheduled cleanup and
/// invalid values fall back to the default, matching `sbotd` behaviour.
pub(crate) fn cleanup_days_from_env() -> u64 {
    std::env::var(ENV_CLEANUP_DAYS)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_CLEANUP_DAYS)
}

/// Build the privacy status from an explicit retention value.
pub(crate) fn status_from_days(data_retention_days: u64) -> PrivacyStatus {
    PrivacyStatus {
        local_first: true,
        telemetry: "disabled".to_owned(),
        telemetry_opt_in_required: true,
        diagnostics_redacted: true,
        diagnostics_confirmation: true,
        data_retention_days,
        model_data_policy: MODEL_DATA_POLICY.to_owned(),
        export_targets: [
            "task.export",
            "workspace.export",
            "memory.export",
            "audit.export",
            "diagnostics.export",
            "sbotd --backup-to",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        delete_targets: [
            "memory.delete(hard)",
            "task.purge",
            "workspace.purge",
            "audit.prune",
            "sbotd --restore-from",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
    }
}

/// Current privacy status using the environment's retention setting.
pub(crate) fn status() -> PrivacyStatus {
    status_from_days(cleanup_days_from_env())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_reports_local_first_defaults_and_retention() {
        let status = status_from_days(7);
        assert!(status.local_first);
        assert_eq!(status.telemetry, "disabled");
        assert!(status.telemetry_opt_in_required);
        assert!(status.diagnostics_redacted);
        assert!(status.diagnostics_confirmation);
        assert_eq!(status.data_retention_days, 7);
        assert!(
            status
                .model_data_policy
                .contains("no background file uploads")
        );
        assert!(status.export_targets.contains(&"task.export".to_owned()));
        assert!(status.delete_targets.contains(&"task.purge".to_owned()));

        let disabled = status_from_days(0);
        assert_eq!(disabled.data_retention_days, 0);
    }
}
