//! The Lua mods a server offers to players who lack them (`b3313_server::offered`), for the
//! recompiled game: which of them this player takes, fetched before the game starts over the
//! channel of the asking (`OfferLink`) into a cache named by each mod's hash, and named to the
//! game, which reads each bundle itself, checks its hash and runs it from memory.
//!
//! A mod is its bundle, the bytes the game hashes it by, so a copy taken is the same mod to the
//! sharing as the server owner's: `server-mods/<hash>.mod` is never unpacked, and is never
//! another mod than its name says, as it is written only once its hash is checked.

use crate::client::OfferLink;
use b3313_protocol::OfferMessage;
use b3313_protocol::offers::{Listing, OFFERS_MOST, PIECE_BYTES, PIECES_PER_ASK};
use b3313_server::offered;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// The cache of mods taken, in the panel's folder.
pub const CACHE: &str = "server-mods";
/// What the recompiled game is told: the cache, and the mods it is to run from it, each as its
/// hash in hex, `:`, its id, the mods parted by `|` (neither is in an id: `is_fit_id`).
pub const FOLDER_VARIABLE: &str = "B3313_SESSION_MODS";
pub const LIST_VARIABLE: &str = "B3313_SESSION_MOD_LIST";

/// How long an answer is waited for before the same is asked again: a datagram may be lost, or
/// the server may have held a piece back for what it sends a second.
const ASK_AGAIN: Duration = Duration::from_millis(500);
/// How long the server may say nothing before it is taken to have let go of the asking.
const UNANSWERED: Duration = Duration::from_secs(5);
/// How many runs of pieces are asked for at once: 64 KB on the way.
const RUNS_IN_FLIGHT: usize = 4;
/// How long a look for the server's answers waits at a time.
const LOOK: Duration = Duration::from_millis(20);

/// What the player does with the mods a server offers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Taking {
    /// Takes them all.
    Take,
    /// Chooses which, each mod once: a mod chosen or turned down before is not asked again.
    #[default]
    Ask,
    /// Takes none, and is not asked.
    Never,
}

impl Taking {
    pub const ALL: [Self; 3] = [Self::Take, Self::Ask, Self::Never];

    /// The word the settings and the command line give it by.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Take => "take",
            Self::Ask => "ask",
            Self::Never => "never",
        }
    }

    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|taking| taking.word() == word)
    }
}

/// Whether the player has a mod of the id a listing has, in their own game's folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mine {
    /// None switched on.
    None,
    /// The same mod, switched on: nothing to take.
    Same,
    /// Another version, or one that could not be compared: the server's runs in its place.
    Other,
}

/// A mod the server offers, and whether the player has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfferedMod {
    pub listing: Listing,
    pub mine: Mine,
}

/// What the player chose of mods offered before, by hash: taken (true) or turned down.
pub type Choices = BTreeMap<[u8; 32], bool>;

/// Of the mods offered, those the player takes as their settings say, or those they are to be
/// asked about: some not chosen before.
#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Taken(Vec<Listing>),
    Asking(Vec<OfferedMod>),
}

/// What becomes of `offered` by the player's `taking` and their `choices` before.
#[must_use]
pub fn decide(offered: Vec<OfferedMod>, taking: Taking, choices: &Choices) -> Decision {
    let wanted = offered.into_iter().filter(|offer| offer.mine != Mine::Same);
    let candidates: Vec<OfferedMod> = match taking {
        Taking::Never => return Decision::Taken(Vec::new()),
        Taking::Take => {
            return Decision::Taken(wanted.map(|offer| offer.listing).collect());
        }
        Taking::Ask => wanted.collect(),
    };
    if candidates
        .iter()
        .all(|offer| choices.contains_key(&offer.listing.hash))
    {
        let taken = candidates
            .into_iter()
            .filter(|offer| choices.get(&offer.listing.hash) == Some(&true));
        Decision::Taken(taken.map(|offer| offer.listing).collect())
    } else {
        Decision::Asking(candidates)
    }
}

