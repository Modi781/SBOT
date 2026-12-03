//! Optional OTLP trace export for `sbotd`.
//!
//! Export is opt-in: without `OTEL_EXPORTER_OTLP_ENDPOINT` or
//! `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` the daemon keeps its local tracing
//! output only and never opens a collector connection. The OTLP exporter reads
//! both variables itself; this module only uses them to decide whether export
//! is configured.
//!
//! `OTEL_SERVICE_NAME` overrides the exported resource attribute
//! `service.name`, which defaults to `sbotd`.

use opentelemetry::KeyValue;
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::trace::TracerProvider;

/// Standard OTLP endpoint for all signals.
pub const OTLP_ENDPOINT_ENV: &str = "OTEL_EXPORTER_OTLP_ENDPOINT";
/// Signal-specific OTLP traces endpoint; takes precedence in the exporter.
pub const OTLP_TRACES_ENDPOINT_ENV: &str = "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT";
/// Service name override for the exported resource.
pub const OTEL_SERVICE_NAME_ENV: &str = "OTEL_SERVICE_NAME";
/// Default `service.name` when no override is configured.
pub const DEFAULT_SERVICE_NAME: &str = "sbotd";

/// True when at least one OTLP endpoint variable is set to a non-blank value.
pub fn otlp_endpoint_configured(endpoint: Option<&str>, traces_endpoint: Option<&str>) -> bool {
    [endpoint, traces_endpoint]
        .into_iter()
        .flatten()
        .any(|value| !value.trim().is_empty())
}

/// Build an OTLP tracer provider when an endpoint is configured.
///
/// Returns `None` without an endpoint, and also when the exporter or provider
/// cannot be built; a failure is logged and the daemon continues with local
/// logging only. The caller must keep the provider alive for the whole process
/// so batched spans can be flushed on shutdown.
pub fn otlp_provider() -> Option<TracerProvider> {
    let endpoint = std::env::var(OTLP_ENDPOINT_ENV).ok();
    let traces_endpoint = std::env::var(OTLP_TRACES_ENDPOINT_ENV).ok();
    if !otlp_endpoint_configured(endpoint.as_deref(), traces_endpoint.as_deref()) {
        return None;
    }

    let exporter = match opentelemetry_otlp::SpanExporter::builder()
        .with_tonic()
        .build()
    {
        Ok(exporter) => exporter,
        Err(err) => {
            tracing::warn!(error = %err, "OTLP span exporter disabled");
            return None;
        }
    };

    let service_name = std::env::var(OTEL_SERVICE_NAME_ENV)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_SERVICE_NAME.to_owned());
    let resource = Resource::new_with_defaults([KeyValue::new("service.name", service_name)]);
    Some(
        TracerProvider::builder()
            .with_batch_exporter(exporter, opentelemetry_sdk::runtime::Tokio)
            .with_resource(resource)
            .build(),
    )
}

/// Keeps the tracer provider alive for the process lifetime and flushes it on
/// drop. Dropping the last provider reference also shuts it down; the explicit
/// call makes the intent visible and keeps the guard cheap.
pub struct TelemetryGuard(Option<TracerProvider>);

impl TelemetryGuard {
    pub fn new(provider: Option<TracerProvider>) -> Self {
        Self(provider)
    }

    /// Provider kept alive by this guard, if OTLP export is enabled.
    pub fn provider(&self) -> Option<&TracerProvider> {
        self.0.as_ref()
    }
}

impl Drop for TelemetryGuard {
    fn drop(&mut self) {
        if let Some(provider) = &self.0
            && let Err(err) = provider.shutdown()
        {
            tracing::debug!(error = %err, "OTLP tracer provider shutdown incomplete");
        }
    }
}

/// Instrumentation scope used for spans emitted by the daemon.
pub const TRACER_NAME: &str = "sbotd";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_opt_in_only_accepts_non_blank_values() {
        assert!(!otlp_endpoint_configured(None, None));
        assert!(!otlp_endpoint_configured(Some(""), Some("   ")));
        assert!(otlp_endpoint_configured(
            Some("http://localhost:4317"),
            None
        ));
        assert!(otlp_endpoint_configured(
            None,
            Some("http://localhost:4317")
        ));
    }

    #[test]
    fn guard_without_provider_is_inert() {
        let guard = TelemetryGuard::new(None);
        assert!(guard.provider().is_none());
    }
}
