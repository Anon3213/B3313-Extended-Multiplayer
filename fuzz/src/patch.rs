//! A patch from a file the player picked, on a small stand-in for a ROM: refused or applied.

#![no_main]

use b3313_bridge::game_setup::fuzz_apply_bps;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|patch: &[u8]| {
    let source: Vec<u8> = (0..=u8::MAX).cycle().take(1024).collect();
    let _ = fuzz_apply_bps(patch, &source);
});
