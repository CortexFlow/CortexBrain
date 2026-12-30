use aya_ebpf::{
    EbpfContext,
    helpers::{bpf_get_current_pid_tgid, generated::bpf_get_current_cgroup_id},
    programs::TracePointContext,
};

use crate::data_structures::{
    CPU_FREQUENCY, CPU_IDLE, CPU_IDLE_LAST_STATE, CpuFrequency, CpuIdle, SchedStatWait,
};

/// Handler for the `power:cpu_idle` tracepoint.
///
/// The tracepoint fires twice per idle period: once with the C-state the CPU is
/// entering, and once with `PWR_EVENT_EXIT` (`(u32)-1`) when the CPU wakes up.
/// Only C-state changes are sent to userspace, so an event is skipped when:
/// - `state` is `PWR_EVENT_EXIT`, i.e. the CPU is leaving its idle state;
/// - `state` is the last state reported for that CPU (kept in `CPU_IDLE_LAST_STATE`).
///
/// The exit check is made on the incoming `state`, before the map lookup, so an
/// exit event is never stored as a CPU's last state: if it were, every later event
/// on that CPU would be skipped and the CPU would not be reported again.
pub fn cpu_idle(ctx: TracePointContext) -> Result<(), i64> {
    let state_offset = 8;
    let cpu_id_offset = 12;
    let state: u32 = unsafe { ctx.read_at(state_offset) }?;
    let cpu_id: u32 = unsafe { ctx.read_at(cpu_id_offset) }?;
    let cgroup_id = unsafe { bpf_get_current_cgroup_id() };

    if state == PWR_EVENT_EXIT {
        return Ok(());
    }

    let map_ptr = unsafe { &raw mut CPU_IDLE_LAST_STATE };
    let emit = match unsafe { (*map_ptr).get(&cpu_id) } {
        Some(last_state) => *last_state != state,
        None => true,
    };

    if emit {
        let _ = unsafe { (*map_ptr).insert(&cpu_id, &state, 0) };
        let event = CpuIdle { cpu_id, state };
        unsafe { CPU_IDLE.output(&ctx, &event, 0) };
    }

    Ok(())
}

/// `state` value of power:cpu_idle when a CPU leaves its idle state.
const PWR_EVENT_EXIT: u32 = u32::MAX;

pub fn per_cpu_bytes_alloc(ctx: &TracePointContext) -> Result<((u32, u32, [u8; 16])), i64> {
    let bytes_alloc_offset = 64;
    let pid_offset = 4;
    let bytes_alloc = unsafe { ctx.read_at(bytes_alloc_offset) }?;
    //let tgid: u32 = unsafe { ctx.read_at(tgid_offset) }?;
    let pid_tgid: u64 = bpf_get_current_pid_tgid();
    let tgid: u32 = (pid_tgid >> 32) as u32;
    let command = ctx.command()?;

    //let cpu_freq_data = CpuFrequency {
    //    cpu_id,
    //    cpu_freq: state,
    //};

    //CPU_FREQUENCY.output(&ctx, &cpu_freq_data, 0);

    Ok((bytes_alloc, tgid, command))
}
// Linux 6.16 changed the `sched_stat_wait` tracepoint entry: `comm` became a
// `__data_loc` descriptor (u32: low 16 bits offset, high 16 bits length) and
// `delay` moved from offset 32 to offset 16. Before 6.16 `comm` is an inline
// 16-byte array at offset 8.
// The metrics service sets this constant before loading the object, so the
// verifier eliminates the branch for the format the running kernel does not use.
#[unsafe(no_mangle)]
static SCHED_STAT_WAIT_DATA_LOC: u8 = 0;

fn sched_stat_wait_uses_data_loc() -> bool {
    unsafe { core::ptr::read_volatile(&raw const SCHED_STAT_WAIT_DATA_LOC) != 0 }
}

fn extract_command_from_data_loc(ctx: &TracePointContext, data_loc: u32) -> Result<[u8; 16], i64> {
    let offset = (data_loc & 0xFFFF) as usize;
    let length = (data_loc >> 16) as usize;
    let mut command = [0u8; 16];

    for i in 0..length.min(command.len()) {
        let byte: u8 = unsafe { ctx.read_at(offset + i)? };
        if byte == 0 {
            break;
        }
        command[i] = byte;
    }

    Ok(command)
}

// sometimes this tracepoint does not work. A possible fix is to enable the tracepoint using
// sudo sysctl kernel.sched_schedstats=1
pub fn sched_stat_wait(ctx: &TracePointContext) -> Result<SchedStatWait, i64> {
    let data_loc_format = sched_stat_wait_uses_data_loc();
    let delay_offset = if data_loc_format { 16 } else { 32 };
    let data_loc_offset = 8;
    let tid_offset = if data_loc_format { 12 } else { 24 }; // TID is the thread id in userspace and it's different from TGID or PID

    let tid: u32 = unsafe { ctx.read_at(tid_offset)? };
    let data_loc = unsafe { ctx.read_at(data_loc_offset)? };

    let delay = unsafe { ctx.read_at(delay_offset) }?;
    let command: [u8; 16] = if data_loc_format {
        extract_command_from_data_loc(ctx, data_loc)?
    } else {
        unsafe { ctx.read_at(data_loc_offset) }?
    };

    Ok(SchedStatWait {
        tid,
        delay,
        command,
    })
}

pub fn sched_stat_runtime(ctx: &TracePointContext) -> Result<((u32, u64, [u8; 16], u64)), i64> {
    let runtime_offset = 16;

    //let tgid: u32 = unsafe { ctx.read_at(tgid_offset) }?;
    let pid_tgid: u64 = bpf_get_current_pid_tgid();
    let tgid: u32 = (pid_tgid >> 32) as u32;
    let cgroup_id: u64 = unsafe { bpf_get_current_cgroup_id() };

    let runtime = unsafe { ctx.read_at(runtime_offset) }?;
    let command = ctx.command()?;

    Ok((tgid, runtime, command, cgroup_id))
}
