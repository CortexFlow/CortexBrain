use aya_ebpf::{
    macros::map,
    maps::{HashMap, LruPerCpuHashMap, PerfEventArray},
};

// docs:
// PacketLog structure used to track an incoming network packet
//
// proto: packet protol (ex. TCP,UDP,ICMP)
// src_ip: source address ip
// src_port: source address port
// dst_ip: destination ip
// dst_port: destination port
// pid: kernel process ID, 0 when the kernel does not let a TC program read it (see TC_PID_HELPER in tc.rs)
//
// The _pad fields are the bytes the compiler would leave between the others. They are written explicitly
// because older kernels refuse to send a stack buffer with uninitialised bytes to userspace.
//

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PacketLog {
    pub proto: u8,
    pub _pad0: [u8; 3],
    pub src_ip: u32,
    pub src_port: u16,
    pub _pad1: [u8; 2],
    pub dst_ip: u32,
    pub dst_port: u16,
    pub _pad2: [u8; 2],
    pub pid: u32,
}
const _: () = assert!(core::mem::size_of::<PacketLog>() == 24);

// This structure is only for active connections (TODO: investigate if this is really useful)
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ConnArray {
    pub src_ip: u32,
    pub dst_ip: u32,
    pub src_port: u16,
    pub dst_port: u16,
    pub proto: u8,
}

// docs:
// VethLog structure used to track virtual ethernet interfaces creation and deletion
//
// name: veth name
// state: socket state
// dev_addr: veth device addresses
// event_type: creation or deletion
// netns: veth network namespace
// pid: kernel process ID
//

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct VethLog {
    pub name: [u8; 16],    // 16 bytes: veth interface name
    pub state: u64,        // 8 bytes: state variable (unsigned long in kernel)
    pub dev_addr: [u8; 6], // 6 bytes: device address
    pub event_type: u8,    // 1 byte: 1 for veth creation, 2 for veth destruction
    pub netns: u32,        // 4 bytes: network namespace inode number
    pub pid: u32,          // 4 bytes: PID that triggered the event
}

// docs:
// Packet dropped by the TC classifier because the source address is in the blocklist.
//
// src_ip: source address of the blocked packet
//
#[repr(C)]
#[derive(Clone, Copy)]
pub struct BlocklistHit {
    pub src_ip: u32,
}

pub const DIRECTION_INGRESS: u8 = 0;
pub const DIRECTION_EGRESS: u8 = 1;

// TODO: write documentation about this structure
// The _pad fields are explicit for the same reason as in PacketLog
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TcpPacketRegistry {
    pub proto: u8,
    pub _pad0: [u8; 3],
    pub src_ip: u32,
    pub dst_ip: u32,
    pub src_port: u16,
    pub dst_port: u16,
    pub pid: u32,
    pub command: [u8; 16],
    pub direction: u8,
    pub _pad1: [u8; 3],
    pub cgroup_id: u64,
}
const _: () = assert!(core::mem::size_of::<TcpPacketRegistry>() == 48);

// docs:
//
// BPF maps used in the conntracker programs
//
// VETH_EVENTS: PerfEventArray used in the veth_tracer functions (veth_tracer.rs module)
//
// BLOCKLIST: an hashmap used to block addresses -----> TODO: key and values are the same for semplicity but we need to
//            investigate the possibility to save the service name or the timestamp registered when the command was executed or a simple int index
//

#[map(name = "events_map", pinning = "by_name")]
pub static mut EVENTS: PerfEventArray<PacketLog> = PerfEventArray::new(0);

// FIXME: this might be useless
#[map(name = "ConnectionTrackerMap")]
pub static mut CONNTRACKER: LruPerCpuHashMap<ConnArray, u8> =
    LruPerCpuHashMap::with_max_entries(65536, 0);

#[map(name = "veth_identity_map", pinning = "by_name")]
pub static mut VETH_EVENTS: PerfEventArray<VethLog> = PerfEventArray::new(0);

#[map(name = "Blocklist", pinning = "by_name")]
pub static mut BLOCKLIST: HashMap<[u8; 4], [u8; 4]> = HashMap::with_max_entries(1024, 0);
//here i need to pass an address like this: [135,171,168,192]

#[map(name = "TcpPacketRegistry", pinning = "by_name")]
pub static mut PACKET_REGISTRY: PerfEventArray<TcpPacketRegistry> = PerfEventArray::new(0);

#[map(name = "BlocklistEvents", pinning = "by_name")]
pub static mut BLOCKLIST_EVENTS: PerfEventArray<BlocklistHit> = PerfEventArray::new(0);

#[map(name = "tracked_veth", pinning = "by_name")]
// This map takes a registry of tracked veth interfaces
// The maximum number of characters is 16 of type u8
pub static mut TRACKED_VETH: HashMap<[u8; 16], [u8; 8]> = HashMap::with_max_entries(1024, 0);
