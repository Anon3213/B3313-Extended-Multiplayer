//! The recompiled game's mods a server offers to the players who lack them: how many, and how
//! large, and which names a mod may have to be offered.
//!
//! A mod travels as its bundle: the bytes the game hashes it by (each of its files' path, a zero,
//! the file's length in eight bytes high first, and its bytes, the files sorted by path), so the
//! bundle's SHA-256 is the hash games share the mod by. The server never runs one.
//!
//! These messages pass only between a player's program that asked the server's terms before
//! starting its game and the server, over the channel of that asking, which the server keeps
//! while mods are offered. The program asks for the list, then for pieces of each bundle it
//! takes, by hash and offset, a few at a time and again for those that did not come: the server
//! keeps nothing of a transfer.

use crate::{DecodeError, Reader};

/// The most bytes of one mod's bundle.
pub const BUNDLE_MOST: usize = 1 << 20;
/// The most bytes of all the mods a server offers together.
pub const OFFERED_MOST: usize = 4 << 20;
/// The most mods a server offers.
pub const OFFERS_MOST: usize = 32;
/// The most bytes of a mod's id: its folder's name, or its file's without `.lua`.
pub const ID_MOST: usize = 64;
/// The most bytes of the name a mod's header gives, as sm64coopdx's field holds.
pub const NAME_MOST: usize = 63;
/// The most bytes of the description a mod's header gives, as sm64coopdx's field holds.
pub const DESCRIPTION_MOST: usize = 799;
/// The bytes of a bundle one `Piece` carries, but the last of a bundle, which carries the rest.
pub const PIECE_BYTES: usize = 1024;
/// The most pieces one `PieceWanted` asks for.
pub const PIECES_PER_ASK: usize = 16;

const KIND_OFFERS_WANTED: u8 = 48;
const KIND_OFFER: u8 = 49;
const KIND_PIECE_WANTED: u8 = 50;
const KIND_PIECE: u8 = 51;
/// The kinds of the messages of this module, which `Packet` hands to `OfferMessage`.
pub(crate) const KINDS: std::ops::RangeInclusive<u8> = KIND_OFFERS_WANTED..=KIND_PIECE;

/// What a game reads of the mods a server offers, as the link's contract has it
/// (`crate::contract`): the most it takes, and the sizes of a header's fields.
pub(crate) fn contract() -> crate::contract::Part {
    use crate::contract::Number::Size;
    vec![
        ("BUNDLE_MOST", Size(BUNDLE_MOST)),
        ("OFFERS_MOST", Size(OFFERS_MOST)),
        ("NAME_MOST", Size(NAME_MOST)),
        ("DESCRIPTION_MOST", Size(DESCRIPTION_MOST)),
    ]
}

/// A mod offered, as the list tells of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    /// Its id, which `is_fit_id`, as the game knows it.
    pub id: String,
    /// The SHA-256 of its bundle.
    pub hash: [u8; 32],
    /// Its bundle's bytes, at most `BUNDLE_MOST`.
    pub size: u32,
    /// Its header's name, up to `NAME_MOST` bytes, with the game's color marks in it.
    pub name: String,
    /// Its header's description, up to `DESCRIPTION_MOST` bytes, marked as the name.
    pub description: String,
}

/// What a player's program and a server say of the mods offered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OfferMessage {
    /// The program asks for the list: the server answers with an `Offer` for each mod.
    OffersWanted,
    /// A mod offered.
    Offer(Listing),
    /// The program asks for `count` pieces, at most `PIECES_PER_ASK`, of the bundle of this
    /// hash, the first beginning at `offset`, a whole number of `PIECE_BYTES` into it.
    PieceWanted {
        hash: [u8; 32],
        offset: u32,
        count: u8,
    },
    /// That piece.
    Piece {
        hash: [u8; 32],
        offset: u32,
        bytes: Vec<u8>,
    },
}

