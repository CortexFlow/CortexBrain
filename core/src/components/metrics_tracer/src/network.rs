use crate::bindings::{self, net_device};
use crate::data_structures::{NET_METRICS, PacketLossMetrics, SK_LAST_DROPS};
use crate::data_structures::{
    TASK_COMM_LEN, TIME_STAMP_EVENTS, TIME_STAMP_START, TimeStampEvent, TimeStampStartInfo,
};
use aya_ebpf::EbpfContext;
use aya_ebpf::helpers::bpf_get_current_pid_tgid;
use aya_ebpf::helpers::generated::{bpf_get_current_cgroup_id, bpf_ktime_get_ns, bpf_perf_event_output};
use aya_ebpf::helpers::{
    bpf_get_current_comm, bpf_probe_read_kernel, bpf_probe_read_kernel_str_bytes,
};
use aya_ebpf::macros::{kprobe, map, tracepoint};
use aya_ebpf::maps::{HashMap, PerfEventArray};
use aya_ebpf::programs::ProbeContext;
use core::{mem, ptr};

const AF_INET: u16 = 2;
const AF_INET6: u16 = 10;
const TCP_SYN_SENT: u8 = 2;

/// packet loss tracer
pub fn detect_packet_loss(ctx: &ProbeContext) -> Result<PacketLossMetrics, i64> {
    let sk_pointer = ctx.arg::<*const u8>(0).ok_or(1i64)?;

    if sk_pointer.is_null() {
        return Err(1);
    }

    let tgid = (unsafe { bpf_get_current_pid_tgid() } >> 32) as u32;
    let cgroup_id: u64 = unsafe { bpf_get_current_cgroup_id() };
    let comm = unsafe { bpf_get_current_comm() }.map_err(|_| 1i64)?;
    let ts_us: u64 = unsafe { bpf_ktime_get_ns() } / 1_000;
    let sk_err_offset = 284;
    let sk_err_soft_offset = 600;
    let sk_backlog_len_offset = 196;
    let sk_write_memory_queued_offset = 376;
    let sk_receive_buffer_size_offset = 244;
    let sk_ack_backlog_offset = 604;
    let sk_drops_offset = 136;

    let sk_err = unsafe {
        bpf_probe_read_kernel::<i32>(sk_pointer.add(sk_err_offset) as *const i32).map_err(|_| 1)?
    };
    let sk_err_soft = unsafe {
        bpf_probe_read_kernel::<i32>(sk_pointer.add(sk_err_soft_offset) as *const i32)
            .map_err(|_| 1)?
    };
    let sk_backlog_len = unsafe {
        bpf_probe_read_kernel::<i32>(sk_pointer.add(sk_backlog_len_offset) as *const i32)
            .map_err(|_| 1)?
    };
    let sk_write_memory_queued = unsafe {
        bpf_probe_read_kernel::<i32>(sk_pointer.add(sk_write_memory_queued_offset) as *const i32)
            .map_err(|_| 1)?
    };
    let sk_receive_buffer_size = unsafe {
        bpf_probe_read_kernel::<i32>(sk_pointer.add(sk_receive_buffer_size_offset) as *const i32)
            .map_err(|_| 1)?
    };
    let sk_ack_backlog = unsafe {
        bpf_probe_read_kernel::<u32>(sk_pointer.add(sk_ack_backlog_offset) as *const u32)
            .map_err(|_| 1)?
    };
    let sk_drops = unsafe {
        bpf_probe_read_kernel::<i32>(sk_pointer.add(sk_drops_offset) as *const i32)
            .map_err(|_| 1)?
    };

    let packet_loss_metrics = PacketLossMetrics {
        tgid: tgid,
        comm: comm,
        ts_us: ts_us,
        sk_err: sk_err,
        sk_err_soft: sk_err_soft,
        sk_backlog_len: sk_backlog_len,
        sk_write_memory_queued: sk_write_memory_queued,
        sk_receive_buffer_size: sk_receive_buffer_size,
        sk_ack_backlog: sk_ack_backlog,
        sk_drops: new_drops(sk_pointer, sk_drops),
        cgroup_id,
    };

    Ok(packet_loss_metrics)
}

/// Drops added to the socket since its previous event.
///
/// `sk_drops` counts from the creation of the socket: reported as it is, the same drops would be
/// added again on every event. A count lower than the previous one means that the address now
/// belongs to a new socket, so all its drops are new.
fn new_drops(sk_pointer: *const u8, sk_drops: i32) -> i32 {
    let key = sk_pointer as *mut core::ffi::c_void;
    let map_ptr = &raw mut SK_LAST_DROPS;
    let last = unsafe { (*map_ptr).get(&key) }.copied().unwrap_or(0);
    if sk_drops == last {
        return 0;
    }
    if unsafe { (*map_ptr).insert(&key, &sk_drops, 0) }.is_err() {
        // the new count was not saved: report these drops with the next event instead of twice
        return 0;
    }
    if sk_drops < last { sk_drops } else { sk_drops - last }
}

