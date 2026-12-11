//! The mods a server offers to players who lack them (`b3313_protocol::offers`): read from the
//! folder its owner names, as the recompiled game finds mods in its own `lua-mods`, so a panel
//! host who names that folder offers the mods they switched on in their game.
//!
//! Only Lua is offered: a mod is passed over if any file the game counts as the mod's is of
//! another kind, as those are read by the game's C++, which was never made to take a stranger's
//! bytes. Each offered mod is kept whole in memory as its bundle, whose SHA-256 is its hash.

use b3313_protocol::offers::{
    BUNDLE_MOST, DESCRIPTION_MOST, Listing, NAME_MOST, OFFERED_MOST, OFFERS_MOST, PIECE_BYTES,
    is_fit_id,
};
use b3313_protocol::{OfferMessage, Packet};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// A mod offered: its id, its header's name and description, and its bundle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub id: String,
    pub hash: [u8; 32],
    pub name: String,
    pub description: String,
    pub bundle: Vec<u8>,
}

impl Offer {
    /// The mod as the list tells of it.
    #[must_use]
    pub fn listing(&self) -> Listing {
        Listing {
            id: self.id.clone(),
            hash: self.hash,
            size: u32::try_from(self.bundle.len()).unwrap_or(u32::MAX),
            name: self.name.clone(),
            description: self.description.clone(),
        }
    }
}

/// Why a mod in the folder is not offered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PassedOver {
    /// Its id could not name a file wherever the game reads it (`is_fit_id`).
    UnfitId,
    /// A file the game counts as the mod's is not Lua: this one, by its path in the mod.
    NotLua(String),
    /// A file's path in the mod is not UTF-8, as the game's paths are.
    UnreadableName,
    /// A file could not be read.
    Unreadable(String),
    /// Its bundle holds more than `BUNDLE_MOST` bytes: this many.
    TooLarge(usize),
    /// The mods offered before it, by name, hold `OFFERED_MOST` bytes or `OFFERS_MOST` mods.
    NoRoom,
}

impl fmt::Display for PassedOver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnfitId => write!(
                f,
                "its name cannot be offered: it is too long, or has a character or form \
                 Windows keeps out of a file's name"
            ),
            Self::NotLua(file) => write!(f, "{file} is not Lua, and only Lua mods are offered"),
            Self::UnreadableName => write!(f, "a file's name in it is not UTF-8"),
            Self::Unreadable(why) => write!(f, "it could not be read: {why}"),
            Self::TooLarge(bytes) => write!(
                f,
                "it holds {} KB, and an offered mod {} KB at most",
                bytes.div_ceil(1024),
                BUNDLE_MOST / 1024
            ),
            Self::NoRoom => write!(
                f,
                "the mods offered before it fill what may be offered: {OFFERS_MOST} mods, or {} \
                 MB, at most",
                OFFERED_MOST >> 20
            ),
        }
    }
}

/// The mods a server offers, and those of its folder it does not, by id, with why.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Offered {
    pub mods: Vec<Offer>,
    pub passed_over: Vec<(String, PassedOver)>,
}

impl Offered {
    /// The offered mod of this hash.
    #[must_use]
    pub fn by_hash(&self, hash: &[u8; 32]) -> Option<&Offer> {
        self.mods.iter().find(|offer| &offer.hash == hash)
    }

