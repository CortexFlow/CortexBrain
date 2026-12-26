use core::net::Ipv4Addr;

use aya_ebpf::{
    helpers::{bpf_get_current_pid_tgid},
    programs::{TcContext},
};
use aya_log_ebpf::info;

use crate::data_structures::{ BlocklistHit, ConnArray, PacketLog };
use crate::data_structures::{ EVENTS,BLOCKLIST,BLOCKLIST_EVENTS };
use crate::offsets::OFFSETS;

// docs:
//
// Linux lets a TC program call bpf_get_current_pid_tgid only from version 6.10. Before that the verifier refuses
// the whole classifier as soon as it reaches the call. The identity service sets this constant to 1 before loading
// the object when the kernel is recent enough. When it is 0 the verifier sees that the branch in current_pid() is
// never taken and does not check the call.
//
#[unsafe(no_mangle)]
static TC_PID_HELPER: u8 = 0;

#[inline(always)]
fn current_pid() -> u32 {
    if unsafe { core::ptr::read_volatile(&raw const TC_PID_HELPER) } == 0 {
        return 0;
    }
    bpf_get_current_pid_tgid() as u32
}

// docs:
//
// This is the main traffic control functions. Takes a TcContext ("ctx") and retrieves many useful info about
// the incoming packet by reading the corresponding bytes in the network stack
//
// The functions returns the following info:
//      - source ip (src_ip)
//      - destination ip (dst_ip)
//      - source port (src_port)
//      - destination port (dst_port)
//      - protocol (proto)
//      - kernel PID (pid)
//
// Features: 
// Users can directly block one ip or a list of ips. The ip addresses goes directly into the blocklist hashmap 
// and allows users to block the ips before entering into the userspace
//
// Returns a Result with a unit type () and a i64 error code

pub fn try_identity_classifier(ctx: TcContext) -> Result<(), i64> {
    let eth_proto = u16::from_be(ctx.load::<u16>(12).map_err(|_| 1)?);

    // only ipv4 protcol allowed
    if eth_proto != OFFSETS::IPV4_ETHERTYPE {
        return Ok(());
    }

    // read if the packets has Options
    let first_ipv4_byte = u8::from_be(ctx.load::<u8>(OFFSETS::ETH_STACK_BYTES).map_err(|_| 1)?);
    let ihl = (first_ipv4_byte &
        0x0f) as usize; /* 0x0F=00001111 &=AND bit a bit operator to extract the last 4 bit*/
    let ip_header_len = ihl * 4; //returns the header lenght in bytes

    // get the source ip,destination ip and connection id
    let src_ip = ctx.load::<u32>(OFFSETS::SRC_T0TAL_BYTES_OFFSET).map_err(|_| 1)?; // ETH+SOURCE_ADDRESS
    let src_port = u16::from_be(
        ctx
            .load::<u16>(
                OFFSETS::ETH_STACK_BYTES + ip_header_len + OFFSETS::SRC_PORT_OFFSET_FROM_IP_HEADER
            )
            .map_err(|_| 1)?
    ); // 14+IHL-Lenght+0
    let dst_ip = ctx.load::<u32>(OFFSETS::DST_T0TAL_BYTES_OFFSET).map_err(|_| 1)?; // ETH+ DESTINATION_ADDRESS
    let dst_port = u16::from_be(
        ctx
            .load::<u16>(
                OFFSETS::ETH_STACK_BYTES + ip_header_len + OFFSETS::DST_PORT_OFFSET_FROM_IP_HEADER
            )
            .map_err(|_| 1)?
    ); // 14+IHL-Lenght+0
    let proto = u8::from_be(ctx.load::<u8>(OFFSETS::PROTOCOL_T0TAL_BYTES_OFFSET).map_err(|_| 1)?);

    let pid: u32 = current_pid();

    // check if the address is in the blocklist
    // `ctx.load::<u32>` returns the raw packet bytes in host order, so native-endian
    // conversion restores the octet sequence used as the map key.
    let src_ip_key: [u8; 4] = src_ip.to_ne_bytes();

    // blocklist logic
    if unsafe { BLOCKLIST.get(&src_ip_key).is_some() } {
        let hit = BlocklistHit { src_ip };
        unsafe {
            BLOCKLIST_EVENTS.output(&ctx, &hit, 0);
        }
        info!(
            &ctx,
            "Blocking address: {}. Reason: Address is in a BLOCKLIST",
            Ipv4Addr::from(src_ip_key)
        );
        return Err(1);
    } else {
        let key = ConnArray {
            src_ip,
            dst_ip,
            src_port,
            dst_port,
            proto,
        };

        let log = PacketLog {
            proto,
            _pad0: [0; 3],
            src_ip,
            src_port,
            _pad1: [0; 2],
            dst_ip,
            dst_port,
            _pad2: [0; 2],
            pid,
        };
        unsafe {
            EVENTS.output(&ctx, &log, 0); //output to userspace
        }
    }
    Ok(())
}
