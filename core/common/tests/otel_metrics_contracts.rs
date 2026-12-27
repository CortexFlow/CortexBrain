#![cfg(feature = "monitoring-structs")]

use bytemuck::Zeroable;
use cortexbrain_common::buffer_type::{
    CpuFrequency, CpuIdle, MemAlloc, PacketLossMetrics, SchedStatRuntime, SchedStatWait, SslEvent,
    TimeStampMetrics,
};
use cortexbrain_common::constants::{CONNECTION_DIRECTION_EGRESS, CONNECTION_DIRECTION_INGRESS};
use cortexbrain_common::metadata::Metadata;
use cortexbrain_common::otel_init::{
    OTEL_EXPORTER_OTLP_ENDPOINT, OTEL_EXPORTER_OTLP_PROTOCOL, init_opentelemetry,
    shutdown_opentelemetry,
};
use cortexbrain_common::otel_metrics::Metrics;
use opentelemetry::KeyValue;
use opentelemetry::metrics::MeterProvider;
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, Metric, MetricData, ResourceMetrics};
use opentelemetry_sdk::metrics::{InMemoryMetricExporter, SdkMeterProvider};

fn collect(record: impl FnOnce(&Metrics)) -> ResourceMetrics {
    let exporter = InMemoryMetricExporter::default();
    let provider = SdkMeterProvider::builder()
        .with_periodic_exporter(exporter.clone())
        .build();
    let metrics = Metrics::new(&provider.meter("cortexbrain-common-test"));

    record(&metrics);
    provider
        .force_flush()
        .expect("metric export should succeed");
    let snapshot = exporter
        .get_finished_metrics()
        .expect("in-memory metrics should be readable")
        .pop()
        .expect("metric export should contain a snapshot");
    provider
        .shutdown()
        .expect("meter provider should shut down");
    snapshot
}

fn metric<'a>(snapshot: &'a ResourceMetrics, name: &str) -> &'a Metric {
    snapshot
        .scope_metrics()
        .flat_map(|scope| scope.metrics())
        .find(|metric| metric.name() == name)
        .unwrap_or_else(|| panic!("missing metric {name}"))
}

fn sum(snapshot: &ResourceMetrics, name: &str, expected: u64) -> Vec<KeyValue> {
    let AggregatedMetrics::U64(MetricData::Sum(sum)) = metric(snapshot, name).data() else {
        panic!("{name} should be a u64 counter");
    };
    let points: Vec<_> = sum.data_points().collect();
    assert_eq!(points.len(), 1, "{name} should have one attribute set");
    assert_eq!(points[0].value(), expected, "wrong {name} count");
    points[0].attributes().cloned().collect()
}

fn gauge(snapshot: &ResourceMetrics, name: &str, expected: i64) -> Vec<KeyValue> {
    let AggregatedMetrics::I64(MetricData::Gauge(gauge)) = metric(snapshot, name).data() else {
        panic!("{name} should be an i64 gauge");
    };
    let points: Vec<_> = gauge.data_points().collect();
    assert_eq!(points.len(), 1, "{name} should have one attribute set");
    assert_eq!(points[0].value(), expected, "wrong {name} value");
    points[0].attributes().cloned().collect()
}

fn histogram(snapshot: &ResourceMetrics, name: &str, count: u64, total: u64) {
    let AggregatedMetrics::U64(MetricData::Histogram(histogram)) = metric(snapshot, name).data()
    else {
        panic!("{name} should be a u64 histogram");
    };
    let points: Vec<_> = histogram.data_points().collect();
    assert_eq!(points.len(), 1, "{name} should have one attribute set");
    assert_eq!(points[0].count(), count, "wrong {name} observation count");
    assert_eq!(points[0].sum(), total, "wrong {name} sum");
}