    /// The bytes of all the mods offered.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.mods.iter().map(|offer| offer.bundle.len()).sum()
    }

    /// The answer to what a player's program asked of the mods offered: the list, or the
    /// pieces asked for, as many as `allow` lets go by their bytes, the rest to be asked for
    /// again. What only the server sends is answered with nothing.
    pub fn answer(
        &self,
        asked: &OfferMessage,
        mut allow: impl FnMut(usize) -> bool,
    ) -> Vec<Packet> {
        match asked {
            OfferMessage::OffersWanted => {
                let listings: Vec<Packet> = self
                    .mods
                    .iter()
                    .map(|offer| Packet::Offers(OfferMessage::Offer(offer.listing())))
                    .collect();
                // The list is up to some 30 KB, and is charged as the pieces are: whole, or
                // nothing sent and the program asks again.
                let bytes = listings.iter().map(|listing| listing.encode().len()).sum();
                if allow(bytes) { listings } else { Vec::new() }
            }
            OfferMessage::PieceWanted {
                hash,
                offset,
                count,
            } => {
                let Some(offer) = self.by_hash(hash) else {
                    return Vec::new();
                };
                let mut pieces = Vec::new();
                let mut start = usize::try_from(*offset).unwrap_or(usize::MAX);
                for _ in 0..*count {
                    // An empty bundle is one empty piece; past the end there are none.
                    let Some(rest) = offer.bundle.get(start..) else {
                        break;
                    };
                    if rest.is_empty() && start > 0 {
                        break;
                    }
                    let bytes = rest.get(..PIECE_BYTES).unwrap_or(rest);
                    if !allow(bytes.len()) {
                        break;
                    }
                    pieces.push(Packet::Offers(OfferMessage::Piece {
                        hash: *hash,
                        offset: u32::try_from(start).unwrap_or(u32::MAX),
                        bytes: bytes.to_vec(),
                    }));
                    start += PIECE_BYTES;
                    if start >= offer.bundle.len() {
                        break;
                    }
                }
                pieces
            }
            OfferMessage::Offer(_) | OfferMessage::Piece { .. } => Vec::new(),
        }
    }

    /// What the server's owner is told of what is offered.
    #[must_use]
    pub fn news(&self) -> OfferNews {
        OfferNews {
            offered: self.mods.iter().map(|offer| offer.id.clone()).collect(),
            bytes: self.bytes(),
            passed_over: self.passed_over.clone(),
        }
    }
}

/// What the server's owner is told as the server starts with mods to offer: the ids offered,
/// their bytes together, and those of the folder passed over, with why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfferNews {
    pub offered: Vec<String>,
    pub bytes: usize,
    pub passed_over: Vec<(String, PassedOver)>,
}

impl fmt::Display for OfferNews {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.offered.len() {
            0 => write!(f, "No mod is offered to players")?,
            count => write!(
                f,
                "Offering {count} mod{} to players who lack them ({} KB): {}",
                if count == 1 { "" } else { "s" },
                self.bytes.div_ceil(1024),
                self.offered.join(", ")
            )?,
        }
        for (id, why) in &self.passed_over {
            write!(f, "; {id} is not offered: {why}")?;
        }
        write!(f, ".")
    }
}

/// The kinds of file the game counts as a mod's beside its Lua (sm64coopdx's `mod_load_files`):
/// those in one folder of the mod's, and Lua's compiled form anywhere in it.
const COUNTED: [(&str, &[&str]); 5] = [
    ("actors", &["bin", "col"]),
    ("data", &["bhv"]),
    ("textures", &["tex"]),
    ("levels", &["lvl"]),
    ("sound", &["m64", "mp3", "aiff", "ogg"]),
];

/// Reads the mods of `folder` the game would run, as offered: at most `OFFERS_MOST`, of
/// `OFFERED_MOST` bytes together, the first by their names in the folder.
///
/// # Errors
/// Fails if the folder cannot be read.
pub fn read(folder: &Path) -> io::Result<Offered> {
    let disabled = read_disabled(folder)?;
    let mut offered = Offered::default();
    let mut entries: Vec<PathBuf> = fs::read_dir(folder)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    entries.sort();
    let mut room = OFFERED_MOST;
    for path in entries {
        let Some(found) = Found::at(&path) else {
            continue;
        };
        if disabled.contains(&found.id) {
            continue;
        }
        let id = found.id.clone();
        match found.offer() {
            Ok(offer) if offered.mods.len() < OFFERS_MOST && offer.bundle.len() <= room => {
                room -= offer.bundle.len();
                offered.mods.push(offer);
            }
            Ok(_) => offered.passed_over.push((id, PassedOver::NoRoom)),
            Err(why) => offered.passed_over.push((id, why)),
        }
    }
    Ok(offered)
}

