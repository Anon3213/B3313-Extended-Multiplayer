//! The messages of an opened datagram, which any player who has joined may send the server, and
//! the server every bridge: refused, or read as messages that are written back the same.

#![no_main]

use b3313_protocol::{bundle, unbundle};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(messages) = unbundle(data) else {
        return;
    };
    // Compared as bytes: a mod's number may be NaN, which is equal to nothing.
    let written = bundle(&messages);
    let mut again = Vec::new();
    for body in &written {
        match unbundle(body) {
            Ok(messages) => again.extend(messages),
            Err(error) => panic!("its own bundle was refused: {error}"),
        }
    }
    assert_eq!(bundle(&again), written);
});