#[test]
fn packet_loss_counts_events_and_exports_process_and_container_attributes() {
    let mut metadata = Metadata::from_ebpf(Some(42), Some(123), b"worker\0");
    metadata.container_name = Some("container-a".into());
    metadata.container_id = Some("container-id".into());
    metadata.pod_name = Some("pod-a".into());
    metadata.namespace = Some("team-a".into());
    // A stale host_os must never leak onto container-tagged series.
    metadata.host_os = Some("host_os".to_string());

    let snapshot = collect(|metrics| {
        let mut event = PacketLossMetrics::zeroed();
        event.sk_drops = 3;
        event.sk_err = -2;
        metrics.record_packet_loss_metrics(&event, &metadata);
        event.sk_drops = 7;
        event.sk_err = -4;
        metrics.record_packet_loss_metrics(&event, &metadata);
    });

    let attrs = sum(&snapshot, "events_total", 2);
    sum(&snapshot, "socket_events_total", 2);
    // sk_drops and sk_err are not checked here: they hold the state of a socket, not an
    // amount per event. See #300.
    assert_eq!(attrs.len(), 6);
    for expected in [
        KeyValue::new("tgid", 42_i64),
        KeyValue::new("command", "worker"),
        KeyValue::new("container.name", "container-a"),
        KeyValue::new("container.id", "container-id"),
        KeyValue::new("k8s.pod.name", "pod-a"),
        KeyValue::new("k8s.namespace.name", "team-a"),
    ] {
        assert!(attrs.contains(&expected), "missing {expected:?}");
    }
    assert!(
        attrs.iter().all(|attr| attr.key.as_str() != "host_os"),
        "container events must not carry host_os: {attrs:?}"
    );
}

#[test]
fn socket_counters_add_new_drops_and_count_events_with_an_error() {
    let metadata = Metadata::from_ebpf(Some(42), Some(123), b"worker\0");
    let snapshot = collect(|metrics| {
        // (drops since the previous event, error code). The kernel offsets are hardcoded, so on a
        // kernel with another layout a negative value can arrive: it must not wrap the counter.
        for (sk_drops, sk_err) in [(3, 0), (0, 104), (7, 110), (-1, 0)] {
            let mut event = PacketLossMetrics::zeroed();
            event.sk_drops = sk_drops;
            event.sk_err = sk_err;
            metrics.record_packet_loss_metrics(&event, &metadata);
        }
    });

    sum(&snapshot, "socket_events_total", 4);
    sum(&snapshot, "sk_drops", 10);
    sum(&snapshot, "sk_err", 2);
}

#[test]
fn latency_histogram_aggregates_observations_without_optional_attributes() {
    let metadata = Metadata::from_ebpf(None, None, b"host-process\0");
    let snapshot = collect(|metrics| {
        let mut event = TimeStampMetrics::zeroed();
        event.delta_us = 7;
        metrics.record_timestamp_metrics(&event, &metadata);
        event.delta_us = 11;
        metrics.record_timestamp_metrics(&event, &metadata);
    });

    let attrs = sum(&snapshot, "events_total", 2);
    histogram(&snapshot, "latency_us", 2, 18);
    assert_eq!(attrs.len(), 2);
    assert!(attrs.contains(&KeyValue::new("tgid", -1_i64)));
    assert!(attrs.contains(&KeyValue::new("command", "host-process")));
}

#[test]
fn host_events_export_host_os_without_container_attributes() {
    let mut metadata = Metadata::from_ebpf(Some(42), None, b"host-process");
    metadata.host_os = Some("host_os".to_string());

    let snapshot = collect(|metrics| {
        let mut event = TimeStampMetrics::zeroed();
        event.delta_us = 5;
        metrics.record_timestamp_metrics(&event, &metadata);
    });

    let attrs = sum(&snapshot, "events_total", 1);
    assert_eq!(attrs.len(), 3);
    assert!(attrs.contains(&KeyValue::new("host_os", "host_os")));
    assert!(
        attrs
            .iter()
            .all(|attr| !attr.key.as_str().starts_with("container.")),
        "host events must not carry container attributes: {attrs:?}"
    );
    assert!(
        attrs
            .iter()
            .all(|attr| !attr.key.as_str().starts_with("k8s.")),
        "host events must not carry k8s attributes: {attrs:?}"
    );
}

