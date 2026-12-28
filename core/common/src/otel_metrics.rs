//! OpenTelemetry metric instruments for eBPF perf-buffer events.
//!
//! This module centralises every [`Meter`]-backed instrument that the
//! `metrics` crate uses to observe raw eBPF events.  It provides a single
//! [`Metrics`] handle that is cheap to [`Arc`]-clone and safe to use from
//! multiple asynchronous tasks concurrently.
//!
//!  - An [`Arc<Metrics>`] is moved into each Tokio
//!   task that reads a perf buffer.  All instrument operations are lock-free.
//!  - Every observation is tagged with process and container metadata
//!   extracted from the eBPF struct via [`Metadata`].

use crate::buffer_type::{
    CpuFrequency, CpuIdle, MemAlloc, PacketLossMetrics, SchedStatRuntime, SchedStatWait, SslEvent,
    TimeStampMetrics,
};
use crate::constants::{CONNECTION_DIRECTION_EGRESS, CONNECTION_DIRECTION_INGRESS};
use crate::consumer::extract_https_1_payload;
use crate::metadata::Metadata;
use crate::semantic::Semantic;
use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Gauge, Histogram, Meter};
use tracing::debug;

pub struct Metrics {
    /// Total number of eBPF events processed across all perf buffers.
    pub events_total: Counter<u64>,

    /// Total number of network-related events produced by the `net_metrics`
    /// eBPF map.
    pub socket_events_total: Counter<u64>,

    /// Packets dropped by the sockets. Each event carries only the drops since the
    /// previous event of the same socket.
    pub sk_drops: Counter<u64>,

    /// Socket events seen while the socket had a pending error (`sk_err`).
    pub sk_err: Counter<u64>,

    /// Histogram of `delta_us` values supplied by the `time_stamp_events`
    /// perf buffer.
    pub tcp_latency_us: Histogram<u64>,

    /// Cpu bytes alloc total events
    pub cpu_bytes_alloc_events_total: Counter<u64>,

    /// Cpu bytes allocation
    pub cpu_bytes_alloc: Counter<u64>,

    /// Total number of memory allocation (mmap) events processed.
    pub mem_alloc_events_total: Counter<u64>,

    /// Observed bytes requested via mmap syscalls.
    pub enter_mem_alloc: Counter<u64>,

    /// Observed scheduler wait time in nanoseconds (sched_stat_wait).
    pub sched_stat_wait: Gauge<i64>,

    /// Distribution of scheduler wait times in nanoseconds (sched_stat_wait).
    pub sched_stat_wait_distribution: Histogram<u64>,

    /// Observed scheduler runtime in nanoseconds (sched_stat_runtime).
    pub sched_stat_runtime: Gauge<i64>,

    /// Distribution of scheduler runtimes in nanoseconds (sched_stat_runtime).
    pub sched_stat_runtime_distribution: Histogram<u64>,

    /// Current CPU idle C-state per cpu_id, updated only on state change.
    pub cpu_idle_state: Gauge<i64>,

    pub ssl_read_bytes: Counter<u64>,
    pub ssl_write_bytes: Counter<u64>,

    /// Unique connections detected by the identity service, partitioned by direction.
    pub identity_connections_total: Counter<u64>,

    /// Packets dropped by the identity blocklist classifier, tagged by blocked IP.
    pub identity_blocklist_hits_total: Counter<u64>,

    /// HTTPS total requests
    pub https_total_requests: Counter<u64>,

    /// HTTPS1.x total requests
    pub https_1_total_requests: Counter<u64>,

    /// Unclassified total requests, includes HTTP2 and HTTP3 requests
    pub https_unclassified_requests: Counter<u64>,

    /// HTTP Traffic Counter
    pub https_requested_endpoints: Counter<u64>,

    // debugging metrics for CF development
    pub request_cache_hit: Counter<u64>,
    pub request_cache_miss: Counter<u64>,
    pub consumer_lost_events: Counter<u64>,
}

