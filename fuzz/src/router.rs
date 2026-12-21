//! What the router, or anything else on the network, answers a server that asks for its port to
//! be opened: read or refused.

#![no_main]

use b3313_server::fuzz_read_answer;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|answer: &[u8]| {
    fuzz_read_answer(answer);
});
