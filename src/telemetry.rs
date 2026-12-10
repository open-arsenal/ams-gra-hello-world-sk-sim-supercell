use metrics::{describe_counter, describe_gauge, describe_histogram};
use metrics_exporter_prometheus::{PrometheusBuilder, PrometheusHandle};
use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};

/// Bootstrap tracing subscriber for early startup before config is loaded.
/// Returns a guard that keeps the thread-local subscriber active until dropped.
#[must_use = "The bootstrap guard must be held until final initialization"]
pub fn bootstrap() -> tracing::subscriber::DefaultGuard {
    let env_filter = std::env::var("RUST_LOG")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| EnvFilter::try_new(s).ok())
        .unwrap_or_else(|| EnvFilter::new("supercell=info"));

    tracing::subscriber::set_default(
        tracing_subscriber::registry()
            .with(env_filter)
            .with(fmt::layer().with_target(true)),
    )
}

/// Resolve the `EnvFilter` based on precedence rules:
/// `RUST_LOG` environment variable > CLI flag > config file > default.
pub fn resolve_filter(env_val: Option<&str>, cli: Option<&str>, config: Option<&str>) -> EnvFilter {
    let candidate = env_val
        .filter(|s| !s.trim().is_empty())
        .or_else(|| cli.filter(|s| !s.trim().is_empty()))
        .or_else(|| config.filter(|s| !s.trim().is_empty()))
        .unwrap_or("supercell=info");
    EnvFilter::try_new(candidate).unwrap_or_else(|_| EnvFilter::new("supercell=info"))
}

/// Initialize tracing with an optional OTLP exporter and configurable output format.
///
/// This function must be called exactly once after the configuration file is parsed.
/// If `otlp_endpoint` is provided, the OTLP pipeline is installed (requires Tokio).
pub fn init_tracing(log_format: &str, log_level: Option<&str>, otlp_endpoint: Option<&str>) {
    let env_val = std::env::var("RUST_LOG").ok();
    let env_filter = resolve_filter(env_val.as_deref(), None, log_level);

    let is_json = log_format == "json";

    #[cfg(feature = "otlp")]
    if let Some(endpoint) = otlp_endpoint {
        use opentelemetry::trace::TracerProvider as _;
        use opentelemetry_otlp::WithExportConfig;
        use opentelemetry_sdk::Resource;

        let exporter = opentelemetry_otlp::SpanExporter::builder()
            .with_tonic()
            .with_endpoint(endpoint.to_owned())
            .build()
            .expect("failed to build OTLP span exporter");

        let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder()
            .with_batch_exporter(exporter)
            .with_resource(
                Resource::builder_empty()
                    .with_attributes([opentelemetry::KeyValue::new("service.name", "supercell")])
                    .build(),
            )
            .build();

        let tracer = provider.tracer("supercell");

        if is_json {
            tracing_subscriber::registry()
                .with(env_filter)
                .with(
                    fmt::layer()
                        .json()
                        .with_target(true)
                        .with_current_span(true),
                )
                .with(tracing_opentelemetry::layer().with_tracer(tracer))
                .init();
        } else {
            tracing_subscriber::registry()
                .with(env_filter)
                .with(fmt::layer().with_target(true))
                .with(tracing_opentelemetry::layer().with_tracer(tracer))
                .init();
        }
        return;
    }

    #[cfg(not(feature = "otlp"))]
    if otlp_endpoint.is_some() {
        tracing::warn!(
            "otlp_endpoint is configured but the 'otlp' feature is not enabled — traces will not be exported"
        );
    }

    // No OTLP — format only
    if is_json {
        tracing_subscriber::registry()
            .with(env_filter)
            .with(
                fmt::layer()
                    .json()
                    .with_target(true)
                    .with_current_span(true),
            )
            .init();
    } else {
        tracing_subscriber::registry()
            .with(env_filter)
            .with(fmt::layer().with_target(true))
            .init();
    }
}

/// Initialize the Prometheus recorder and return a handle to render metrics.
pub fn init_metrics() -> Option<PrometheusHandle> {
    let builder = PrometheusBuilder::new();

    let handle = match builder.install_recorder() {
        Ok(h) => h,
        Err(e) => {
            tracing::warn!("metrics recorder already installed or failed, skipping: {e}");
            return None;
        }
    };

    describe_counter!("supercell_ticks_total", "Total simulation ticks executed");
    describe_gauge!(
        "supercell_entities_active",
        "Current number of active entities being simulated"
    );
    describe_counter!(
        "supercell_dis_pdus_published_total",
        "Total DIS EntityState PDUs published"
    );
    describe_counter!(
        "supercell_dis_publish_errors_total",
        "Total DIS publish errors"
    );
    describe_counter!(
        "supercell_owp_updates_total",
        "Total OWP state updates sent"
    );
    describe_counter!(
        "supercell_waypoints_reached_total",
        "Total waypoints reached by active entities"
    );
    describe_counter!(
        "supercell_fdm_errors_total",
        "Total FDM interaction errors (step/read)"
    );
    describe_histogram!(
        "supercell_tick_duration_seconds",
        "Duration of the simulation tick"
    );

    let upkeep_handle = handle.clone();
    if let Err(e) = std::thread::Builder::new()
        .name("metrics-upkeep".to_string())
        .spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(5));
                upkeep_handle.run_upkeep();
            }
        })
    {
        tracing::warn!("failed to spawn metrics-upkeep thread: {e}");
    }

    Some(handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resolve_filter_precedence() {
        // Env takes highest precedence
        let filter = resolve_filter(Some("env=debug"), Some("cli=info"), Some("cfg=warn"));
        assert_eq!(filter.to_string(), "env=debug");

        // CLI takes precedence over config
        let filter = resolve_filter(None, Some("cli=info"), Some("cfg=warn"));
        assert_eq!(filter.to_string(), "cli=info");

        // Config takes precedence over default
        let filter = resolve_filter(None, None, Some("cfg=warn"));
        assert_eq!(filter.to_string(), "cfg=warn");

        // Default
        let filter = resolve_filter(None, None, None);
        assert_eq!(filter.to_string(), "supercell=info");
    }

    #[test]
    fn test_resolve_filter_ignores_empty_and_whitespace() {
        let filter = resolve_filter(Some(""), None, Some("cfg=warn"));
        assert_eq!(filter.to_string(), "cfg=warn");

        let filter = resolve_filter(Some("  \t "), None, Some("cfg=warn"));
        assert_eq!(filter.to_string(), "cfg=warn");

        let filter = resolve_filter(Some(""), None, None);
        assert_eq!(filter.to_string(), "supercell=info");

        let filter = resolve_filter(Some("   "), Some(""), Some(" "));
        assert_eq!(filter.to_string(), "supercell=info");
    }

    #[test]
    fn test_prometheus_upkeep_drains_histogram_samples() {
        let recorder = PrometheusBuilder::new().build_recorder();
        let handle = recorder.handle();

        metrics::with_local_recorder(&recorder, || {
            metrics::histogram!("supercell_tick_duration_seconds").record(0.01);
            metrics::histogram!("supercell_tick_duration_seconds").record(0.02);
        });

        handle.run_upkeep();
        let rendered = handle.render();
        assert!(rendered.contains("supercell_tick_duration_seconds_count 2"));
    }
}
