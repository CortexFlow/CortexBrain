use tracing_subscriber::Layer;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, fmt::format::FmtSpan};

/// Initialize the default logger configuration used across CortexBrain components.
///
/// This configures tracing with:
/// - INFO level logging
/// - Pretty formatting
/// - No target, file, or line number information
/// - Environment-based filtering
pub fn init_default_logger() {
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_target(false)
        .with_level(true)
        .with_span_events(FmtSpan::NONE)
        .with_file(false)
        .pretty()
        .with_env_filter(EnvFilter::new("info"))
        .with_line_number(false)
        .init();
}

/// Initialize logger without timestamp information.
/// Used by components that don't need timestamp logging.
pub fn init_logger_without_time() {
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_target(false)
        .with_level(true)
        .with_span_events(FmtSpan::NONE)
        .with_file(false)
        .without_time()
        .pretty()
        .with_env_filter(EnvFilter::new("info"))
        .with_line_number(false)
        .init();
}

use opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge;
use opentelemetry_otlp::{LogExporter, WithExportConfig};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::logs::SdkLoggerProvider;

const OTEL_SERVICE_NAME: &str = "OTEL_SERVICE_NAME";
const OTEL_EXPORTER_OTLP_ENDPOINT: &str = "OTEL_EXPORTER_OTLP_ENDPOINT";
const OTEL_EXPORTER_OTLP_PROTOCOL: &str = "OTEL_EXPORTER_OTLP_PROTOCOL";
const DEFAULT_OTLP_GRPC_ENDPOINT: &str = "http://localhost:4317";
const DEFAULT_OTLP_HTTP_ENDPOINT: &str = "http://localhost:4318";
const CF_DEBUG_LEVEL: &str = "CF_DEBUG_LEVEL";
/// Filter for the log records exported over OTLP (stdout keeps using CF_DEBUG_LEVEL).
const CF_OTLP_LOG_LEVEL: &str = "CF_OTLP_LOG_LEVEL";
const DEFAULT_OTLP_LOG_LEVEL: &str = "info";

fn resolved_otlp_endpoint() -> String {
    if let Ok(endpoint) = std::env::var(OTEL_EXPORTER_OTLP_ENDPOINT)
        && !endpoint.trim().is_empty()
    {
        return endpoint;
    }

    let default = match std::env::var(OTEL_EXPORTER_OTLP_PROTOCOL)
        .ok()
        .map(|value| value.to_ascii_lowercase())
        .as_deref()
    {
        Some("http/protobuf") | Some("http/json") => DEFAULT_OTLP_HTTP_ENDPOINT,
        _ => DEFAULT_OTLP_GRPC_ENDPOINT,
    };

    default.to_string()
}

fn resolved_service_name(default_service_name: String) -> String {
    match std::env::var(OTEL_SERVICE_NAME) {
        Ok(service_name) if !service_name.trim().is_empty() => service_name,
        _ => default_service_name,
    }
}

fn resolved_otlp_protocol() -> String {
    std::env::var(OTEL_EXPORTER_OTLP_PROTOCOL)
        .ok()
        .map(|value| value.to_ascii_lowercase())
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "grpc".to_string())
}

pub fn otlp_logger_init(service_name: String) -> SdkLoggerProvider {
    // exporter and provider initialization
    let otlp_endpoint = resolved_otlp_endpoint();
    let otlp_protocol = resolved_otlp_protocol();

    let exporter = match otlp_protocol.as_str() {
        // no with_endpoint, for the same reason as in otel_init: the exporter adds /v1/logs
        // only to an endpoint that it reads by itself
        "http/protobuf" | "http/json" => LogExporter::builder()
            .with_http()
            .build()
            .expect("Failed to create OTLP HTTP exporter"),
        _ => LogExporter::builder()
            .with_tonic()
            .with_endpoint(otlp_endpoint)
            .build()
            .expect("Failed to create OTLP gRPC exporter"),
    };

    // Resource::builder() automatically reads OTEL_RESOURCE_ATTRIBUTES.
    let service_name = resolved_service_name(service_name);

    let provider = SdkLoggerProvider::builder()
        .with_resource(Resource::builder().with_service_name(service_name).build())
        .with_batch_exporter(exporter)
        .build();

    // The bridge used to receive every tracing event at every level. That includes
    // per-event debug lines from the perf-buffer consumers and the exporter's own
    // transport (hyper, h2, tonic, tower), so each export produced more records to
    // export. Ship `info` and above by default (CF_OTLP_LOG_LEVEL overrides it) and
    // never the transport or the SDK itself, as opentelemetry-appender-tracing
    // recommends.
    let otel_filter = EnvFilter::new(
        std::env::var(CF_OTLP_LOG_LEVEL).unwrap_or(DEFAULT_OTLP_LOG_LEVEL.to_string()),
    )
    .add_directive("hyper=off".parse().unwrap())
    .add_directive("h2=off".parse().unwrap())
    .add_directive("tonic=off".parse().unwrap())
    .add_directive("tower=off".parse().unwrap())
    .add_directive("reqwest=off".parse().unwrap())
    .add_directive("opentelemetry=off".parse().unwrap());
    let otel_layer = OpenTelemetryTracingBridge::new(&provider).with_filter(otel_filter);

    // init fmt filter and layer
    let fmt_filter = EnvFilter::new(std::env::var(CF_DEBUG_LEVEL).unwrap_or("debug".to_string()))
        .add_directive("opentelemetry=debug".parse().unwrap());
    let fmt_layer = tracing_subscriber::fmt::layer()
        .with_thread_names(true)
        .with_line_number(false)
        .with_target(false)
        .pretty()
        .with_filter(fmt_filter);

    //init tracing subscriber with otel layer
    tracing_subscriber::registry()
        .with(otel_layer)
        .with(fmt_layer)
        .init();

    provider
}
