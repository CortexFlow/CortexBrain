use core::net::Ipv4Addr;

use aya_ebpf::{
    bindings::{TC_ACT_OK, TC_ACT_SHOT},
    helpers::{bpf_get_current_pid_tgid},
    programs::{TcContext},
};
use aya_log_ebpf::info;

use crate::data_structures::{ BlocklistHit, ConnArray, PacketLog };
use crate::data_structures::{ EVENTS,BLOCKLIST,BLOCKLIST_EVENTS };
use crate::offsets::OFFSETS;

// docs:
//
// This is the main traffic control functions. Takes a TcContext ("ctx") and retrieves many useful info about
// the incoming packet by reading the corresponding bytes in the network stack
//
// The functions returns the following info:
//      - source ip (src_ip)
//      - destination ip (dst_ip)
//      - source port (src_port), in network byte order
//      - destination port (dst_port), in network byte order
//      - protocol (proto)
//      - kernel PID (pid)
//
// Features: 
// Users can directly block one ip or a list of ips. The ip addresses goes directly into the blocklist hashmap 
// and allows users to block the ips before entering into the userspace
//
// Returns a Result with the TC action and a i64 error code. The action is TC_ACT_SHOT only when the source address
// is in the blocklist. The error means that the IPv4 header cannot be read

pub fn try_identity_classifier(ctx: TcContext) -> Result<i32, i64> {
    let eth_proto = u16::from_be(ctx.load::<u16>(12).map_err(|_| 1)?);

    // only ipv4 protcol allowed
    if eth_proto != OFFSETS::IPV4_ETHERTYPE {
        return Ok(TC_ACT_OK);
    }

    // read if the packets has Options
    let first_ipv4_byte = u8::from_be(ctx.load::<u8>(OFFSETS::ETH_STACK_BYTES).map_err(|_| 1)?);
    let ihl = (first_ipv4_byte &
        0x0f) as usize; /* 0x0F=00001111 &=AND bit a bit operator to extract the last 4 bit*/
    let ip_header_len = ihl * 4; //returns the header lenght in bytes

    // get the source ip,destination ip and connection id
    let src_ip = ctx.load::<u32>(OFFSETS::SRC_T0TAL_BYTES_OFFSET).map_err(|_| 1)?; // ETH+SOURCE_ADDRESS
    let dst_ip = ctx.load::<u32>(OFFSETS::DST_T0TAL_BYTES_OFFSET).map_err(|_| 1)?; // ETH+ DESTINATION_ADDRESS

    // Only the first fragment of a datagram has the ports, and the last one can be shorter than the 4 bytes read
    // here. A packet without ports is reported with port 0. The byte order is left as it is in the packet because
    // the userspace converts it
    let fragment_offset = u16::from_be(
        ctx.load::<u16>(OFFSETS::ETH_STACK_BYTES + OFFSETS::IPV4_FRAGMENT_OFFSET).map_err(|_| 1)?
    ) & 0x1fff;
    let load_port = |port_offset: usize| {
        if fragment_offset != 0 {
            return 0;
        }
        ctx.load::<u16>(OFFSETS::ETH_STACK_BYTES + ip_header_len + port_offset).unwrap_or(0) // 14+IHL-Lenght+offset
    };
    let src_port = load_port(OFFSETS::SRC_PORT_OFFSET_FROM_IP_HEADER);
    let dst_port = load_port(OFFSETS::DST_PORT_OFFSET_FROM_IP_HEADER);
    let proto = u8::from_be(ctx.load::<u8>(OFFSETS::PROTOCOL_T0TAL_BYTES_OFFSET).map_err(|_| 1)?);

    let pid: u32 = bpf_get_current_pid_tgid() as u32;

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
        return Ok(TC_ACT_SHOT);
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
            src_ip,
            src_port,
            dst_ip,
            dst_port,
            pid,
        };
        unsafe {
            EVENTS.output(&ctx, &log, 0); //output to userspace
        }
    }
    Ok(TC_ACT_OK)
}
