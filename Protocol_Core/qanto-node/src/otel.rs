//! OpenTelemetry distributed tracing (OTLP/gRPC) for the Qanto node.
//!
//! Strictly env-gated: tracing is enabled ONLY when `QANTO_OTLP_ENDPOINT` is
//! set (e.g. `http://127.0.0.1:4317`). When it is unset, [`init`] returns
//! [`OtelStatus::Disabled`], no exporter is built, no layer is added to the
//! subscriber, and the node's logging behavior is byte-identical to the
//! pre-OpenTelemetry setup.
//!
//! Environment variables (also documented in `Docs/guide/testnet-guide.md`):
//!
//! - `QANTO_OTLP_ENDPOINT`: OTLP/gRPC collector endpoint; unset or empty
//!   disables OpenTelemetry tracing entirely.
//! - `QANTO_OTLP_SERVICE_NAME`: overrides the `service.name` resource
//!   attribute (default `qanto-node`). Set a distinct value per node in a
//!   fleet so the nodes are distinguishable in the tracing backend.
//!
//! Spans compose with the existing `tracing`/`tracing-subscriber` setup: the
//! `OpenTelemetryLayer` is inserted into the existing registry chain and the
//! configured `EnvFilter` keeps filtering everything, including exports.
//! Call [`OtelStatus::log_status`] AFTER the subscriber is installed — the
//! init result (enabled/failed) is otherwise dropped before any subscriber
//! exists to record it.

use std::time::Duration;

use opentelemetry::trace::TracerProvider as _;
use opentelemetry::KeyValue;
use opentelemetry_otlp::{SpanExporter, WithExportConfig as _};
use opentelemetry_sdk::{
    trace::{SdkTracerProvider, Tracer},
    Resource,
};

/// Env var selecting the OTLP/gRPC collector endpoint.
pub const ENV_OTLP_ENDPOINT: &str = "QANTO_OTLP_ENDPOINT";
/// Env var overriding the `service.name` resource attribute.
pub const ENV_SERVICE_NAME: &str = "QANTO_OTLP_SERVICE_NAME";
/// `service.name` used when `QANTO_OTLP_SERVICE_NAME` is unset.
const DEFAULT_SERVICE_NAME: &str = "qanto-node";
/// Tracer (instrumentation scope) name attached to every exported span.
const TRACER_NAME: &str = "qanto-node";
/// Connection/flush budget for the exporter; exports are batched and async,
/// so this never blocks span creation on the hot path.
const OTLP_EXPORT_TIMEOUT_SECS: u64 = 10;

/// Live OpenTelemetry pipeline: owns the `SdkTracerProvider` so it stays
/// alive (and gets shut down gracefully on drop) for as long as the caller
/// keeps this handle.
pub struct OtelHandle {
    provider: SdkTracerProvider,
    /// OTLP/gRPC endpoint spans are exported to.
    pub endpoint: String,
    /// `service.name` resource attribute actually in use.
    pub service_name: String,
}

impl OtelHandle {
    /// Tracer handle to pass to `tracing_opentelemetry::layer().with_tracer(..)`.
    pub fn tracer(&self) -> Tracer {
        self.provider.tracer(TRACER_NAME)
    }
}

impl Drop for OtelHandle {
    fn drop(&mut self) {
        // Best-effort flush of pending spans on shutdown; never blocks or
        // panics the node on collector failure.
        let _ = self.provider.shutdown();
    }
}

/// Result of OpenTelemetry initialization.
pub enum OtelStatus {
    /// `QANTO_OTLP_ENDPOINT` unset/empty — pure no-op, byte-identical behavior.
    Disabled,
    /// Endpoint was set but the exporter/provider could not be built; the
    /// node fails open and continues without distributed tracing.
    Failed { endpoint: String, error: String },
    /// Live pipeline ready to export spans.
    Enabled(OtelHandle),
}

impl OtelStatus {
    /// `true` only when a live pipeline exists.
    pub fn is_enabled(&self) -> bool {
        matches!(self, OtelStatus::Enabled(_))
    }

    /// `tracing_opentelemetry` layer wired to this pipeline's tracer, or
    /// `None` when disabled/failed (`registry().with(None)` is a no-op, so
    /// the subscriber chain is unchanged). `S` is inferred at the call site
    /// from the subscriber the layer is installed on.
    pub fn layer<S>(
        &self,
    ) -> Option<tracing_opentelemetry::OpenTelemetryLayer<S, Tracer>>
    where
        S: tracing::Subscriber + for<'span> tracing_subscriber::registry::LookupSpan<'span>,
    {
        match self {
            OtelStatus::Enabled(handle) => {
                Some(tracing_opentelemetry::layer().with_tracer(handle.tracer()))
            }
            _ => None,
        }
    }