pub fn on_connect(ctx: ProbeContext) -> Result<(), i64> {
    let sk = ctx.arg::<*mut bindings::sock>(0).ok_or(1i64)?;
    if sk.is_null() {
        return Err(1);
    }

    let tgid = (unsafe { bpf_get_current_pid_tgid() } >> 32) as u32;
    let cgroup_id: u64 = unsafe { bpf_get_current_cgroup_id() };
    let mut start = TimeStampStartInfo {
        comm: [0; TASK_COMM_LEN],
        ts_ns: unsafe { bpf_ktime_get_ns() },
        tgid,
        cgroup_id,
    };
    unsafe {
        let comm_result = bpf_get_current_comm();
        if let Ok(comm) = comm_result {
            start.comm.copy_from_slice(&comm);
        }
        let map_ptr = &raw mut TIME_STAMP_START;
        (*map_ptr)
            .insert(&(sk as *mut core::ffi::c_void), &start, 0)
            .map_err(|_| 1)?;
    }
    Ok(())
}

pub fn on_rcv_state_process(ctx: ProbeContext) -> Result<(), i64> {
    // On some kernels, kprobe wrapper puts `sk` at arg0; on others arg1.
    let sk = ctx.arg::<*mut bindings::sock>(0).unwrap_or(ptr::null_mut());
    let sk = if sk.is_null() {
        ctx.arg::<*mut bindings::sock>(1).ok_or(1i64)?
    } else {
        sk
    };

    if sk.is_null() {
        return Err(1);
    }

    let skc_daddr_off = 0;
    let skc_rcv_saddr_off = 4;
    let skc_dport_off = 12;
    let skc_num_off = 14;
    let skc_family_off = 16;
    let skc_state_off = 18;
    let skc_v6_daddr_off = 56;
    let skc_v6_rcv_saddr_off = 72;

    let state = unsafe { bpf_probe_read_kernel::<u8>((sk as usize + skc_state_off) as *const u8) }
        .map_err(|_| 1)?;

    if state != TCP_SYN_SENT {
        return Ok(());
    }

    let start = unsafe {
        let map_ptr = &raw const TIME_STAMP_START;
        (*map_ptr).get(&((sk as usize) as *mut core::ffi::c_void))
    }
    .ok_or(1i64)?;
    let now = unsafe { bpf_ktime_get_ns() };
    let delta = now as i64 - start.ts_ns as i64;
    if delta <= 0 {
        unsafe {
            let map_ptr = &raw mut TIME_STAMP_START;
            let _ = (*map_ptr).remove(&((sk as usize) as *mut core::ffi::c_void));
        }
        return Ok(());
    }

    let mut ev = TimeStampEvent {
        delta_us: (delta as u64) / 1_000,
        ts_us: now / 1_000,
        tgid: start.tgid,
        comm: start.comm,
        lport: 0,
        dport_be: 0,
        af: 0,
        saddr_v4: 0,
        daddr_v4: 0,
        saddr_v6: [0; 4],
        daddr_v6: [0; 4],
        cgroup_id: start.cgroup_id,
    };

    // family, ports
    ev.af = unsafe {
        bpf_probe_read_kernel::<u16>((sk as usize + skc_family_off) as *const u16).map_err(|_| 1)?
    };
    ev.lport = unsafe {
        bpf_probe_read_kernel::<u16>((sk as usize + skc_num_off) as *const u16).map_err(|_| 1)?
    };
    ev.dport_be = unsafe {
        bpf_probe_read_kernel::<u16>((sk as usize + skc_dport_off) as *const u16).map_err(|_| 1)?
    };

    if ev.af == AF_INET {
        ev.saddr_v4 = unsafe {
            bpf_probe_read_kernel::<u32>((sk as usize + skc_rcv_saddr_off) as *const u32)
                .map_err(|_| 1)?
        };
        ev.daddr_v4 = unsafe {
            bpf_probe_read_kernel::<u32>((sk as usize + skc_daddr_off) as *const u32)
                .map_err(|_| 1)?
        };
    } else {
        // read 16 bytes as four u32 words
        for i in 0..4 {
            ev.saddr_v6[i] = unsafe {
                bpf_probe_read_kernel::<u32>(
                    (sk as usize + skc_v6_rcv_saddr_off + i * 4) as *const u32,
                )
                .map_err(|_| 1)?
            };
            ev.daddr_v6[i] = unsafe {
                bpf_probe_read_kernel::<u32>((sk as usize + skc_v6_daddr_off + i * 4) as *const u32)
                    .map_err(|_| 1)?
            };
        }
    }

    // emit + cleanup
    unsafe {
        bpf_perf_event_output(
            ctx.as_ptr(),
            &raw const TIME_STAMP_EVENTS as *const _ as *mut _,
            0, // BPF_F_CURRENT_CPU
            &ev as *const _ as *mut _,
            (mem::size_of::<TimeStampEvent>() as u32).into(),
        );
        let map_ptr = &raw mut TIME_STAMP_START;
        let _ = (*map_ptr).remove(&((sk as usize) as *mut core::ffi::c_void));
    }

    Ok(())
}
