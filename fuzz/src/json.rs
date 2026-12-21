//! What a bot sends the bridge: refused, or read as JSON that is written back the same.

#![no_main]

use b3313_bridge::json::parse;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|text: &str| {
    let Ok(value) = parse(text) else {
        return;
    };
    assert_eq!(parse(&value.to_string()), Ok(value));
});
