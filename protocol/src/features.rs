//! What a program can do beyond what every program of its protocol version does.
//!
//! Each side lists its features in the sealed handshake: a bridge in its first message
//! (`joining::Opening`), the server in its `Welcome`. A message of a feature then goes only to a
//! peer that listed it (`Packet::feature`), so a later feature reaches only the programs that
//! have it, and adding one needs no new protocol version. A feature unknown to a program is a bit
//! it never asks about. The handshake authenticates both lists, so nobody between the two can
//! take a feature out of them.

/// One thing a program can do, by the bit it is given in `Features`. A bit once given is never
/// given to another feature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    /// Lua mods' data: their tables, messages and who runs them.
    Mods,
    /// The session's game settings (`Packet::Settings`), which a bridge hands to its game.
    Settings,
}

impl Feature {
    const fn bit(self) -> u32 {
        match self {
            Self::Mods => 1,
            Self::Settings => 2,
        }
    }
}

/// A set of features, as one side listed them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Features(u32);

impl Features {
    pub const NONE: Self = Self(0);

    /// What this build of the programs can do. Both programs of one build have the same.
    pub const OURS: Self = Self::NONE.with(Feature::Mods).with(Feature::Settings);

    /// The set with `feature` added.
    #[must_use]
    pub const fn with(self, feature: Feature) -> Self {
        Self(self.0 | feature.bit())
    }

    #[must_use]
    pub const fn has(self, feature: Feature) -> bool {
        self.0 & feature.bit() != 0
    }

    /// What both this set and `other` have: what two programs may use between them.
    #[must_use]
    pub const fn shared(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    #[must_use]
    pub const fn to_bytes(self) -> [u8; 4] {
        self.0.to_be_bytes()
    }

    /// Reads a list as `to_bytes` wrote it, keeping the bits this program does not know, which
    /// only a newer program's features have.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 4]) -> Self {
        Self(u32::from_be_bytes(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::{Feature, Features};

    #[test]
    fn a_feature_is_used_only_where_both_have_it() {
        let mods = Features::NONE.with(Feature::Mods);
        assert!(mods.has(Feature::Mods));
        assert!(!Features::NONE.has(Feature::Mods));
        assert!(!mods.shared(Features::NONE).has(Feature::Mods));
        assert!(mods.shared(mods).has(Feature::Mods));
        // A newer program's bits read back, and are never taken for one this program knows.
        let newer = Features::from_bytes([0x80, 0, 0, 0]);
        assert_eq!(Features::from_bytes(newer.to_bytes()), newer);
        assert!(!newer.has(Feature::Mods));
        assert_eq!(Features::from_bytes(mods.to_bytes()), mods);
    }
}
