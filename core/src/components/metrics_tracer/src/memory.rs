use crate::data_structures::{MEM_ALLOC, MemAlloc};
use aya_ebpf::{
    EbpfContext,
    helpers::{bpf_get_current_cgroup_id, bpf_get_current_pid_tgid},
    programs::TracePointContext,
};

#[derive(Clone, Copy)]
pub struct MmapEvent {
    pub tgid: u32,
    pub addr: u64,
    pub len: u64,
    pub command: [u8; 16],
    pub cgroup_id: u64,
}

/// Read the fields of the `syscalls:sys_enter_mmap` tracepoint.
pub fn enter_mmap(ctx: &TracePointContext) -> Result<MmapEvent, i64> {
    let addr_offset = 16;
    let len_offset = 24;

    let pid_tgid: u64 = bpf_get_current_pid_tgid();
    let tgid: u32 = (pid_tgid >> 32) as u32;
    let cgroup_id: u64 = unsafe { bpf_get_current_cgroup_id() };
    let addr: u64 = unsafe { ctx.read_at(addr_offset)? };
    let len: u64 = unsafe { ctx.read_at(len_offset)? };
    let command = ctx.command()?;

    Ok(MmapEvent {
        tgid,
        addr,
        len,
        command,
        cgroup_id,
    })
}

pub fn trace_memory_allocation(ctx: &TracePointContext) -> Result<(), i64> {
    let mmap_event = enter_mmap(ctx)?;

    let memory_alloc_metrics = MemAlloc {
        tgid: mmap_event.tgid,
        addr: mmap_event.addr,
        length: mmap_event.len,
        command: mmap_event.command,
        cgroup_id: mmap_event.cgroup_id,
    };

    unsafe { MEM_ALLOC.output(ctx, &memory_alloc_metrics, 0) };

    Ok(())
}