// TODO: introduce a metric called total_tcp_packets total_udp_packets
impl Metrics {
    /// Initialise all instruments backed by the supplied [`Meter`].
    pub fn new(meter: &Meter) -> Self {
        // total events
        let events_total = meter
            .u64_counter(Semantic::TotalEvents.title())
            .with_description(Semantic::TotalEvents.description())
            //.with_unit("1")
            .build();

        // total socket events
        let socket_events_total = meter
            .u64_counter(Semantic::SocketTotalEvents.title())
            .with_description(Semantic::SocketTotalEvents.description())
            //.with_unit("1")
            .build();

        // socket drops
        let sk_drops = meter
            .u64_counter(Semantic::SocketDrops.title())
            .with_description(Semantic::SocketDrops.description())
            //.with_unit("1")
            .build();

        // socket errors
        let sk_err = meter
            .u64_counter(Semantic::SocketErrorsCount.title())
            .with_description(Semantic::SocketErrorsCount.description())
            //.with_unit("1")
            .build();

        // tcp latency microseconds
        let tcp_latency_us = meter
            .u64_histogram(Semantic::Latency.title())
            .with_description(Semantic::Latency.description())
            //.with_unit("us")
            .build();

        // cpu bytes alloc total events
        let cpu_bytes_alloc_events_total = meter
            .u64_counter(Semantic::PerCpuTotalEvents.title())
            .with_description(Semantic::PerCpuTotalEvents.description())
            //.with_unit("1")
            .build();

        // cpu bytes allocation
        let cpu_bytes_alloc = meter
            .u64_counter(Semantic::PerCpuBytesAllocated.title())
            .with_description(Semantic::PerCpuBytesAllocated.description())
            //.with_unit("bytes")
            .build();

        // memory allocation (mmap) events total
        let mem_alloc_events_total = meter
            .u64_counter(Semantic::TotalMemoryAllocationEvents.title())
            .with_description(Semantic::TotalMemoryAllocationEvents.description())
            //.with_unit("1")
            .build();

        // bytes requested via mmap syscalls
        let enter_mem_alloc = meter
            .u64_counter(Semantic::RequestedMemoryBytes.title())
            .with_description(Semantic::RequestedMemoryBytes.description())
            //.with_unit("bytes")
            .build();

        // scheduler wait time in nanoseconds
        let sched_stat_wait = meter
            .i64_gauge(Semantic::SchedulerWaitTime.title())
            .with_description(Semantic::SchedulerWaitTime.description())
            //.with_unit("ns")
            .build();

        // distribution of scheduler wait times
        let sched_stat_wait_distribution = meter
            .u64_histogram(Semantic::SchedulerWaitTimeDistribution.title())
            .with_description(Semantic::SchedulerWaitTimeDistribution.description())
            //.with_unit("ns")
            .build();

        // scheduler runtime in nanoseconds
        let sched_stat_runtime = meter
            .i64_gauge(Semantic::SchedulerRuntime.title())
            .with_description(Semantic::SchedulerRuntime.description())
            //.with_unit("ns")
            .build();

        // distribution of scheduler runtimes
        let sched_stat_runtime_distribution = meter
            .u64_histogram(Semantic::SchedulerRuntimeDistribution.title())
            .with_description(Semantic::SchedulerRuntimeDistribution.description())
            //.with_unit("ns")
            .build();

        // current CPU idle C-state per cpu_id
        let cpu_idle_state = meter
            .i64_gauge(Semantic::CpuIdleState.title())
            .with_description(Semantic::CpuIdleState.description())
            .build();

        let ssl_read_bytes = meter
            .u64_counter(Semantic::SslReadBytes.title())
            .with_description(Semantic::SslReadBytes.description())
            .build();

        let ssl_write_bytes = meter
            .u64_counter(Semantic::SslWriteBytes.title())
            .with_description(Semantic::SslWriteBytes.description())
            .build();

        let identity_connections_total = meter
            .u64_counter(Semantic::IdentityConnectionsTotal.title())
            .with_description(Semantic::IdentityConnectionsTotal.description())
            .build();

        let identity_blocklist_hits_total = meter
            .u64_counter(Semantic::IdentityBlocklistHitsTotal.title())
            .with_description(Semantic::IdentityBlocklistHitsTotal.description())
            .build();

        let https_total_requests = meter
            .u64_counter(Semantic::HttpsTotalRequests.title())
            .with_description(Semantic::HttpsTotalRequests.description())
            .build();
        let https_1_total_requests = meter
            .u64_counter(Semantic::Https1TotalRequests.title())
            .with_description(Semantic::Https1TotalRequests.description())
            .build();

        let https_unclassified_requests = meter
            .u64_counter(Semantic::Https1TotalRequests.title())
            .with_description(Semantic::Https1TotalRequests.description())
            .build();

        let https_requested_endpoints = meter
            .u64_counter(Semantic::HttpsRequestedEndpoints.title())
            .with_description(Semantic::HttpsRequestedEndpoints.description())
            .build();
        let request_cache_hit = meter
            .u64_counter(Semantic::RequestCacheHit.title())
            .with_description(Semantic::RequestCacheHit.description())
            .build();

        let request_cache_miss = meter
            .u64_counter(Semantic::RequestCacheMiss.title())
            .with_description(Semantic::RequestCacheMiss.description())
            .build();
        let consumer_lost_events = meter
            .u64_counter(Semantic::ConsumerLostEvents.title())
            .with_description(Semantic::ConsumerLostEvents.description())
            .build();

        Self {
            events_total,
            socket_events_total,
            sk_drops,
            sk_err,
            tcp_latency_us,
            cpu_bytes_alloc,
            cpu_bytes_alloc_events_total,
            mem_alloc_events_total,
            enter_mem_alloc,
            sched_stat_wait,
            sched_stat_wait_distribution,
            sched_stat_runtime,
            sched_stat_runtime_distribution,
            cpu_idle_state,
            ssl_read_bytes,
            ssl_write_bytes,
            identity_connections_total,
            identity_blocklist_hits_total,
            https_1_total_requests,
            https_total_requests,
            https_unclassified_requests,
            https_requested_endpoints,
            request_cache_hit,
            request_cache_miss,
            consumer_lost_events,
        }
    }

