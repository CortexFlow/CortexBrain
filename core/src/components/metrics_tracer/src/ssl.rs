// observe L5 and L6 connections

use crate::data_structures::{SSL_CTX_MAP, SSL_EVENTS, SslEvent};
use crate::ssl;
use aya_ebpf::helpers::{
    bpf_get_current_cgroup_id, bpf_get_current_comm, bpf_get_current_pid_tgid, bpf_ktime_get_ns,
    bpf_probe_read_user, bpf_probe_read_user_buf, bpf_probe_read_user_str_bytes,
};
use aya_ebpf::macros::map;
use aya_ebpf::maps::LruHashMap;
use aya_ebpf::programs::{ProbeContext, RetProbeContext};

// store the context of an SSL_EVENT
#[repr(C, packed)]
#[derive(Clone, Copy, bytemuck::Zeroable)]
struct SSL_CTX_STRUCT {
    buf_ptr: *const u8,
    num_ptr: i32,
}

/// LRU for the same reason as `SSL_CTX_MAP`: a thread killed inside `SSL_read`/`SSL_write` never
/// removes its entry, and once a plain `HashMap` is full every new call fails to insert.
#[map(name = "ssl_ctx_data_map")]
pub static mut SSL_CTX_DATA_MAP: LruHashMap<u64, SSL_CTX_STRUCT> =
    LruHashMap::<u64, SSL_CTX_STRUCT>::with_max_entries(4096, 0);

/// store requested bytes keyed by pid_tgid
/// This is the main entrypoint when working with SSL
/// this function reads the parameters passed to the SSL_READ function
/// int SSL_read(SSL *ssl, void *buf, int num);
/// later we capture the *buf to inspect the traffic. Next the buffer is correlated with the pid_tgid
/// and placed into the SslEvent structure
///
pub fn try_ssl_start(ctx: &ProbeContext) -> Result<(), i64> {
    let num_bytes = ctx.arg::<i32>(2).ok_or(1i64)?;
    let pid_tgid = unsafe { bpf_get_current_pid_tgid() };
    let map_ptr = unsafe { &raw mut SSL_CTX_MAP };
    let ctx_data_map_ptr = unsafe { &raw mut SSL_CTX_DATA_MAP };
    let buf_pointer: *const u8 = unsafe { ctx.arg(1).ok_or(1i64)? }; // here i'm reading the pointer to the *buf 
    let num_pointer: i32 = unsafe { ctx.arg(2).ok_or(1i64)? }; // here i'm reading the pointer to the int num 

    let ssl_ctx_data = SSL_CTX_STRUCT {
        buf_ptr: buf_pointer,
        num_ptr: num_pointer,
    };

    unsafe {
        (*map_ptr)
            .insert(&pid_tgid, &num_bytes, 0)
            .map_err(|_| 1i64)?;
    }
    unsafe {
        (*ctx_data_map_ptr)
            .insert(&pid_tgid, &ssl_ctx_data, 0)
            .map_err(|_| 1i64)?;
    }

    Ok(())
}

// ssl return: emit event with actual transferred bytes
// this works as uretprobe so this function only reads to the return value of
// the SSL_READ function
// we also read the buffer from the stored *num
pub fn try_ssl_event_end(ctx: &RetProbeContext, direction: u8) -> Result<(), i64> {
    let size = ctx.ret::<i32>();
    let pid_tgid = unsafe { bpf_get_current_pid_tgid() }; // extracts pid and tgid
    let tgid = (pid_tgid >> 32) as u32; // read only tgid 
    let cgroup_id: u64 = unsafe { bpf_get_current_cgroup_id() };

    let map_ptr = unsafe { &raw mut SSL_CTX_MAP };
    let ctx_data_map_ptr = unsafe { &raw mut SSL_CTX_DATA_MAP };
    let requested = unsafe { (*map_ptr).get(&pid_tgid) }.copied().ok_or(1i64)?;

    let comm = unsafe { bpf_get_current_comm() }.map_err(|_| 1i64)?; // get current command that generates the event
    let ts_us = unsafe { bpf_ktime_get_ns() } / 1_000; // get current time in nanoseconds

    // request the SSL_CTX_STRUCT from the SSL_CTX_DATA_MAP
    let ctx_struct = unsafe { (*ctx_data_map_ptr).get(&pid_tgid).copied().ok_or(1i64) }?; // returns the CTX struct from the CTX_MAP_DATA
    // then use the read buffer helper to return the buffer data
    let buf_ptr = ctx_struct.buf_ptr;
    let num_ptr = ctx_struct.num_ptr;

    let mut data = [0u8; 256];

    let mut ev = SslEvent {
        tgid,
        comm,
        ts_us,
        direction,
        size,
        requested,
        cgroup_id,
        decrypted_buffer: data,
    };

    if size > 0 {
        let n = (size as usize).min(256);
        let decrypted_buffer =
            unsafe { bpf_probe_read_user_buf(buf_ptr, &mut ev.decrypted_buffer[..n]) }
                .map_err(|_| 1i64)?;
    }
    // then emit the buffer data using the SslEvent structure and the SSL_EVENTS perf buffer
    unsafe {
        SSL_EVENTS.output(ctx, &ev, 0); // emit the event
        (*map_ptr).remove(&pid_tgid); // remove the emitted event from the MAP
        (*ctx_data_map_ptr).remove(&pid_tgid); // cleanup from the CTX_DATA_MAP
    }

    Ok(())
}