/// The ids the game's `disabled.txt` in `folder` names, one a line; none if there is no such
/// file.
///
/// # Errors
/// Fails if the file is there and cannot be read as UTF-8 text: what it switches off would
/// otherwise be offered.
fn read_disabled(folder: &Path) -> io::Result<BTreeSet<String>> {
    let text = match fs::read_to_string(folder.join("disabled.txt")) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            let said = format!("disabled.txt: {error}");
            return Err(io::Error::new(error.kind(), said));
        }
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    Ok(text
        .lines()
        .map(|line| line.trim_matches([' ', '\t', '\r']))
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect())
}

/// A mod as the game finds it: a folder with `main.lua`, by the folder's name, or a `.lua` file,
/// by its name without `.lua`.
struct Found {
    id: String,
    path: PathBuf,
    is_folder: bool,
}

impl Found {
    fn at(path: &Path) -> Option<Self> {
        let is_folder = path.is_dir();
        let id = if is_folder {
            if !path.join("main.lua").is_file() {
                return None;
            }
            path.file_name()?
        } else {
            if path.extension().is_none_or(|extension| extension != "lua") || !path.is_file() {
                return None;
            }
            path.file_stem()?
        };
        Some(Self {
            id: id.to_string_lossy().into_owned(),
            path: path.to_owned(),
            is_folder,
        })
    }

    /// The mod as offered, or why it is not.
    fn offer(&self) -> Result<Offer, PassedOver> {
        if !is_fit_id(&self.id) {
            return Err(PassedOver::UnfitId);
        }
        let (files, main) = if self.is_folder {
            (self.lua_files()?, self.path.join("main.lua"))
        } else {
            let name = self
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or(PassedOver::UnreadableName)?;
            (
                vec![(name.to_owned(), self.path.clone())],
                self.path.clone(),
            )
        };
        let unreadable = |error: io::Error| PassedOver::Unreadable(error.to_string());
        let mut bundle = Vec::new();
        for (name, path) in &files {
            // Measured before it is read, so a huge file is never read whole.
            let length = fs::metadata(path).map_err(unreadable)?.len();
            let length = usize::try_from(length).unwrap_or(usize::MAX);
            let grown = bundle.len() + name.len() + 9;
            if grown.saturating_add(length) > BUNDLE_MOST {
                return Err(PassedOver::TooLarge(grown.saturating_add(length)));
            }
            let bytes = fs::read(path).map_err(unreadable)?;
            add_to_bundle(&mut bundle, name, &bytes);
            if bundle.len() > BUNDLE_MOST {
                return Err(PassedOver::TooLarge(bundle.len()));
            }
        }
        let header = fs::read(&main).map_err(|error| PassedOver::Unreadable(error.to_string()))?;
        let (name, description) = read_header(&header);
        Ok(Offer {
            id: self.id.clone(),
            hash: Sha256::digest(&bundle).into(),
            name: name.unwrap_or_else(|| self.id.clone()),
            description: description.unwrap_or_default(),
            bundle,
        })
    }

    /// Every file of a folder mod the game counts as its own, by its path in the mod, sorted
    /// byte by byte as the game hashes them; none may be other than Lua.
    fn lua_files(&self) -> Result<Vec<(String, PathBuf)>, PassedOver> {
        let mut files = Vec::new();
        let mut folders = vec![self.path.clone()];
        while let Some(folder) = folders.pop() {
            let entries =
                fs::read_dir(&folder).map_err(|error| PassedOver::Unreadable(error.to_string()))?;
            for entry in entries {
                let path = entry
                    .map_err(|error| PassedOver::Unreadable(error.to_string()))?
                    .path();
                // A folder linked to from inside the mod is not gone into, as the game does not.
                let linked = fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_symlink());
                if path.is_dir() {
                    if !linked {
                        folders.push(path);
                    }
                    continue;
                }
                if !path.is_file() {
                    continue;
                }
                let Ok(relative) = path.strip_prefix(&self.path) else {
                    continue;
                };
                // A file the game does not count may have any name; one it counts is named in
                // the bundle as the game names it, in UTF-8 with `/` between folders.
                let parts: Vec<_> = relative
                    .components()
                    .map(std::path::Component::as_os_str)
                    .collect();
                let lossy: Vec<_> = parts.iter().map(|part| part.to_string_lossy()).collect();
                if counted(&lossy.join("/")).is_none() {
                    continue;
                }
                let named: Option<Vec<&str>> = parts.iter().map(|part| part.to_str()).collect();
                let relative = named.ok_or(PassedOver::UnreadableName)?.join("/");
                match counted(&relative) {
                    Some(true) => files.push((relative, path)),
                    Some(false) => return Err(PassedOver::NotLua(relative)),
                    None => {}
                }
            }
        }
        files.sort_unstable_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        Ok(files)
    }
}

