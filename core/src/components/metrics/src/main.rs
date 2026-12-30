//! CortexBrain metrics service – eBPF-based telemetry with OpenTelemetry export.
//!
//! This binary is the node-level metrics agent for CortexBrain.  It:
//!
//! 1. Initialises an OpenTelemetry metrics pipeline (OTLP / gRPC).
//! 2. Loads a compiled eBPF object and pins its maps to the BPF filesystem.
//! 3. Attaches a set of kernel kprobe programs.
//! 4. Starts asynchronous consumers that read per-CPU perf buffers and
//!    emit OpenTelemetry instruments for every event.
//! 5. Blocks until `Ctrl-C` is received, then shuts down cleanly.

use anyhow::Context;
use aya::{EbpfLoader, util::KernelVersion};
use std::{
    env, fs,
    path::Path,
    sync::{Arc, Mutex},
};
use tracing::{error, info, warn};
mod helpers;
mod otel_init;
use crate::helpers::{event_listener, resolve_libssl_path};
use crate::otel_init::{init_opentelemetry, shutdown_opentelemetry};

use cortexbrain_common::{
    constants,
    logger::otlp_logger_init,
    map_handlers::{init_bpf_maps, map_pinner},
    program_handlers::{load_program, load_tracepoint_program, load_uprobe_program},
};

// Linux 6.16 changed the sched_stat_wait comm field from an inline 16-byte array
// to a __data_loc descriptor. The eBPF tracer uses this constant to choose the
// layout of the running kernel.
fn sched_stat_wait_data_loc(kernel_version: Option<KernelVersion>) -> u8 {
    kernel_version
        .is_some_and(|version| version >= KernelVersion::new(6, 16, 0))
        .into()
}