#[test]
fn memory_allocation_adds_up_events_and_requested_bytes() {
    let metadata = Metadata::from_ebpf(Some(7), None, b"allocator");
    let snapshot = collect(|metrics| {
        let mut event = MemAlloc::zeroed();
        event.length = 4096;
        metrics.record_enter_mem_alloc(&event, &metadata);
        event.length = 8192;
        metrics.record_enter_mem_alloc(&event, &metadata);
    });

    sum(&snapshot, "mem_alloc_events_total", 2);
    sum(&snapshot, "enter_mem_alloc", 4096 + 8192);
    // Do not freeze events_total here: its documentation and implementation disagree.
}

#[test]
fn scheduler_events_record_latest_values_and_distributions() {
    let metadata = Metadata::from_ebpf(Some(8), None, b"scheduler");
    let snapshot = collect(|metrics| {
        let mut wait = SchedStatWait::zeroed();
        wait.delay = 10;
        metrics.record_sched_stat_wait(&wait, &metadata);
        wait.delay = 20;
        metrics.record_sched_stat_wait(&wait, &metadata);

        let mut runtime = SchedStatRuntime::zeroed();
        runtime.runtime = 15;
        metrics.record_sched_stat_runtime(&runtime, &metadata);
    });

    sum(&snapshot, "events_total", 3);
    gauge(&snapshot, "sched_stat_wait", 20);
    histogram(&snapshot, "sched_stat_wait_distribution", 2, 30);
    gauge(&snapshot, "sched_stat_runtime", 15);
    histogram(&snapshot, "sched_stat_runtime_distribution", 1, 15);
}

#[test]
fn cpu_idle_and_ssl_events_keep_their_dedicated_series() {
    let metadata = Metadata::from_ebpf(Some(9), None, b"monitor");
    let snapshot = collect(|metrics| {
        let mut cpu = CpuFrequency::zeroed();
        cpu.bytes_alloc = 256;
        metrics.record_cpu_bytes_alloc(&cpu, &metadata);

        let mut idle = CpuIdle::zeroed();
        idle.cpu_id = 2;
        idle.state = 3;
        metrics.record_cpu_idle(&idle, &metadata);

        let mut ssl = SslEvent::zeroed();
        ssl.size = 64;
        metrics.record_ssl_read_bytes(&ssl, &metadata);
        ssl.size = 128;
        metrics.record_ssl_write_bytes(&ssl, &metadata);
    });

    sum(&snapshot, "bytes_alloc_events_total", 1);
    sum(&snapshot, "cpu_bytes_alloc", 256);
    let idle_attrs = gauge(&snapshot, "cpu_idle_state", 3);
    assert!(idle_attrs.contains(&KeyValue::new("cpu_id", 2_i64)));
    sum(&snapshot, "ssl_read_bytes", 64);
    sum(&snapshot, "ssl_write_bytes", 128);
    let AggregatedMetrics::U64(MetricData::Sum(total)) = metric(&snapshot, "events_total").data()
    else {
        panic!("events_total should be a u64 counter");
    };
    let points: Vec<_> = total.data_points().collect();
    assert_eq!(points.len(), 2);
    assert!(points.iter().any(|point| {
        point.value() == 1
            && point
                .attributes()
                .any(|attr| attr == &KeyValue::new("cpu_id", 2_i64))
    }));
    assert!(points.iter().any(|point| {
        point.value() == 2 && point.attributes().all(|attr| attr.key.as_str() != "cpu_id")
    }));
}