    /// Build OpenTelemetry attributes from [`Metadata`].
    ///
    /// `host_os` is included only for events that were not resolved to a
    /// container. Callers that must not export host identity (identity and
    /// SSL/HTTPS metrics) use [`Self::build_attrs_without_host_os`].
    fn build_attrs(&self, metadata: &Metadata) -> Vec<KeyValue> {
        self.build_attrs_with_host_os(metadata, true)
    }

    /// Build OpenTelemetry attributes without the `host_os` attribute.
    fn build_attrs_without_host_os(&self, metadata: &Metadata) -> Vec<KeyValue> {
        self.build_attrs_with_host_os(metadata, false)
    }

    fn build_attrs_with_host_os(
        &self,
        metadata: &Metadata,
        include_host_os: bool,
    ) -> Vec<KeyValue> {
        let mut attrs = Vec::with_capacity(11);

        // base
        attrs.push(KeyValue::new(
            "tgid",
            metadata.tgid.map(|v| v as i64).unwrap_or(-1),
        ));
        attrs.push(KeyValue::new("command", metadata.command.clone()));

        // container metadata

        match &metadata.container_name {
            Some(name) => attrs.push(KeyValue::new("container.name", name.clone())),
            None => (), // process is not associated with a container, the cgroup path does not contain an container id
        }

        if let Some(ref id) = metadata.container_id {
            attrs.push(KeyValue::new("container.id", id.clone()));
        }
        //if let Some(ref runtime) = metadata.runtime {
        //    attrs.push(KeyValue::new("container.runtime", runtime.clone()));
        //}

        // host metadata: only for events that have no associated container
        if include_host_os
            && metadata.container_id.is_none()
            && metadata.container_name.is_none()
            && let Some(ref host_os) = metadata.host_os
        {
            attrs.push(KeyValue::new("host_os", host_os.clone()));
        }

        // k8s metadata
        if let Some(ref pod) = metadata.pod_name {
            attrs.push(KeyValue::new("k8s.pod.name", pod.clone()));
        }
        if let Some(ref ns) = metadata.namespace {
            attrs.push(KeyValue::new("k8s.namespace.name", ns.clone()));
        }

        attrs
    }

    /// Record a single [`PacketLossMetrics`] event.
    ///
    /// Increments `events_total` and `socket_events_total`, adds the new drops to
    /// `sk_drops` and counts the event in `sk_err` when the socket has a pending error.
    /// `sk_err` holds an error code (e.g. 104 for `ECONNRESET`), so its value is never added.
    pub fn record_packet_loss_metrics(&self, m: &PacketLossMetrics, metadata: &Metadata) {
        let attrs = &self.build_attrs(metadata);
        debug!(
            "Building attributes for packet loss metrics. Attributes: {:?}",
            attrs
        );

        self.events_total.add(1, attrs);
        self.socket_events_total.add(1, attrs);
        self.sk_drops.add(m.sk_drops.max(0) as u64, attrs);
        self.sk_err.add(u64::from(m.sk_err != 0), attrs);
    }

