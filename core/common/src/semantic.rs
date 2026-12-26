/// semantic conventions

pub enum Semantic {
    TotalEvents,
    SocketTotalEvents,
    SocketDrops,
    SocketErrorsCount,
    Latency,
    PerCpuTotalEvents,
    PerCpuBytesAllocated,
    SchedulerRuntime,
    SchedulerRuntimeDistribution,
    SchedulerWaitTime,
    SchedulerWaitTimeDistribution,
    TotalMemoryAllocationEvents,
    RequestedMemoryBytes,
    CpuIdleState,
    SslReadBytes,
    SslWriteBytes,
    IdentityConnectionsTotal,
    IdentityBlocklistHitsTotal,
    HttpsTotalRequests,
    Https1TotalRequests,
    HttpsUnclassifiedRequests,
    HttpsRequestedEndpoints,
    RequestCacheHit,  // debugging cf team. Handles semantics for Request cache layer
    RequestCacheMiss, // debugging cf team. Handles semantics for Request cache layer
    ConsumerLostEvents, // debugging cf team. Tracks consumer lost events
}

impl Semantic {
    pub fn title(&self) -> &'static str {
        match self {
            Semantic::TotalEvents => "events_total",
            Semantic::SocketTotalEvents => "socket_events_total",
            Semantic::SocketDrops => "sk_drops",
            Semantic::SocketErrorsCount => "sk_err",
            Semantic::Latency => "latency_us",
            Semantic::PerCpuTotalEvents => "bytes_alloc_events_total",
            Semantic::PerCpuBytesAllocated => "cpu_bytes_alloc",
            Semantic::SchedulerRuntime => "sched_stat_runtime",
            Semantic::SchedulerRuntimeDistribution => "sched_stat_runtime_distribution",
            Semantic::SchedulerWaitTime => "sched_stat_wait",
            Semantic::SchedulerWaitTimeDistribution => "sched_stat_wait_distribution",
            Semantic::TotalMemoryAllocationEvents => "mem_alloc_events_total",
            Semantic::RequestedMemoryBytes => "enter_mem_alloc",
            Semantic::CpuIdleState => "cpu_idle_state",
            Semantic::SslReadBytes => "ssl_read_bytes",
            Semantic::SslWriteBytes => "ssl_write_bytes",
            Semantic::IdentityConnectionsTotal => "identity_connections_total",
            Semantic::IdentityBlocklistHitsTotal => "identity_blocklist_hits_total",
            Semantic::Https1TotalRequests => "https_1_requests_total",
            Semantic::HttpsTotalRequests => "https_total_requests_total",
            Semantic::HttpsUnclassifiedRequests => "https_unclassified_requests_total",
            Semantic::HttpsRequestedEndpoints => "https_requested_endpoints",
            Semantic::RequestCacheHit => "request_cache_hit_total",
            Semantic::RequestCacheMiss => "request_cache_miss_total",
            Semantic::ConsumerLostEvents => "consumer_lost_events",
        }
    }
    pub fn description(&self) -> &'static str {
        match self {
            Semantic::TotalEvents => {
                "Total number of eBPF events processed across all perf buffers"
            }
            Semantic::SocketTotalEvents => "Total number of socket state events processed",
            Semantic::SocketDrops => "Packets dropped by the sockets",
            Semantic::SocketErrorsCount => "Socket events with a pending socket error",
            Semantic::Latency => "Distribution of latency values from timestamp events",
            Semantic::PerCpuTotalEvents => "Total bytes_alloc events occurring in the CPU",
            Semantic::PerCpuBytesAllocated => "CPU bytes allocation per event",
            Semantic::SchedulerRuntime => {
                "Scheduler runtime in nanoseconds from sched_stat_runtime"
            }
            Semantic::SchedulerRuntimeDistribution => {
                "Distribution of scheduler runtimes in nanoseconds from sched_stat_runtime"
            }
            Semantic::SchedulerWaitTime => {
                "Scheduler wait time in nanoseconds from sched_stat_wait"
            }
            Semantic::SchedulerWaitTimeDistribution => {
                "Distribution of scheduler wait times in nanoseconds from sched_stat_wait"
            }
            Semantic::TotalMemoryAllocationEvents => {
                "Total number of memory allocation (mmap) events processed"
            }
            Semantic::RequestedMemoryBytes => "Bytes requested via mmap syscalls",
            Semantic::CpuIdleState => {
                "Current CPU idle C-state per cpu_id, updated only on state change"
            }
            Semantic::SslReadBytes => "Total bytes requested by the ssl_read function",
            Semantic::SslWriteBytes => "Total bytes requested by the ssl_write function",
            Semantic::IdentityConnectionsTotal => {
                "Total number of unique connections detected by the identity service, partitioned by direction"
            }
            Semantic::IdentityBlocklistHitsTotal => {
                "Total number of packets dropped by the identity blocklist classifier"
            }
            Semantic::HttpsTotalRequests => {
                "Total number of https requests. HTTPS 2 and HTTPS 3 are not supported right now"
            }
            Semantic::Https1TotalRequests => {
                "Total number of https 1 requests. Includes HTTP1.0 and HTTP1.1"
            }
            Semantic::HttpsUnclassifiedRequests => {
                "Total number of unclassified https requests. Includes HTTP2.0 and HTTP3.0 protocols"
            }
            Semantic::HttpsRequestedEndpoints => {
                "Number of connections per endpoint. Includes only HTTP 1.x connections"
            }
            Semantic::RequestCacheHit => "Total number of the request cache Hit",
            Semantic::RequestCacheMiss => "Total number of the request cache miss",
            Semantic::ConsumerLostEvents => "Consumer Lost events",
        }
    }
}
