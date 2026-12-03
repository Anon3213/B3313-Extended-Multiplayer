//! A ping: a player's place marked for the others in their level, on each one's minimap
//! (those elsewhere the server tells in the chat, with no ping sent). The
//! place is the one the server has from that player's latest state, never one the player
//! names, so nobody can mark a place they are not at.

use crate::PlayerId;
use std::time::Duration;

/// How long a bridge marks a ping for, and so how long the server has a player wait between
/// two: each player's mark is one at a time.
pub const PING_SHOWN: Duration = Duration::from_secs(5);

/// A place in an area, in the game's own units, as the bits of its three floats: so that a
/// ping is equal to itself, as a packet must be, and comes back from the wire exactly as it
/// went. Only a place whose every coordinate is a number is one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position([u32; 3]);

impl Position {
    /// The place at these coordinates, if each is a number.
    #[must_use]
    pub fn new(position: [f32; 3]) -> Option<Self> {
        position
            .iter()
            .all(|along| along.is_finite())
            .then(|| Self(position.map(f32::to_bits)))
    }

    #[must_use]
    pub fn get(self) -> [f32; 3] {
        self.0.map(f32::from_bits)
    }

    /// The place as the wire carries it: each coordinate's bits, big-endian.
    pub(crate) fn bytes(self) -> [u8; 12] {
        let mut bytes = [0; 12];
        for (chunk, along) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(self.0) {
            *chunk = along.to_be_bytes();
        }
        bytes
    }

    /// The place twelve bytes on the wire carry, if each coordinate is a number.
    pub(crate) fn from_bytes(bytes: [u8; 12]) -> Option<Self> {
        let (chunks, _) = bytes.as_chunks::<4>();
        let mut position = [0.0; 3];
        for (along, chunk) in position.iter_mut().zip(chunks) {
            *along = f32::from_be_bytes(*chunk);
        }
        Self::new(position)
    }
}

/// A player's place, marked for the others in their level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ping {
    /// Whose place it is.
    pub from: PlayerId,
    /// Raised by one for each ping in the session: the same ping comes in a few packets, so
    /// that a lost one does not lose it, and a bridge marks it once.
    pub id: u16,
    pub level: i16,
    pub area: u8,
    pub position: Position,
}

#[cfg(test)]
mod tests {
    use super::Position;

    #[test]
    fn a_place_goes_over_the_wire_exactly_and_only_if_it_is_one() {
        let place = Position::new([1.5, -0.0, 32_767.25]);
        assert_eq!(place.map(Position::get), Some([1.5, -0.0, 32_767.25]));
        assert_eq!(
            place.map(Position::bytes).and_then(Position::from_bytes),
            place
        );
        assert_eq!(Position::new([0.0, f32::NAN, 0.0]), None);
        assert_eq!(Position::new([f32::INFINITY, 0.0, 0.0]), None);
        let mut bytes = [0; 12];
        bytes[4..8].copy_from_slice(&f32::NAN.to_be_bytes());
        assert_eq!(Position::from_bytes(bytes), None);
    }
}