/// Whether the game counts the file at `relative` in a folder mod as the mod's: as Lua (true),
/// as another kind (false), or not at all (none).
fn counted(relative: &str) -> Option<bool> {
    let (folder, file) = relative.rsplit_once('/').unwrap_or(("", relative));
    let extension = file.rsplit_once('.').map(|(_, extension)| extension)?;
    match extension {
        "lua" => Some(true),
        "luac" => Some(false),
        _ => COUNTED
            .iter()
            .any(|(kind, extensions)| {
                is_kinds_folder(kind, folder) && extensions.contains(&extension)
            })
            .then_some(false),
    }
}

/// Whether `folder` is the game's folder for a kind of file, `kind`: on Windows, whose file
/// system ignores case, the game finds `Actors` for `actors`, and so counts what is in it.
fn is_kinds_folder(kind: &str, folder: &str) -> bool {
    if cfg!(windows) {
        kind.eq_ignore_ascii_case(folder)
    } else {
        kind == folder
    }
}

/// Adds a file to a bundle: its path, a zero, its length in eight bytes high first, its bytes.
pub fn add_to_bundle(bundle: &mut Vec<u8>, name: &str, bytes: &[u8]) {
    bundle.extend_from_slice(name.as_bytes());
    bundle.push(0);
    let length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    bundle.extend_from_slice(&length.to_be_bytes());
    bundle.extend_from_slice(bytes);
}

/// The name and description a mod's main file gives in the comment lines it begins with, the
/// first line of each counting, cut as the game cuts them.
fn read_header(text: &[u8]) -> (Option<String>, Option<String>) {
    let (mut name, mut description) = (None, None);
    let lines = text.split(|&byte| byte == b'\n');
    for line in lines.take_while(|line| line.starts_with(b"--")) {
        let field = |label: &[u8]| {
            let value = line.strip_prefix(label)?;
            let value = String::from_utf8_lossy(value);
            Some(value.trim_matches([' ', '\t', '\r']).to_owned())
        };
        if name.is_none() {
            name = field(b"-- name:").map(|value| cut(value, NAME_MOST));
        }
        if description.is_none() {
            description = field(b"-- description:").map(|value| cut(value, DESCRIPTION_MOST));
        }
    }
    (name.filter(|name| !name.is_empty()), description)
}

/// At most `most` bytes of `text`, cut where a character begins.
fn cut(mut text: String, most: usize) -> String {
    let mut end = most.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
}

#[cfg(test)]
mod tests {
    use super::{Offer, Offered, PassedOver, add_to_bundle, read};
    use b3313_protocol::offers::{BUNDLE_MOST, NAME_MOST, PIECE_BYTES};
    use b3313_protocol::{OfferMessage, Packet};
    use sha2::{Digest, Sha256};
    use std::error::Error;
    use std::fs;
    use std::path::{Path, PathBuf};

    type Outcome = Result<(), Box<dyn Error>>;

