//! A whole datagram, before anything is known of who sent it: refused, or read as a packet that
//! is written back as one read the same.

#![no_main]

use b3313_protocol::{PROTOCOL_VERSION, Packet};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // What every datagram begins with, compared whole, which chance would take ages to meet.
    let mut datagram = b"B3NP".to_vec();
    datagram.push(PROTOCOL_VERSION);
    datagram.extend_from_slice(data);
    let Ok(packet) = Packet::decode(&datagram) else {
        return;
    };
    let written = packet.encode();
    match Packet::decode(&written) {
        Ok(again) => assert_eq!(again.encode(), written),
        Err(error) => panic!("its own packet was refused: {error}"),
    }
});