    /// Record a single [`TimeStampMetrics`] event.
    ///
    /// Increments `events_total`, and records `delta_us` in the latency
    /// histogram.
    pub fn record_timestamp_metrics(&self, m: &TimeStampMetrics, metadata: &Metadata) {
        let attrs = &self.build_attrs(metadata);
        debug!(
            "Building attributes for latency metrics. Attributes: {:?}",
            attrs
        );

        self.events_total.add(1, attrs);
        self.tcp_latency_us.record(m.delta_us, attrs);
    }

    /// Record a single [`CpuFrequency`] event.
    pub fn record_cpu_bytes_alloc(&self, m: &CpuFrequency, metadata: &Metadata) {
        let bytes_allocated = m.bytes_alloc;
        let attrs = &self.build_attrs(metadata);
        debug!(
            "Building attributes for CPU metrics. Attributes: {:?}",
            attrs
        );

        self.cpu_bytes_alloc_events_total.add(1, attrs);
        self.cpu_bytes_alloc.add(bytes_allocated as u64, attrs);
    }

    /// Record a single [`MemAlloc`] event (mmap syscall).
    ///
    /// Increments the dedicated `mem_alloc_events_total` counter and records
    /// the requested length in the `enter_mem_alloc` gauge.  The shared
    /// `events_total` counter is intentionally **not** incremented for these
    /// events.
    pub fn record_enter_mem_alloc(&self, m: &MemAlloc, metadata: &Metadata) {
        let attrs = &self.build_attrs(metadata);
        debug!(
            "Building attributes for Mem alloc metrics. Attributes: {:?}",
            attrs
        );

        self.events_total.add(1, attrs);
        self.mem_alloc_events_total.add(1, attrs);
        self.enter_mem_alloc.add(m.length as u64, attrs);
    }

    /// Record a single [`SchedStatWait`] event.
    ///
    /// Increments `events_total`, records `delay` in the `sched_stat_wait`
    /// gauge, and observes `delay` in the `sched_stat_wait_distribution`
    /// histogram.
    pub fn record_sched_stat_wait(&self, m: &SchedStatWait, metadata: &Metadata) {
        let attrs = &self.build_attrs(metadata);
        debug!(
            "Building attributes for Sched stat wait metrics. Attributes: {:?}",
            attrs
        );

        self.events_total.add(1, attrs);
        self.sched_stat_wait.record(m.delay as i64, attrs);
        self.sched_stat_wait_distribution.record(m.delay, attrs);
    }

    /// Record a single [`SchedStatRuntime`] event.
    ///
    /// Increments `events_total`, records `runtime` in the `sched_stat_runtime`
    /// gauge, and observes `runtime` in the `sched_stat_runtime_distribution`
    /// histogram.
    pub fn record_sched_stat_runtime(&self, m: &SchedStatRuntime, metadata: &Metadata) {
        let attrs = &self.build_attrs(metadata);

        debug!(
            "Building attributes for sched stat runtime metrics. Attributes: {:?}",
            attrs
        );

        self.events_total.add(1, attrs);
        self.sched_stat_runtime.record(m.runtime as i64, attrs);
        self.sched_stat_runtime_distribution
            .record(m.runtime, attrs);
    }

    /// Record a single [`CpuIdle`] event.
    ///
    /// Updates `cpu_idle_state` gauge to the latest C-state for the given
    /// `cpu_id`. Events are only emitted by eBPF when the state changes.
    pub fn record_cpu_idle(&self, m: &CpuIdle, metadata: &Metadata) {
        let mut attrs = self.build_attrs(metadata);

        debug!(
            "Building attributes for record cpu idle metrics. Attributes: {:?}",
            attrs
        );

        attrs.push(KeyValue::new("cpu_id", m.cpu_id as i64));

        self.events_total.add(1, &attrs);
        self.cpu_idle_state.record(m.state as i64, &attrs);
    }