#[tokio::main]
async fn main() -> Result<(), anyhow::Error> {
    let _otlp_log_provider = otlp_logger_init("metrics-service".to_string());

    info!("Starting metrics service...");
    info!("fetching data");

    let meter =
        init_opentelemetry().context("Failed to initialise OpenTelemetry metrics pipeline")?;

    let bpf_path =
        env::var(constants::BPF_PATH).context("BPF_PATH environment variable required")?;
    let data = fs::read(Path::new(&bpf_path)).context("Failed to load file from path")?;
    let kernel_version = KernelVersion::current().ok();
    let sched_stat_wait_data_loc = sched_stat_wait_data_loc(kernel_version);
    if kernel_version.is_none() {
        warn!("Could not detect the kernel version: assuming the pre-6.16 sched_stat_wait format");
    }
    let bpf = Arc::new(Mutex::new(
        EbpfLoader::new()
            .set_global("SCHED_STAT_WAIT_DATA_LOC", &sched_stat_wait_data_loc, false)
            .load(&data)?,
    ));
    let tcp_bpf = bpf.clone();
    let tcp_rev_bpf = bpf.clone();
    let tcp_v6_bpf = bpf.clone();
    let cpu_frequency = bpf.clone();
    let cpu_idle_bpf = bpf.clone();
    let mem_alloc_bpf = bpf.clone();
    let sched_stat_wait_bpf = bpf.clone();
    let sched_stat_runtime_bpf = bpf.clone();
    let ssl_read_bpf = bpf.clone();
    let ssl_read_ret_bpf = bpf.clone();
    let ssl_write_bpf = bpf.clone();
    let ssl_write_ret_bpf = bpf.clone();

    info!("Running Ebpf logger");
    info!("loading programs");

    let bpf_map_save_path =
        env::var(constants::PIN_MAP_PATH).context("PIN_MAP_PATH environment variable required")?;

    let map_data = vec![
        "time_stamp_events".to_string(),
        "net_metrics".to_string(),
        "cpu_frequency".to_string(),
        "cpu_idle".to_string(),
        "mem_alloc".to_string(),
        "sched_stat_wait".to_string(),
        "sched_stat_runtime".to_string(),
        "ssl_events".to_string(),
    ];

    match init_bpf_maps(bpf.clone(), map_data) {
        Ok(bpf_maps) => {
            info!("BPF maps loaded successfully");
            let pin_path = std::path::PathBuf::from(&bpf_map_save_path);
            info!("About to call map_pinner with path: {:?}", pin_path);

            match map_pinner(bpf_maps, &pin_path) {
                Ok(maps) => {
                    info!("BPF maps pinned successfully to {}", bpf_map_save_path);

                    {
                        load_program(
                            bpf.clone(),
                            "packet_loss_tracer",
                            "tcp_identify_packet_loss",
                        )
                        .context(
                            "An error occurred during the execution of load_program function",
                        )?;

                        load_program(tcp_bpf, "tcp_v4_connect", "tcp_v4_connect")
                            .context("An error occurred during the execution of load_and_attach_tcp_programs function")?;

                        load_program(tcp_v6_bpf, "tcp_v6_connect", "tcp_v6_connect")
                            .context("An error occurred during the execution of load_and_attach_tcp_programs function")?;

                        load_program(tcp_rev_bpf, "tcp_latency_monitor", "tcp_rcv_state_process")
                            .context(
                            "An error occurred during the execution of load_program function",
                        )?;
                        load_tracepoint_program(
                            cpu_frequency,
                            "trace_cpu_frequency",
                            "percpu",
                            "percpu_alloc_percpu",
                        )
                        .context(
                            "An error occurred during the execution of load_program function",
                        )?;
                        load_tracepoint_program(
                            cpu_idle_bpf,
                            "trace_cpu_idle",
                            "power",
                            "cpu_idle",
                        )
                        .context(
                            "An error occurred during the execution of load_program function",
                        )?;
                        load_tracepoint_program(
                            mem_alloc_bpf,
                            "trace_enter_mmap",
                            "syscalls",
                            "sys_enter_mmap",
                        )
                        .context(
                            "An error occurred during the execution of load_program function",
                        )?;
                        load_tracepoint_program(
                            sched_stat_wait_bpf,
                            "trace_sched_stat_wait",
                            "sched",
                            "sched_stat_wait",
                        )
                        .context(
                            "An error occurred during the execution of load_program function",
                        )?;
                        load_tracepoint_program(
                            sched_stat_runtime_bpf,
                            "trace_sched_stat_runtime",
                            "sched",
                            "sched_stat_runtime",
                        )
                        .context(
                            "An error occurred during the execution of load_program function",
                        )?;
                        match resolve_libssl_path()? {
                            Some(ssl_lib_path) => {
                                load_uprobe_program(
                                    ssl_read_bpf,
                                    "ssl_read",
                                    "SSL_read",
                                    &ssl_lib_path,
                                    None,
                                )
                                .context(
                                    "An error occurred while attaching the ssl_read uprobe",
                                )?;

                                load_uprobe_program(
                                    ssl_read_ret_bpf,
                                    "ssl_read_ret",
                                    "SSL_read",
                                    &ssl_lib_path,
                                    None,
                                )
                                .context(
                                    "An error occurred while attaching the ssl_read_ret uprobe",
                                )?;

                                load_uprobe_program(
                                    ssl_write_bpf,
                                    "ssl_write",
                                    "SSL_write",
                                    &ssl_lib_path,
                                    None,
                                )
                                .context(
                                    "An error occurred while attaching the ssl_write uprobe",
                                )?;

                                load_uprobe_program(
                                    ssl_write_ret_bpf,
                                    "ssl_write_ret",
                                    "SSL_write",
                                    &ssl_lib_path,
                                    None,
                                )
                                .context(
                                    "An error occurred while attaching the ssl_write_ret uprobe",
                                )?;
                            }
                            None => {
                                info!("OpenSSL library not found; skipping SSL uprobe tracing");
                            }
                        }

                    }

                    // Hand off to the async event consumer
                    event_listener(maps, meter).await
                }
                Err(e) => {
                    error!("Error pinning BPF maps: {:?}", e);
                    shutdown_opentelemetry();
                    Err(e)
                }
            }
        }
        Err(e) => {
            error!("Error initializing BPF maps: {:?}", e);
            shutdown_opentelemetry();
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sched_stat_wait_format_follows_kernel_version() {
        for (major, minor, patch, expected) in [
            (5, 15, 0, 0),
            (6, 15, 255, 0),
            (6, 16, 0, 1),
            (6, 17, 0, 1),
            (7, 0, 0, 1),
        ] {
            assert_eq!(
                sched_stat_wait_data_loc(Some(KernelVersion::new(major, minor, patch))),
                expected,
                "{}.{}.{}",
                major,
                minor,
                patch
            );
        }
        // Unknown version: keep the pre-6.16 layout.
        assert_eq!(sched_stat_wait_data_loc(None), 0);
    }
}
