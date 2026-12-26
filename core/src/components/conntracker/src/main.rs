// docs:
//
// This file contains the code for the identity service
//  Functionalities:
//      1. Creates a PacketLog structure to track incoming packets
//      2. Creates a VethLog structure to track veth creation and veth eletetion events
//      3. VethLog Tracking Parameters: NAME,STATE,DEVICE_ADDRESS,EVENT_TYPE,NETNS INUM.
//      4. PacketLog Tracking Parameters: SRC_IP.SRC_PORT,DST_IP,DST_PORT,PROTOCOL,PID(HOOK)
//      5. Store CONNECTION_ID in a BPF LRU HASHMAP and pass PID to the user space to identify ACTIVE CONNECTIONS
//

#![no_std]
#![no_main]
#![allow(warnings)]

// Imports

mod bindings;
mod data_structures;
mod offsets;
mod tc;
mod tcp_analyzer;
mod veth_tracer;

use aya_ebpf::{
    bindings::TC_ACT_OK,
    macros::{classifier, kprobe},
    programs::{ProbeContext, TcContext},
};

use crate::data_structures::{DIRECTION_EGRESS, DIRECTION_INGRESS};
use crate::tc::try_identity_classifier;
use crate::tcp_analyzer::try_tcp_analyzer;
use crate::veth_tracer::try_veth_tracer;

// TODO: add function to track
// 1. kprobe:tcp_enter_memory_pressure
// 2. kprobe:tcp_create_openreq_child (https://elixir.bootlin.com/linux/v6.18.6/source/net/ipv4/tcp_ipv4.c#L1776) [function: *tcp_v4_syn_recv_sock]

// docs:
//
// virtual ethernet (veth) interface tracer:
// This function is triggered when a virtual ethernet interface is created
//

#[kprobe]
pub fn veth_creation_trace(ctx: ProbeContext) -> u32 {
    match try_veth_tracer(ctx, 1) {
        Ok(ret_val) => ret_val,
        Err(ret_val) => ret_val.try_into().unwrap_or(1),
    }
}

// docs:
//
// virtual ethernet (veth) interface tracer:
// This function is triggered when a virtual ethernet interface is deleted
//

#[kprobe]
pub fn veth_deletion_trace(ctx: ProbeContext) -> u32 {
    match try_veth_tracer(ctx, 2) {
        Ok(ret_val) => ret_val,
        Err(ret_val) => ret_val.try_into().unwrap_or(1),
    }
}

// docs: this classifier acts in the very first step when a packet is logged
//
// Linux networking stack:
//
//  6.Socket Layer
//         |
//  5.TCP Stack
//         |
//  4.Netfilter
//         |
//  3.Traffic control (TC)
//         |
//  2.XDP
//         |
//  1.Network interface
//         |
// Incoming Packet
//
// so we also need to extract the data from a second source in a kprobe context and correlate the data to catch
// most of the value, without losing the ability to block a packet from the very early stages

#[classifier]
pub fn identity_classifier(ctx: TcContext) -> i32 {
    match try_identity_classifier(ctx) {
        Ok(action) => action,
        Err(_) => TC_ACT_OK, // without a readable IPv4 header there is no address to block
    }
}

// docs:
//
// this kprobe retrieves pid data and task id of an incoming packet

// this kprobe separation is needed because every kprobe program can be attached only one time.
// if you try to attach the same program the kernel returns this error: "Program is already attached"
// this is the reason why we have tcp_message_tracer_connect and tcp_message_tracer_rcv that are essentially the same functions
// but in the kernel space one is attached to the tcp_v4_connect kprobe and one to the tcp_v4_rcv kprobe
// TODO: a good addition to the library will be a function that check if the program is already attached:
// if the program is attached it creates a safe copy of the program to attach a second kernel symbol (kprobes)
// if the program is not attached we have the traditional behaviour (load the program + attach the program to the kernel symbol (kprobes))

#[kprobe]
pub fn tcp_message_tracer_connect(ctx: ProbeContext) -> u32 {
    match try_tcp_analyzer(ctx, DIRECTION_EGRESS) {
        Ok(ret_val) => ret_val,
        Err(ret_val) => ret_val.try_into().unwrap_or(1),
    }
}

#[kprobe]
pub fn tcp_message_tracer_rcv(ctx: ProbeContext) -> u32 {
    match try_tcp_analyzer(ctx, DIRECTION_INGRESS) {
        Ok(ret_val) => ret_val,
        Err(ret_val) => ret_val.try_into().unwrap_or(1),
    }
}

//ref:https://elixir.bootlin.com/linux/v6.15.1/source/include/uapi/linux/ethtool.h#L536
//https://elixir.bootlin.com/linux/v6.15.1/source/drivers/net/veth.c#L268
//https://eunomia.dev/tutorials/3-fentry-unlink/

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {}
}