impl OfferMessage {
    /// Writes the message, its kind first, its texts and bytes cut to what they may hold.
    pub(crate) fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::OffersWanted => out.push(KIND_OFFERS_WANTED),
            Self::Offer(listing) => {
                out.push(KIND_OFFER);
                put_text(out, cut_text(&listing.id, ID_MOST));
                out.extend_from_slice(&listing.hash);
                out.extend_from_slice(&listing.size.to_be_bytes());
                put_text(out, cut_text(&listing.name, NAME_MOST));
                put_text(out, cut_text(&listing.description, DESCRIPTION_MOST));
            }
            Self::PieceWanted {
                hash,
                offset,
                count,
            } => {
                out.push(KIND_PIECE_WANTED);
                out.extend_from_slice(hash);
                out.extend_from_slice(&offset.to_be_bytes());
                out.push(*count);
            }
            Self::Piece {
                hash,
                offset,
                bytes,
            } => {
                out.push(KIND_PIECE);
                out.extend_from_slice(hash);
                out.extend_from_slice(&offset.to_be_bytes());
                put_bytes(out, bytes.get(..PIECE_BYTES).unwrap_or(bytes));
            }
        }
    }

    /// Reads a message of `kind`, one of `KINDS`, after its kind.
    pub(crate) fn decode(kind: u8, reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match kind {
            KIND_OFFERS_WANTED => Self::OffersWanted,
            KIND_OFFER => {
                let id = text(reader, ID_MOST)?;
                if !is_fit_id(&id) {
                    return Err(DecodeError::Malformed);
                }
                let hash = reader.array()?;
                let size = u32::from_be_bytes(reader.array()?);
                if usize::try_from(size).map_or(true, |size| size > BUNDLE_MOST) {
                    return Err(DecodeError::Malformed);
                }
                Self::Offer(Listing {
                    id,
                    hash,
                    size,
                    name: text(reader, NAME_MOST)?,
                    description: text(reader, DESCRIPTION_MOST)?,
                })
            }
            KIND_PIECE_WANTED => {
                let hash = reader.array()?;
                let offset = u32::from_be_bytes(reader.array()?);
                let count = reader.byte()?;
                if count == 0 || usize::from(count) > PIECES_PER_ASK || !is_piece_start(offset) {
                    return Err(DecodeError::Malformed);
                }
                Self::PieceWanted {
                    hash,
                    offset,
                    count,
                }
            }
            KIND_PIECE => {
                let hash = reader.array()?;
                let offset = u32::from_be_bytes(reader.array()?);
                let bytes = long_bytes(reader, PIECE_BYTES)?;
                if !is_piece_start(offset) {
                    return Err(DecodeError::Malformed);
                }
                Self::Piece {
                    hash,
                    offset,
                    bytes,
                }
            }
            _ => return Err(DecodeError::Malformed),
        })
    }
}

/// At most `most` bytes of `text`, cut where a character begins.
fn cut_text(text: &str, most: usize) -> &str {
    let mut end = most.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or_default()
}

/// Two bytes of length, then the bytes, which every caller keeps under 65,536.
fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    let length = u16::try_from(bytes.len()).unwrap_or(0);
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(bytes.get(..usize::from(length)).unwrap_or_default());
}

fn put_text(out: &mut Vec<u8>, text: &str) {
    put_bytes(out, text.as_bytes());
}

/// Whether `offset` is where a piece of a bundle begins: pieces are asked for and sent whole.
#[must_use]
pub fn is_piece_start(offset: u32) -> bool {
    usize::try_from(offset).is_ok_and(|offset| offset % PIECE_BYTES == 0)
}

/// Bytes as `put_bytes` wrote them, at most `most`.
fn long_bytes(reader: &mut Reader<'_>, most: usize) -> Result<Vec<u8>, DecodeError> {
    let length = usize::from(u16::from_be_bytes(reader.array()?));
    if length > most {
        return Err(DecodeError::Malformed);
    }
    Ok(reader.bytes(length)?.to_vec())
}

/// UTF-8 text as `put_text` wrote it, at most `most` bytes.
fn text(reader: &mut Reader<'_>, most: usize) -> Result<String, DecodeError> {
    String::from_utf8(long_bytes(reader, most)?).map_err(|_| DecodeError::Malformed)
}