/// The mods the server offers, `count` of them as its terms said, asked for over `link`.
///
/// Those listed when the server goes quiet before listing them all are all there are: it may
/// have stopped offering one since its terms were told.
///
/// # Errors
/// Fails if the socket does, as `Interrupted` if `go_on` says to stop, or as `TimedOut` if
/// the server lists none.
pub fn list(
    link: &mut OfferLink,
    count: u8,
    go_on: &mut dyn FnMut() -> bool,
) -> io::Result<Vec<Listing>> {
    let count = usize::from(count).min(OFFERS_MOST);
    let mut heard = Instant::now();
    let mut asked: Option<Instant> = None;
    let mut listings: Vec<Listing> = Vec::new();
    while listings.len() < count {
        if !go_on() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let now = Instant::now();
        if now.saturating_duration_since(heard) > UNANSWERED {
            if !listings.is_empty() {
                break;
            }
            let said = "the server did not list the mods it offers";
            return Err(io::Error::new(io::ErrorKind::TimedOut, said));
        }
        if asked.is_none_or(|asked| now.saturating_duration_since(asked) >= ASK_AGAIN) {
            link.send(&[OfferMessage::OffersWanted])?;
            asked = Some(now);
        }
        for told in link.receive(now + LOOK)? {
            if let OfferMessage::Offer(listing) = told
                && !listings
                    .iter()
                    .any(|known| known.hash == listing.hash || known.id == listing.id)
            {
                listings.push(listing);
                heard = Instant::now();
            }
        }
    }
    Ok(listings)
}

/// `listings` with whether the player has each, by the mods switched on in `own`, their game's
/// folder of them, read as a server reads the mods it offers.
#[must_use]
pub fn compare(listings: Vec<Listing>, own: &Path) -> Vec<OfferedMod> {
    let own = offered::read(own).ok();
    listings
        .into_iter()
        .map(|listing| {
            let mine = own.as_ref().map_or(Mine::None, |own| {
                if let Some(mod_) = own.mods.iter().find(|mod_| mod_.id == listing.id) {
                    if mod_.hash == listing.hash {
                        Mine::Same
                    } else {
                        Mine::Other
                    }
                } else if own.passed_over.iter().any(|(id, _)| *id == listing.id) {
                    Mine::Other
                } else {
                    Mine::None
                }
            });
            OfferedMod { listing, mine }
        })
        .collect()
}

/// Where the cache in `cache` keeps the mod of `hash`.
#[must_use]
pub fn cached_at(cache: &Path, hash: &[u8; 32]) -> PathBuf {
    cache.join(format!("{}.mod", hex(hash)))
}

/// Whether the cache in `cache` has the mod of `hash`, whole and unchanged.
#[must_use]
pub fn is_cached(cache: &Path, hash: &[u8; 32]) -> bool {
    fs::read(cached_at(cache, hash)).is_ok_and(|bytes| Sha256::digest(&bytes).as_slice() == hash)
}

/// Fetches the mod `listing` tells of over `link` into the cache in `cache`, telling
/// `progress` of each piece's bytes as it arrives.
///
/// # Errors
/// Fails if the socket or the cache does, as `Interrupted` if `go_on` says to stop, as
/// `TimedOut` if the server stops answering (it lets go of an asking unheard for a minute,
/// and is then asked anew), and as `InvalidData` if what it sent is not the mod it listed.
pub fn fetch(
    link: &mut OfferLink,
    listing: &Listing,
    cache: &Path,
    go_on: &mut dyn FnMut() -> bool,
    progress: &mut dyn FnMut(usize),
) -> io::Result<()> {
    let mut download = Download::of(listing);
    let mut heard = Instant::now();
    while !download.is_whole() {
        if !go_on() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let now = Instant::now();
        if now.saturating_duration_since(heard) > UNANSWERED {
            let said = "the server stopped sending its mod";
            return Err(io::Error::new(io::ErrorKind::TimedOut, said));
        }
        link.send(&download.wanted(now))?;
        for told in link.receive(now + LOOK)? {
            if let OfferMessage::Piece {
                hash,
                offset,
                bytes,
            } = told
                && hash == listing.hash
                && download.take(offset, &bytes)
            {
                heard = Instant::now();
                progress(bytes.len());
            }
        }
    }
    let bytes = download.bytes;
    if Sha256::digest(&bytes).as_slice() != listing.hash {
        let said = format!("the server sent {} as other than it listed it", listing.id);
        return Err(io::Error::new(io::ErrorKind::InvalidData, said));
    }
    fs::create_dir_all(cache)?;
    let place = cached_at(cache, &listing.hash);
    // A part file of this fetch's own, as another program, or another thread, may be fetching
    // the same mod into the same cache.
    let fetch = FETCHES.fetch_add(1, Ordering::Relaxed);
    let part = place.with_extension(format!("{}-{fetch}.part", std::process::id()));
    let written = fs::write(&part, &bytes).and_then(|()| fs::rename(&part, &place));
    if written.is_err() {
        let _ = fs::remove_file(&part);
    }
    written
}

/// The fetches this program began, which name each its own part file.
static FETCHES: AtomicU64 = AtomicU64::new(0);

/// A mod being fetched: what has arrived of it, and when each run of pieces was asked for.
struct Download {
    hash: [u8; 32],
    bytes: Vec<u8>,
    have: Vec<bool>,
    asked: Vec<Option<Instant>>,
}

