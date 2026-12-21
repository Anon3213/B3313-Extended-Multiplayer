//! Shared progress: the stars, keys, cap switches and doors players get in a session.
//!
//! A block is the network part of the game's `struct MpProgress`: a flags word, 58 bytes of star
//! flags, the key flags and B3313's beta keys. Each is a set of bits that only ever grows, so blocks
//! combine with OR, and what a player newly got is their block less what was known.

/// The network part of the game's `struct MpProgress`, through `betaKeys`.
pub const PROGRESS_SIZE: usize = 0x42;

/// The save flags that are progress, as `MP_SHARED_SAVE_FLAGS` in `Multiplayer/mailbox.h`, which
/// the bridge checks. Any other bit in a block's flags word is dropped.
pub const SHARED_SAVE_FLAGS: u32 = 0x1F10_FFFE;

/// One player's or the session's progress, in the game's byte layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress([u8; PROGRESS_SIZE]);

impl Default for Progress {
    fn default() -> Self {
        Self([0; PROGRESS_SIZE])
    }
}

impl Progress {
    /// Keeps only bits that are progress, so a block from the network holds nothing else.
    #[must_use]
    pub fn from_bytes(mut bytes: [u8; PROGRESS_SIZE]) -> Self {
        if let Some(flags) = bytes.first_chunk_mut::<4>() {
            let shared = u32::from_be_bytes(*flags) & SHARED_SAVE_FLAGS;
            *flags = shared.to_be_bytes();
        }
        Self(bytes)
    }

    #[must_use]
    pub const fn bytes(&self) -> &[u8; PROGRESS_SIZE] {
        &self.0
    }

    /// The bits of `self` that `known` lacks.
    #[must_use]
    pub fn without(&self, known: &Self) -> Self {
        let mut bytes = self.0;
        for (byte, &other) in bytes.iter_mut().zip(&known.0) {
            *byte &= !other;
        }
        Self(bytes)
    }

    /// Adds every bit of `other`.
    pub fn add(&mut self, other: &Self) {
        for (byte, &other) in self.0.iter_mut().zip(&other.0) {
            *byte |= other;
        }
    }

    /// The first `most` bits of `self`, or all of it if it has no more.
    #[must_use]
    pub fn first(&self, most: u32) -> Self {
        let mut left = most;
        let mut bytes = self.0;
        for byte in &mut bytes {
            while byte.count_ones() > left {
                // Drops the highest bit set.
                *byte &= !(0x80 >> byte.leading_zeros());
            }
            left -= byte.count_ones();
        }
        Self(bytes)
    }

    /// How many bits are set: a star, key, switch or door each.
    #[must_use]
    pub fn count(&self) -> u32 {
        self.0.iter().map(|byte| byte.count_ones()).sum()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|&byte| byte == 0)
    }
}

#[cfg(test)]
mod tests {
    use super::{PROGRESS_SIZE, Progress};
    use proptest::prelude::{Strategy, prop_assert, prop_assert_eq, proptest};

    fn blocks() -> impl Strategy<Value = Progress> {
        // Some bytes empty, as most of a save's are.
        let byte = (0_u8.., 0_u8..3).prop_map(|(byte, kept)| if kept == 0 { byte } else { 0 });
        proptest::collection::vec(byte, PROGRESS_SIZE).prop_map(|bytes| {
            let mut block = [0; PROGRESS_SIZE];
            block.copy_from_slice(&bytes);
            Progress::from_bytes(block)
        })
    }

    proptest! {
        /// What the server does with a report: takes what is new of it, as much as the player's
        /// allowance has room for, and the rest when it is reported again. No bit is made up,
        /// and none is lost.
        #[test]
        fn a_report_taken_in_parts_adds_up_to_it(
            mut known in blocks(), report in blocks(), most in 1_u32..60,
        ) {
            let mut whole = known;
            whole.add(&report);
            while known != whole {
                let new = report.without(&known);
                let taken = new.first(most);
                prop_assert_eq!(taken.count(), most.min(new.count()));
                prop_assert!(taken.without(&new).is_empty());
                let before = known.count();
                known.add(&taken);
                prop_assert_eq!(known.count(), before + taken.count());
            }
            prop_assert!(report.without(&known).is_empty());
        }
    }

    #[test]
    fn only_progress_flags_survive_and_bits_combine() {
        let mut bytes = [0; PROGRESS_SIZE];
        // Wing cap and a lost cap's location; and a star in the first course.
        bytes[..4].copy_from_slice(&0x0001_0002_u32.to_be_bytes());
        bytes[4] = 0b1;
        let mine = Progress::from_bytes(bytes);
        assert_eq!(mine.bytes()[..4], 0x0000_0002_u32.to_be_bytes());
        assert_eq!(mine.count(), 2);

        let mut known = Progress::default();
        known.0[4] = 0b11;
        let new = mine.without(&known);
        assert_eq!(new.count(), 1);
        known.add(&mine);
        assert_eq!(known.count(), 3);
        assert!(mine.without(&known).is_empty());
    }

    #[test]
    fn the_first_bits_are_as_many_as_asked_and_all_from_the_whole() {
        let mut whole = Progress::default();
        whole.0[4] = 0b1011_0110;
        whole.0[9] = 0b1000_0001;

        for most in 0..=8 {
            let first = whole.first(most);
            assert_eq!(first.count(), most.min(7), "{most}");
            assert!(first.without(&whole).is_empty(), "{most}");
        }
        assert_eq!(whole.first(5).0[4], whole.0[4], "the earlier byte first");
    }
}