/// Whether `id` may be a mod's that is offered: one to sixty-four bytes, none of them a control
/// character or one Windows keeps out of a file's name, not beginning or ending with a space or
/// a dot, and not a name Windows gives a device. The game keeps an offered mod's saved values
/// in a file named by it, so it must name a file, and that one alone, wherever it is read.
#[must_use]
pub fn is_fit_id(id: &str) -> bool {
    const KEPT_OUT: &[char] = &['/', '\\', ':', '*', '?', '"', '<', '>', '|'];
    const DEVICES: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];
    let ends_fit = |end: Option<char>| end.is_some_and(|end| end != ' ' && end != '.');
    // A device's name is one even with an extension after it, as `nul.txt`.
    let stem = id
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let numbered_device = ["COM", "LPT"].iter().any(|device| {
        stem.strip_prefix(device).is_some_and(|digit| {
            digit.len() == 1 && digit.bytes().all(|byte| byte.is_ascii_digit())
        })
    });
    id.len() <= ID_MOST
        && ends_fit(id.chars().next())
        && ends_fit(id.chars().next_back())
        && !id.chars().any(|c| c.is_control() || KEPT_OUT.contains(&c))
        && !DEVICES.contains(&stem.as_str())
        && !numbered_device
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{
        BUNDLE_MOST, DESCRIPTION_MOST, ID_MOST, Listing, NAME_MOST, OfferMessage, PIECE_BYTES,
        PIECES_PER_ASK, is_fit_id,
    };
    use crate::{DecodeError, Packet};

    /// One of each message, at the most each may hold.
    pub(crate) fn every_offer_message() -> Vec<OfferMessage> {
        let listing = Listing {
            id: "x".repeat(ID_MOST),
            hash: [7; 32],
            size: u32::try_from(BUNDLE_MOST).unwrap_or(u32::MAX),
            name: "n".repeat(NAME_MOST),
            description: "\u{e9}".repeat(DESCRIPTION_MOST / 2),
        };
        vec![
            OfferMessage::OffersWanted,
            OfferMessage::Offer(listing),
            OfferMessage::PieceWanted {
                hash: [1; 32],
                offset: 3 * 1024,
                count: 16,
            },
            OfferMessage::Piece {
                hash: [2; 32],
                offset: 4095 * 1024,
                bytes: vec![9; PIECE_BYTES],
            },
        ]
    }

    #[test]
    fn each_message_fits_a_datagram_and_what_it_may_not_hold_is_refused() {
        for message in every_offer_message() {
            let bundles = crate::bundle(&[Packet::Offers(message)]);
            assert_eq!(bundles.len(), 1);
            assert!(
                bundles
                    .iter()
                    .all(|bundle| bundle.len() <= crate::MAX_BUNDLE_SIZE)
            );
        }
        let unfit = OfferMessage::Offer(Listing {
            id: "..".to_owned(),
            hash: [0; 32],
            size: 1,
            name: String::new(),
            description: String::new(),
        });
        let too_large = OfferMessage::Offer(Listing {
            id: "fine".to_owned(),
            hash: [0; 32],
            size: u32::try_from(BUNDLE_MOST + 1).unwrap_or(u32::MAX),
            name: String::new(),
            description: String::new(),
        });
        let too_many = OfferMessage::PieceWanted {
            hash: [0; 32],
            offset: 0,
            count: u8::try_from(PIECES_PER_ASK + 1).unwrap_or(u8::MAX),
        };
        let none = OfferMessage::PieceWanted {
            hash: [0; 32],
            offset: 0,
            count: 0,
        };
        let unaligned = OfferMessage::PieceWanted {
            hash: [0; 32],
            offset: 1,
            count: 1,
        };
        for refused in [unfit, too_large, too_many, none, unaligned] {
            let encoded = Packet::Offers(refused.clone()).encode();
            assert_eq!(
                Packet::decode(&encoded),
                Err(DecodeError::Malformed),
                "{refused:?}"
            );
        }
    }

    #[test]
    fn a_mod_id_must_name_one_file_and_that_alone() {
        for fit in [
            "hide-and-seek",
            "[CS] Luigi",
            "Day Night Cycle",
            "café",
            "a.b",
            "COM10",
        ] {
            assert!(is_fit_id(fit), "{fit}");
        }
        let longest = "x".repeat(ID_MOST);
        assert!(is_fit_id(&longest));
        let unfit = [
            "",
            ".",
            "..",
            "../x",
            "a/b",
            "a\\b",
            "c:x",
            " lead",
            "trail ",
            "trail.",
            ".hidden",
            "nul",
            "NUL.txt",
            "con",
            "com1",
            "Lpt9.lua",
            "tab\there",
            "what?",
        ];
        for id in unfit {
            assert!(!is_fit_id(id), "{id:?}");
        }
        assert!(!is_fit_id(&"x".repeat(ID_MOST + 1)));
    }
}