impl Download {
    fn of(listing: &Listing) -> Self {
        let size = usize::try_from(listing.size).unwrap_or(usize::MAX);
        // An empty mod is one empty piece.
        let pieces = size.div_ceil(PIECE_BYTES).max(1);
        Self {
            hash: listing.hash,
            bytes: vec![0; size],
            have: vec![false; pieces],
            asked: vec![None; pieces.div_ceil(PIECES_PER_ASK)],
        }
    }

    fn is_whole(&self) -> bool {
        self.have.iter().all(|&have| have)
    }

    /// The runs of pieces to ask for at `now`: those not asked for, or asked for too long ago,
    /// with pieces still missing, as many as may be on the way.
    fn wanted(&mut self, now: Instant) -> Vec<OfferMessage> {
        let waiting = |asked: &Option<Instant>| {
            asked.is_some_and(|asked| now.saturating_duration_since(asked) < ASK_AGAIN)
        };
        let mut on_the_way = self.asked.iter().filter(|asked| waiting(asked)).count();
        let mut wanted = Vec::new();
        let runs = self.have.chunks(PIECES_PER_ASK).zip(self.asked.iter_mut());
        for (run, (have, asked)) in runs.enumerate() {
            if on_the_way >= RUNS_IN_FLIGHT {
                break;
            }
            if waiting(asked) {
                continue;
            }
            let (Some(first), Some(last)) = (
                have.iter().position(|&have| !have),
                have.iter().rposition(|&have| !have),
            ) else {
                continue;
            };
            let start = run * PIECES_PER_ASK + first;
            let (Ok(offset), Ok(count)) = (
                u32::try_from(start * PIECE_BYTES),
                u8::try_from(last - first + 1),
            ) else {
                continue;
            };
            wanted.push(OfferMessage::PieceWanted {
                hash: self.hash,
                offset,
                count,
            });
            *asked = Some(now);
            on_the_way += 1;
        }
        wanted
    }

    /// Takes a piece the server sent, if it is one still missing and of the length that piece
    /// has; says whether it took it.
    fn take(&mut self, offset: u32, piece: &[u8]) -> bool {
        let Ok(start) = usize::try_from(offset) else {
            return false;
        };
        let index = start / PIECE_BYTES;
        let length = self.bytes.len().saturating_sub(start).min(PIECE_BYTES);
        let fits = start % PIECE_BYTES == 0 && piece.len() == length;
        let Some(have) = self.have.get_mut(index).filter(|have| fits && !**have) else {
            return false;
        };
        let Some(place) = self.bytes.get_mut(start..start + length) else {
            return false;
        };
        place.copy_from_slice(piece);
        *have = true;
        // A run whole is no longer on the way, and the next may be asked for at once.
        let run = index / PIECES_PER_ASK;
        let run_pieces = self.have.chunks(PIECES_PER_ASK).nth(run);
        if run_pieces.is_some_and(|pieces| pieces.iter().all(|&have| have))
            && let Some(asked) = self.asked.get_mut(run)
        {
            *asked = None;
        }
        true
    }
}

/// What the recompiled game is told of the mods `taken` from the cache in `cache`: nothing if
/// none were.
#[must_use]
pub fn environment(cache: &Path, taken: &[Listing]) -> Vec<(&'static str, String)> {
    if taken.is_empty() {
        return Vec::new();
    }
    let list: Vec<String> = taken
        .iter()
        .map(|listing| format!("{}:{}", hex(&listing.hash), listing.id))
        .collect();
    vec![
        (FOLDER_VARIABLE, cache.display().to_string()),
        (LIST_VARIABLE, list.join("|")),
    ]
}

/// A hash in lowercase hex, as the cache names files by it and the settings keep it.
#[must_use]
pub fn hex(hash: &[u8; 32]) -> String {
    hash.iter()
        .flat_map(|byte| [byte >> 4, byte & 0xF])
        .filter_map(|digit| char::from_digit(u32::from(digit), 16))
        .collect()
}

