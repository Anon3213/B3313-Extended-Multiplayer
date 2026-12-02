//! Stars as a player's bridge reports them (`Packet::Stars`): one its Mario collected, and the
//! star objects its game placed in an area it loaded. The server keeps them (`server/src/
//! stars.rs`), as the stars a race may be for, and judges a race's win by them.
//!
//! The server knows a star only as a bridge tells it: its level and area, its behavior
//! parameters, which tell an area's stars apart, and where it was. B3313 numbers its stars its
//! own way, so no table of them is kept anywhere.

use crate::ping::Position;

/// The most stars one packet reports; any more go in the next.
pub const MAX_STARS_PER_PACKET: usize = 8;

/// How a bridge came to know of a star.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sighting {
    /// Its player's Mario collected it, whether or not their save had it already.
    Collected,
    /// Its game placed it in an area as the area loaded.
    Seen,
}

impl Sighting {
    /// The sighting's code on the wire.
    pub(crate) const fn code(self) -> u8 {
        match self {
            Self::Collected => 1,
            Self::Seen => 2,
        }
    }

    pub(crate) const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Collected),
            2 => Some(Self::Seen),
            _ => None,
        }
    }
}

/// A star, as the game had it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Star {
    pub level: i16,
    pub area: u8,
    /// Its behavior parameters (`oBehParams`), the same in every player's game, as the session
    /// makes every game's levels alike.
    pub parameters: u32,
    /// Where the star object was: as Mario touched it, or as the area loaded.
    pub position: Position,
}

/// A star one bridge reports, under a number of its stream (`Stream::Stars`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StarNews {
    pub id: u16,
    pub sighting: Sighting,
    pub star: Star,
}

/// The bytes one report takes on the wire: its number, the sighting, the level, the area, the
/// parameters and the place.
pub(crate) const STAR_NEWS_SIZE: usize = 2 + 1 + 2 + 1 + 4 + 12;

/// Writes one report, as `Reader::stars` reads it back.
pub(crate) fn encode(out: &mut Vec<u8>, news: &StarNews) {
    let star = &news.star;
    out.extend_from_slice(&news.id.to_be_bytes());
    out.push(news.sighting.code());
    out.extend_from_slice(&star.level.to_be_bytes());
    out.push(star.area);
    out.extend_from_slice(&star.parameters.to_be_bytes());
    out.extend_from_slice(&star.position.bytes());
}

/// The report the wire's fields say, if they say one: a sighting there is, and a place.
pub(crate) fn decode(bytes: [u8; STAR_NEWS_SIZE]) -> Option<StarNews> {
    let [
        id_high,
        id_low,
        sighting,
        level_high,
        level_low,
        area,
        rest @ ..,
    ] = bytes;
    let (parameters, place) = rest.split_first_chunk::<4>()?;
    let place: [u8; 12] = place.try_into().ok()?;
    Some(StarNews {
        id: u16::from_be_bytes([id_high, id_low]),
        sighting: Sighting::from_code(sighting)?,
        star: Star {
            level: i16::from_be_bytes([level_high, level_low]),
            area,
            parameters: u32::from_be_bytes(*parameters),
            position: Position::from_bytes(place)?,
        },
    })
}