#[test]
fn identity_connections_are_partitioned_by_direction() {
    let mut metadata = Metadata::from_ebpf(Some(10), None, b"proxy");
    metadata.host_os = Some("host_os".to_string());
    let snapshot = collect(|metrics| {
        metrics.record_identity_connection(CONNECTION_DIRECTION_INGRESS, &metadata);
        metrics.record_identity_connection(CONNECTION_DIRECTION_EGRESS, &metadata);
    });

    let AggregatedMetrics::U64(MetricData::Sum(sum)) =
        metric(&snapshot, "identity_connections_total").data()
    else {
        panic!("identity_connections_total should be a u64 counter");
    };
    let points: Vec<_> = sum.data_points().collect();
    assert_eq!(points.len(), 2);
    assert!(points.iter().any(|point| {
        point.value() == 1
            && point
                .attributes()
                .any(|attr| attr == &KeyValue::new("direction", "ingress"))
    }));
    assert!(points.iter().any(|point| {
        point.value() == 1
            && point
                .attributes()
                .any(|attr| attr == &KeyValue::new("direction", "egress"))
    }));
    for point in points {
        assert!(
            point
                .attributes()
                .all(|attr| attr.key.as_str() != "host_os"),
            "identity metrics must not carry host_os"
        );
    }
}

#[test]
fn identity_blocklist_hits_are_tagged_by_blocked_ip() {
    let snapshot = collect(|metrics| {
        metrics.record_identity_blocklist_hit("192.0.2.10");
    });

    let attrs = sum(&snapshot, "identity_blocklist_hits_total", 1);
    assert!(attrs.contains(&KeyValue::new("blocked_ip", "192.0.2.10")));
}

#[test]
fn ssl_and_https_metrics_do_not_export_host_os() {
    let mut metadata = Metadata::from_ebpf(Some(11), None, b"curl");
    metadata.host_os = Some("host_os".to_string());
    let request = b"GET /health HTTP/1.1\r\nHost: example.com\r\n\r\n";

    let snapshot = collect(|metrics| {
        let mut event = SslEvent::zeroed();
        event.size = request.len() as i32;
        event.decrypted_buffer[..request.len()].copy_from_slice(request);
        metrics.record_ssl_write_bytes(&event, &metadata);

        event.size = 64;
        metrics.record_ssl_read_bytes(&event, &metadata);
    });

    for (name, attrs) in [
        ("events_total", sum(&snapshot, "events_total", 2)),
        ("ssl_read_bytes", sum(&snapshot, "ssl_read_bytes", 64)),
        (
            "ssl_write_bytes",
            sum(&snapshot, "ssl_write_bytes", request.len() as u64),
        ),
        (
            "https_total_requests_total",
            sum(&snapshot, "https_total_requests_total", 1),
        ),
        (
            "https_1_requests_total",
            sum(&snapshot, "https_1_requests_total", 1),
        ),
        (
            "https_requested_endpoints",
            sum(&snapshot, "https_requested_endpoints", 1),
        ),
    ] {
        assert!(
            attrs.iter().all(|attr| attr.key.as_str() != "host_os"),
            "{name} must not carry host_os: {attrs:?}"
        );
    }
}

#[test]
fn otlp_over_http_is_sent_to_the_metrics_path() {
    use std::io::{BufRead, BufReader, Write};

    let collector = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    // only this test reads these variables
    unsafe {
        std::env::set_var(OTEL_EXPORTER_OTLP_PROTOCOL, "http/protobuf");
        std::env::set_var(
            OTEL_EXPORTER_OTLP_ENDPOINT,
            format!("http://{}", collector.local_addr().unwrap()),
        );
    }
    let request_line = std::thread::spawn(move || {
        let (stream, _) = collector.accept().unwrap();
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).unwrap();
        (&stream)
            .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
            .unwrap();
        line
    });

    let meter = init_opentelemetry("cortexbrain-common-test").unwrap();
    meter.u64_counter("requests").build().add(1, &[]);
    shutdown_opentelemetry();

    assert_eq!(
        request_line.join().unwrap().trim_end(),
        "POST /v1/metrics HTTP/1.1"
    );
}