    pub fn record_ssl_read_bytes(&self, m: &SslEvent, metadata: &Metadata) {
        if m.size > 0 {
            let attrs = self.build_attrs_without_host_os(metadata);
            debug!(
                "Building attributes for SSL read metrics. Attributes: {:?}",
                attrs
            );

            self.events_total.add(1, &attrs);
            self.ssl_read_bytes.add(m.size as u64, &attrs);
        }
    }
    pub fn record_ssl_write_bytes(&self, m: &SslEvent, metadata: &Metadata) {
        if m.size > 0 {
            let attrs = self.build_attrs_without_host_os(metadata);
            debug!(
                "Building attributes for SSL write metrics. Attributes: {:?}",
                attrs
            );

            self.events_total.add(1, &attrs);
            self.ssl_write_bytes.add(m.size as u64, &attrs);

            let n = (m.size as usize).min(m.decrypted_buffer.len());
            match extract_https_1_payload(&m.decrypted_buffer[..n]) {
                Some(parsed_req) => {
                    let version = match parsed_req.version {
                        // HTTPS 1.0
                        0 => {
                            self.https_total_requests.add(1, &attrs);
                            self.https_1_total_requests.add(1, &attrs);
                            let mut endpoint_attrs = Vec::with_capacity(2);
                            let host = parsed_req.host.unwrap_or("");

                            endpoint_attrs.push(KeyValue::new(
                                "method",
                                parsed_req.method.to_owned().clone(),
                            ));
                            endpoint_attrs.push(KeyValue::new(
                                "endpoint",
                                host.to_owned() + &parsed_req.path.to_owned().clone(),
                            ));
                            self.https_requested_endpoints.add(1, &endpoint_attrs);
                        }
                        // HTTPS 1.1
                        1 => {
                            self.https_total_requests.add(1, &attrs);
                            self.https_1_total_requests.add(1, &attrs);
                            let mut endpoint_attrs = Vec::with_capacity(2);
                            let host = parsed_req.host.unwrap_or("");

                            endpoint_attrs.push(KeyValue::new(
                                "method",
                                parsed_req.method.to_owned().clone(),
                            ));
                            endpoint_attrs.push(KeyValue::new(
                                "endpoint",
                                host.to_owned() + &parsed_req.path.to_owned().clone(),
                            ));
                            self.https_requested_endpoints.add(1, &endpoint_attrs);
                        }
                        // Unsupported protocols
                        _ => {
                            self.https_total_requests.add(1, &attrs);
                            self.https_unclassified_requests.add(1, &attrs);
                            let mut endpoint_attrs = Vec::with_capacity(2);
                            let host = parsed_req.host.unwrap_or("");
                            endpoint_attrs.push(KeyValue::new(
                                "method",
                                parsed_req.method.to_owned().clone(),
                            ));
                            endpoint_attrs.push(KeyValue::new(
                                "endpoint",
                                host.to_owned() + &parsed_req.path.to_owned().clone(),
                            ));
                            self.https_requested_endpoints.add(1, &endpoint_attrs);
                        }
                    };
                }
                None => (),
            }
        }
    }

    /// Record a new unique connection observed by the identity service.
    ///
    /// The `direction` value follows the contract in
    /// [`crate::constants::CONNECTION_DIRECTION_INGRESS`] and
    /// [`crate::constants::CONNECTION_DIRECTION_EGRESS`].
    pub fn record_identity_connection(&self, direction: u8, metadata: &Metadata) {
        let mut attrs = self.build_attrs_without_host_os(metadata);

        let direction = match direction {
            CONNECTION_DIRECTION_INGRESS => "ingress",
            CONNECTION_DIRECTION_EGRESS => "egress",
            _ => "unknown",
        };
        attrs.push(KeyValue::new("direction", direction));

        debug!(
            "Building attributes for identity connection metrics. Attributes: {:?}",
            attrs
        );

        self.identity_connections_total.add(1, &attrs);
    }

    /// Record a packet dropped by the identity blocklist classifier.
    pub fn record_identity_blocklist_hit(&self, blocked_ip: &str) {
        let attrs = [KeyValue::new("blocked_ip", blocked_ip.to_string())];
        debug!(
            "Building attributes for identity blocklist hit metrics. Attributes: {:?}",
            attrs
        );

        self.identity_blocklist_hits_total.add(1, &attrs);
    }

    // debugging internal metric for cache hit
    pub fn record_request_cache_hit(&self) {
        let attrs = [KeyValue::new("no attributes", "None")];
        self.request_cache_hit.add(1, &attrs);
    }

    //debugging internal metric for cache miss
    pub fn record_request_cache_miss(&self) {
        let attrs = [KeyValue::new("no attributes", "None")];
        self.request_cache_miss.add(1, &attrs);
    }

    //debugging internal metric for consumer lost events
    pub fn record_consumer_lost_events(&self, lost_events: u64) {
        let attrs = [KeyValue::new("lost events", "lost events")];
        self.consumer_lost_events.add(lost_events, &attrs);
    }
}