    /// Operator-visible init result. MUST be called after the subscriber is
    /// installed; before that these events have nowhere to go.
    pub fn log_status(&self) {
        match self {
            OtelStatus::Disabled => {}
            OtelStatus::Enabled(handle) => {
                tracing::info!(
                    endpoint = %handle.endpoint,
                    service_name = %handle.service_name,
                    "OpenTelemetry OTLP tracing enabled (spans exported over gRPC)"
                );
            }
            OtelStatus::Failed { endpoint, error } => {
                tracing::warn!(
                    endpoint = %endpoint,
                    error = %error,
                    "QANTO_OTLP_ENDPOINT is set but OpenTelemetry init failed; \
                     continuing without distributed tracing"
                );
            }
        }
    }
}

/// Initialize OpenTelemetry OTLP tracing from the environment.
///
/// Returns [`OtelStatus::Enabled`] only when `QANTO_OTLP_ENDPOINT` is set to
/// a non-empty value; [`OtelStatus::Disabled`] (a no-op) otherwise.
pub fn init() -> OtelStatus {
    let endpoint = std::env::var(ENV_OTLP_ENDPOINT)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    init_with_endpoint(endpoint.as_deref())
}

/// Env-independent core of [`init`] (unit-testable without touching env vars).
/// Empty/whitespace endpoints are treated exactly like an unset endpoint.
fn init_with_endpoint(endpoint: Option<&str>) -> OtelStatus {
    let Some(endpoint) = endpoint.map(str::trim).filter(|value| !value.is_empty()) else {
        return OtelStatus::Disabled;
    };
    match build_handle(endpoint) {
        Ok(handle) => OtelStatus::Enabled(handle),
        Err(err) => OtelStatus::Failed {
            endpoint: endpoint.to_string(),
            error: err,
        },
    }
}

/// Build the exporter, provider and handle for one endpoint.
fn build_handle(endpoint: &str) -> Result<OtelHandle, String> {
    let exporter = SpanExporter::builder()
        .with_tonic()
        .with_endpoint(endpoint)
        .with_timeout(Duration::from_secs(OTLP_EXPORT_TIMEOUT_SECS))
        .build()
        .map_err(|err| format!("building OTLP span exporter: {err}"))?;

    let service_name = std::env::var(ENV_SERVICE_NAME)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_SERVICE_NAME.to_string());

    let resource = Resource::builder()
        .with_service_name(service_name.clone())
        .with_attribute(KeyValue::new(
            "service.version",
            env!("CARGO_PKG_VERSION"),
        ))
        .build();

    let provider = SdkTracerProvider::builder()
        .with_batch_exporter(exporter)
        .with_resource(resource)
        .build();

    Ok(OtelHandle {
        provider,
        endpoint: endpoint.to_string(),
        service_name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without `QANTO_OTLP_ENDPOINT` the init must be a pure no-op: no
    /// provider, no layer, no side effects (acceptance criterion for the
    /// default, env-var-unset fleet configuration).
    #[test]
    fn init_is_noop_without_endpoint() {
        assert!(!init_with_endpoint(None).is_enabled());
        assert!(!init_with_endpoint(Some("")).is_enabled());
        assert!(!init_with_endpoint(Some("   ")).is_enabled());
        assert!(init_with_endpoint(None)
            .layer::<tracing_subscriber::Registry>()
            .is_none());
    }

    /// With an endpoint set, a live provider is built (the gRPC channel is
    /// lazy but still needs a Tokio reactor to spawn its connection worker)
    /// and the default service name applies.
    #[tokio::test]
    async fn endpoint_builds_provider_with_default_service_name() {
        let status = init_with_endpoint(Some("http://127.0.0.1:4317"));
        let OtelStatus::Enabled(handle) = &status else {
            panic!("endpoint set must build a live pipeline");
        };
        assert_eq!(handle.service_name, DEFAULT_SERVICE_NAME);
        // The tracer must compose with the tracing-opentelemetry layer.
        assert!(status
            .layer::<tracing_subscriber::Registry>()
            .is_some());
    }

    /// A malformed endpoint fails open (no panic, no exporter) so a
    /// misconfigured collector can never prevent the node from starting.
    #[test]
    fn malformed_endpoint_fails_open() {
        assert!(matches!(
            init_with_endpoint(Some("not-a-url")),
            OtelStatus::Failed { .. }
        ));
    }
}
