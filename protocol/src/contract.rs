//! The numbers a linked game's own code must agree with this crate on: what it reads and
//! writes of the mods' messages and the offers of a server's mods. Each part of the contract
//! is listed by the crate that keeps it, under the name it has there, and `b3313-bridge`
//! writes them all into the link's C++ header (`bridge/link/b3313_link.h`), which the
//! recompiled game includes in place of copies of its own.

/// One number of the contract, with the C++ type the header gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Number {
    /// A byte on the wire: a kind, a tag, a version.
    Byte(u8),
    /// A size or a count.
    Size(usize),
    /// A word of the game's memory: an address, an offset in it, a mark.
    Word(u32),
    /// A name, as of an environment variable.
    Text(&'static str),
}

/// A part of the contract: each number under the name its crate gives it.
pub type Part = Vec<(&'static str, Number)>;

/// This crate's part: the mods' messages, the values they carry, and the offers' limits.
#[must_use]
pub fn part() -> Part {
    let mut part = crate::mods::contract();
    part.extend(crate::offers::contract());
    part.push(("MAX_PLAYERS", Number::Byte(crate::MAX_PLAYERS)));
    part.push(("ROLE_MOST", Number::Byte(crate::Role::Host.code())));
    part
}
