use aya_ebpf::programs::ProbeContext;
use aya_ebpf::helpers::{
    bpf_get_current_comm,
    bpf_get_current_pid_tgid,
    bpf_get_current_cgroup_id,
};

use crate::bindings::{ sk_buff };
use crate::offsets::OFFSETS;
use crate::data_structures::{ DIRECTION_EGRESS, PACKET_REGISTRY, TcpPacketRegistry };
use crate::veth_tracer::{ read_linux_inner_struct, read_linux_inner_value };

const IPPROTO_TCP: u8 = 6;
const TCP_SYN: u8 = 0x02;
const TCP_ACK: u8 = 0x10;

// docs:
//
// Addresses and ports of a new connection, in network byte order because the userspace converts them
//
struct Connection {
    src_ip: u32,
    dst_ip: u32,
    src_port: u16,
    dst_port: u16,
}

// docs:
//
// Connection opened by a remote host, from tcp_v4_rcv(struct sk_buff *skb)
//
// how skb works? http://oldvger.kernel.org/~davem/skb_data.html
//
// ref: https://elixir.bootlin.com/linux/v6.17.7/source/net/ipv4/tcp_ipv4.c#L2195
//
// ip_local_deliver_finish removes the IPv4 header before calling tcp_v4_rcv, so skb->data points to the TCP header
// and the IPv4 header is in the 20 bytes before it. A header with options is longer than that: it does not start
// with 0x45 (version 4, 5 words) and it is skipped.
//
// Only the first segment of a connection has SYN without ACK. The others return None, otherwise there would be one
// event for every segment received by the host.
//
fn incoming_connection(ctx: &ProbeContext) -> Result<Option<Connection>, i64> {
    let sk_buff_pointer: *const sk_buff = ctx.arg(0).ok_or(1i64)?;
    // first control: i'm, verifying that the pointer is not null
    if sk_buff_pointer.is_null() {
        return Err(1);
    }

    let tcp_header = read_linux_inner_struct::<u8>(
        sk_buff_pointer as *const u8,
        OFFSETS::SKB_DATA_POINTER
    )?;
    let flags = read_linux_inner_value::<u8>(tcp_header, OFFSETS::TCP_FLAGS_OFFSET)?;
    if flags & (TCP_SYN | TCP_ACK) != TCP_SYN {
        return Ok(None);
    }

    let ipv4_header = tcp_header.wrapping_sub(OFFSETS::IPV4_HEADER_LEN);
    let first_ipv4_byte = read_linux_inner_value::<u8>(ipv4_header, 0)?;
    let proto = read_linux_inner_value::<u8>(ipv4_header, OFFSETS::IPV4_PROTOCOL_OFFSET)?;
    if first_ipv4_byte != 0x45 || proto != IPPROTO_TCP {
        return Ok(None);
    }

    Ok(Some(Connection {
        src_ip: read_linux_inner_value(ipv4_header, OFFSETS::SRC_BYTE_OFFSET)?,
        dst_ip: read_linux_inner_value(ipv4_header, OFFSETS::DST_BYTE_OFFSET)?,
        src_port: read_linux_inner_value(tcp_header, OFFSETS::SRC_PORT_OFFSET_FROM_IP_HEADER)?,
        dst_port: read_linux_inner_value(tcp_header, OFFSETS::DST_PORT_OFFSET_FROM_IP_HEADER)?,
    }))
}

// docs:
//
// Connection opened by a process of this host, from tcp_connect(struct sock *sk)
//
// tcp_v4_connect calls tcp_connect when the source address and both ports are in the socket. At the beginning of
// tcp_v4_connect they are not there yet.
//
fn outgoing_connection(ctx: &ProbeContext) -> Result<Option<Connection>, i64> {
    let sock_pointer: *const u8 = ctx.arg(0).ok_or(1i64)?;

    let dst_ip = read_linux_inner_value::<u32>(sock_pointer, OFFSETS::SOCK_DST_ADDRESS)?;
    if dst_ip == 0 {
        return Ok(None); // tcp_connect is also called for IPv6, where there is no IPv4 destination
    }

    Ok(Some(Connection {
        src_ip: read_linux_inner_value(sock_pointer, OFFSETS::SOCK_SRC_ADDRESS)?,
        dst_ip,
        // the only one that the kernel keeps in host byte order
        src_port: read_linux_inner_value::<u16>(sock_pointer, OFFSETS::SOCK_SRC_PORT)?.to_be(),
        dst_port: read_linux_inner_value(sock_pointer, OFFSETS::SOCK_DST_PORT)?,
    }))
}

// docs:
//
// Sends a TcpPacketRegistry event for every new TCP connection. The process is the one that opens the connection for
// DIRECTION_EGRESS. For DIRECTION_INGRESS it is the one that was running when the packet arrived
//
pub fn try_tcp_analyzer(ctx: ProbeContext, direction: u8) -> Result<u32, i64> {
    let connection = if direction == DIRECTION_EGRESS {
        outgoing_connection(&ctx)?
    } else {
        incoming_connection(&ctx)?
    };

    if let Some(Connection { src_ip, dst_ip, src_port, dst_port }) = connection {
        let proto = IPPROTO_TCP;
        let command = bpf_get_current_comm()?;
        let pid = (bpf_get_current_pid_tgid() >> 32) as u32;
        let cgroup_id = unsafe { bpf_get_current_cgroup_id() };

        let log = TcpPacketRegistry {
            proto,
            _pad0: [0; 3],
            src_ip,
            dst_ip,
            src_port,
            dst_port,
            pid,
            command,
            direction,
            _pad1: [0; 3],
            cgroup_id,
        };
        unsafe {
            PACKET_REGISTRY.output(&ctx, &log, 0);
        }
    }

    Ok(0)
}