/// A hash `hex` wrote, if `text` is one.
#[must_use]
pub fn from_hex(text: &str) -> Option<[u8; 32]> {
    let digits: Option<Vec<u8>> = text
        .chars()
        .map(|digit| {
            digit
                .to_digit(16)
                .and_then(|digit| u8::try_from(digit).ok())
        })
        .collect();
    let bytes: Vec<u8> = digits?
        .chunks(2)
        .map(|pair| match pair {
            [high, low] => Some(high << 4 | low),
            _ => None,
        })
        .collect::<Option<_>>()?;
    bytes.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::{Choices, Decision, Download, Mine, OfferedMod, Taking, decide, from_hex, hex};
    use b3313_protocol::OfferMessage;
    use b3313_protocol::offers::{Listing, PIECE_BYTES};
    use std::time::{Duration, Instant};

    fn listing(id: &str, hash: u8, size: usize) -> Listing {
        Listing {
            id: id.to_owned(),
            hash: [hash; 32],
            size: u32::try_from(size).unwrap_or(u32::MAX),
            name: String::new(),
            description: String::new(),
        }
    }

    fn offered(id: &str, hash: u8, mine: Mine) -> OfferedMod {
        OfferedMod {
            listing: listing(id, hash, 1),
            mine,
        }
    }

    #[test]
    fn a_player_takes_all_none_or_is_asked_of_what_they_have_not_chosen() {
        let offers = || {
            vec![
                offered("tag", 1, Mine::None),
                offered("hud", 2, Mine::Other),
                offered("same", 3, Mine::Same),
            ]
        };
        let ids = |decision: Decision| match decision {
            Decision::Taken(taken) => taken.into_iter().map(|listing| listing.id).collect(),
            Decision::Asking(_) => vec!["asking".to_owned()],
        };
        let none = Choices::new();
        assert_eq!(ids(decide(offers(), Taking::Take, &none)), ["tag", "hud"]);
        assert_eq!(
            ids(decide(offers(), Taking::Never, &none)),
            Vec::<String>::new()
        );
        // The same mod as the player's own is never asked about: theirs runs.
        let asked = decide(offers(), Taking::Ask, &none);
        assert_eq!(
            asked,
            Decision::Asking(vec![offers().remove(0), offers().remove(1)])
        );
        let mut chosen = Choices::from([([1; 32], true)]);
        assert_eq!(ids(decide(offers(), Taking::Ask, &chosen)), ["asking"]);
        chosen.insert([2; 32], false);
        assert_eq!(ids(decide(offers(), Taking::Ask, &chosen)), ["tag"]);
    }

    #[test]
    fn a_download_asks_for_what_is_missing_again_and_takes_each_piece_once() {
        let size = PIECE_BYTES * 40 + 5;
        let mut download = Download::of(&listing("big", 9, size));
        let now = Instant::now();
        let offsets = |wanted: Vec<OfferMessage>| -> Vec<(u32, u8)> {
            wanted
                .into_iter()
                .filter_map(|message| match message {
                    OfferMessage::PieceWanted { offset, count, .. } => Some((offset, count)),
                    _ => None,
                })
                .collect()
        };
        let piece = u32::try_from(PIECE_BYTES).unwrap_or(u32::MAX);
        // 41 pieces: runs of 16, 16 and 9, all asked for at once.
        assert_eq!(
            offsets(download.wanted(now)),
            [(0, 16), (16 * piece, 16), (32 * piece, 9)]
        );
        assert_eq!(offsets(download.wanted(now)), [], "all are on the way");
        // The first run whole but its second piece, and the last piece, short, arrive.
        for index in (0..16).filter(|&index| index != 1) {
            assert!(download.take(index * piece, &[7; PIECE_BYTES]));
        }
        assert!(!download.take(0, &[7; PIECE_BYTES]), "once");
        assert!(
            !download.take(1, &[7; PIECE_BYTES]),
            "from where a piece begins"
        );
        assert!(
            !download.take(40 * piece, &[7; PIECE_BYTES]),
            "of its length"
        );
        assert!(download.take(40 * piece, &[7; 5]));
        assert!(!download.take(41 * piece, &[]), "of the mod's pieces");
        // Asked for too long ago, what is missing of each run is asked for again.
        let later = now + Duration::from_secs(1);
        assert_eq!(
            offsets(download.wanted(later)),
            [(piece, 1), (16 * piece, 16), (32 * piece, 8)]
        );
        assert!(!download.is_whole());
    }

    #[test]
    fn an_empty_mod_is_one_empty_piece() {
        let mut download = Download::of(&listing("empty", 1, 0));
        assert_eq!(download.wanted(Instant::now()).len(), 1);
        assert!(download.take(0, &[]));
        assert!(download.is_whole());
    }

    #[test]
    fn a_hash_reads_back_from_its_hex() {
        let hash: [u8; 32] = std::array::from_fn(|index| u8::try_from(index * 7).unwrap_or(0));
        assert_eq!(from_hex(&hex(&hash)), Some(hash));
        assert_eq!(hex(&[0xAB; 32]).get(..4), Some("abab"));
        assert_eq!(from_hex("ab"), None);
        assert_eq!(from_hex(&"g".repeat(64)), None);
    }
}