    /// A folder of its own for one test, emptied first.
    fn folder(name: &str) -> Result<PathBuf, Box<dyn Error>> {
        let path =
            std::env::temp_dir().join(format!("b3313-offered-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path)?;
        Ok(path)
    }

    fn write(path: &Path, text: &[u8]) -> Outcome {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, text)?;
        Ok(())
    }

    /// The one mod offered.
    fn only(offered: &Offered) -> Result<&Offer, Box<dyn Error>> {
        match offered.mods.as_slice() {
            [offer] => Ok(offer),
            _ => Err(format!("not one mod offered: {offered:?}").into()),
        }
    }

    #[test]
    fn a_folder_mod_is_offered_by_the_hash_the_game_gives_it() -> Outcome {
        let mods = folder("hash")?;
        let main = b"-- name: \\#ff0000\\Tag\r\n-- description: Catch them.\nlocal x = 1\n";
        write(&mods.join("tag/main.lua"), main)?;
        write(&mods.join("tag/b.lua"), b"b")?;
        write(&mods.join("tag/lib/z.lua"), b"z")?;
        write(&mods.join("tag/readme.txt"), b"not the mod's")?;
        write(&mods.join("tag/textures/sky.png"), b"not counted")?;
        let offered = read(&mods)?;
        assert_eq!(offered.passed_over, []);
        let offer = only(&offered)?;
        // By path, byte by byte: "b.lua" < "lib/z.lua" < "main.lua".
        let mut bundle = Vec::new();
        add_to_bundle(&mut bundle, "b.lua", b"b");
        add_to_bundle(&mut bundle, "lib/z.lua", b"z");
        add_to_bundle(&mut bundle, "main.lua", main);
        assert_eq!(offer.bundle, bundle);
        let hash: [u8; 32] = Sha256::digest(&bundle).into();
        assert_eq!(offer.hash, hash);
        assert_eq!(
            (offer.id.as_str(), offer.name.as_str()),
            ("tag", "\\#ff0000\\Tag")
        );
        assert_eq!(offer.description, "Catch them.");
        fs::remove_dir_all(&mods)?;
        Ok(())
    }

    #[test]
    fn a_file_mod_goes_by_its_name_and_takes_its_id_for_a_missing_name() -> Outcome {
        let mods = folder("file")?;
        write(&mods.join("lone.lua"), b"print(1)")?;
        write(&mods.join("notes.txt"), b"no mod")?;
        write(&mods.join("empty/other.lua"), b"no main.lua, no mod")?;
        let offered = read(&mods)?;
        let offer = only(&offered)?;
        let mut bundle = Vec::new();
        add_to_bundle(&mut bundle, "lone.lua", b"print(1)");
        let got = (offer.bundle.as_slice(), offer.name.as_str());
        assert_eq!(got, (bundle.as_slice(), "lone"));
        fs::remove_dir_all(&mods)?;
        Ok(())
    }

    #[test]
    fn mods_switched_off_not_lua_unfit_or_too_large_are_not_offered() -> Outcome {
        let mods = folder("passed")?;
        // As Notepad saves it, with a byte order mark.
        write(&mods.join("disabled.txt"), b"\xef\xbb\xbf  off \r\n\n")?;
        write(&mods.join("off.lua"), b"switched off in the game")?;
        write(&mods.join("text/main.lua"), b"")?;
        write(&mods.join("text/Actors/readme.txt"), b"not counted")?;
        write(&mods.join("model/main.lua"), b"")?;
        write(&mods.join("model/actors/luigi.bin"), b"a model")?;
        write(&mods.join("compiled/main.lua"), b"")?;
        write(&mods.join("compiled/deep/x.luac"), b"bytecode")?;
        write(&mods.join("NUL.lua"), b"")?;
        write(&mods.join("big.lua"), &vec![b'-'; BUNDLE_MOST])?;
        let offered = read(&mods)?;
        // A file of no kind the game counts is no file of the mod's, wherever it lies.
        let ids: Vec<&str> = offered.mods.iter().map(|offer| offer.id.as_str()).collect();
        assert_eq!(ids, ["text"]);
        let mut passed = offered.passed_over;
        passed.sort_by(|a, b| a.0.cmp(&b.0));
        let too_large = BUNDLE_MOST + "big.lua".len() + 9;
        let expected = [
            ("NUL", PassedOver::UnfitId),
            ("big", PassedOver::TooLarge(too_large)),
            ("compiled", PassedOver::NotLua("deep/x.luac".to_owned())),
            ("model", PassedOver::NotLua("actors/luigi.bin".to_owned())),
        ]
        .map(|(id, why)| (id.to_owned(), why));
        assert_eq!(passed, expected);

        // What switches mods off, unread, would have them offered: nothing is.
        write(&mods.join("disabled.txt"), b"o\xffff")?;
        assert!(read(&mods).is_err());
        fs::remove_dir_all(&mods)?;
        Ok(())
    }

    #[test]
    fn what_is_offered_stops_at_its_room_and_a_long_name_is_cut_whole() -> Outcome {
        let mods = folder("room")?;
        let nearly_whole = vec![b'-'; BUNDLE_MOST - 200];
        for index in 0..5 {
            write(&mods.join(format!("m{index}.lua")), &nearly_whole)?;
        }
        // The name's last character is two bytes, and would end past the most.
        let long = format!("-- name: {}\u{e9}\n", "n".repeat(NAME_MOST - 1));
        write(&mods.join("named.lua"), long.as_bytes())?;
        let offered = read(&mods)?;
        let ids: Vec<&str> = offered.mods.iter().map(|offer| offer.id.as_str()).collect();
        assert_eq!(ids, ["m0", "m1", "m2", "m3", "named"]);
        assert_eq!(offered.passed_over, [("m4".to_owned(), PassedOver::NoRoom)]);
        let named = offered.mods.last().map(|offer| offer.name.clone());
        assert_eq!(named, Some("n".repeat(NAME_MOST - 1)));
        fs::remove_dir_all(&mods)?;
        Ok(())
    }

    #[test]
    fn pieces_go_as_far_as_the_bundle_and_the_allowance_reach() {
        let offer = |hash: u8, bundle: Vec<u8>| Offer {
            id: format!("m{hash}"),
            hash: [hash; 32],
            name: String::new(),
            description: String::new(),
            bundle,
        };
        let offered = Offered {
            mods: vec![offer(1, Vec::new()), offer(2, vec![7; PIECE_BYTES * 2])],
            passed_over: Vec::new(),
        };
        let ask = |hash: u8, offset: u32, count: u8| OfferMessage::PieceWanted {
            hash: [hash; 32],
            offset,
            count,
        };
        let sizes = |told: Vec<Packet>| -> Vec<(u32, usize)> {
            told.into_iter()
                .filter_map(|packet| match packet {
                    Packet::Offers(OfferMessage::Piece { offset, bytes, .. }) => {
                        Some((offset, bytes.len()))
                    }
                    _ => None,
                })
                .collect()
        };
        let piece = u32::try_from(PIECE_BYTES).unwrap_or(u32::MAX);
        // An empty mod is one empty piece.
        assert_eq!(sizes(offered.answer(&ask(1, 0, 4), |_| true)), [(0, 0)]);
        assert_eq!(
            sizes(offered.answer(&ask(2, 0, 4), |_| true)),
            [(0, PIECE_BYTES), (piece, PIECE_BYTES)]
        );
        assert_eq!(
            sizes(offered.answer(&ask(2, piece, 4), |_| true)),
            [(piece, PIECE_BYTES)]
        );
        assert_eq!(sizes(offered.answer(&ask(2, 2 * piece, 4), |_| true)), []);
        assert_eq!(
            sizes(offered.answer(&ask(3, 0, 4), |_| true)),
            [],
            "no mod of that hash"
        );
        // What the allowance does not cover is not sent, to be asked for again.
        let mut left = PIECE_BYTES;
        let mut allow = |bytes: usize| {
            let allowed = bytes <= left;
            left = left.saturating_sub(bytes);
            allowed
        };
        assert_eq!(
            sizes(offered.answer(&ask(2, 0, 4), &mut allow)),
            [(0, PIECE_BYTES)]
        );
        // What only the server sends is answered with nothing.
        let piece_sent = OfferMessage::Piece {
            hash: [2; 32],
            offset: 0,
            bytes: Vec::new(),
        };
        assert_eq!(offered.answer(&piece_sent, |_| true), []);
    }

    #[test]
    fn a_folder_that_cannot_be_read_is_said_to_be_so() {
        assert!(read(Path::new("no such folder here")).is_err());
    }
}
