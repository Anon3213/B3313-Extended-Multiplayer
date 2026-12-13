//! Readies the player's game and runs a bridge session with it on a thread of its own: the
//! panel's Play page and `b3313-bridge play` both join this way.
//!
//! The caller reads back what the session reports; neither side waits on the other.

mod taking;

use crate::client::{
    Connection, JOIN_TIMEOUT, OfferLink, WrongServer, is_wrong_password, resolve, wrong_server,
};
use crate::emulator::Install;
use crate::game_setup::{self, Built, Game};
use crate::mod_link::ModListener;
use crate::recomp::Recomp;
use crate::server_mods::{Choices, OfferedMod, Taking};
use crate::session::{self, Event, Input, Options};
use crate::text::ChatSize;
use b3313_protocol::offers::Listing;
use b3313_protocol::secure::{PublicKey, split_join_code};
use b3313_protocol::{Outfit, Terms};
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

/// How a player sets the game up again, from either program that joins.
pub const SET_UP: &str =
    "Set the game up again: on the panel's Play page, or with b3313-bridge setup.";

/// What the session's thread reports.
#[derive(Debug)]
pub enum Notice {
    Event(Event),
    /// No save of the game was found to copy aside before the session, which adds to it:
    /// the emulator keeps this game's save somewhere the panel did not look, or it has none.
    SaveNotCopied,
    /// The session started the game in the emulator, as it does when none was running it,
    /// under this process ID.
    GameStarted(u32),
    /// The server keeps the save its players play: the game is started with that save, the
    /// player's own is not opened, and the game is closed when the session is over.
    ServerSave,
    /// The server offers mods the player has not chosen to take or not: the game waits on
    /// `Bridge::choose_mods`.
    ModsOffered(Vec<OfferedMod>),
    /// Of the bytes of the mods taken that were not had, so many have arrived.
    ModsFetching {
        done: usize,
        of: usize,
    },
    /// The game runs these mods of the server's, taken now or before.
    ModsTaken(Vec<Listing>),
    /// The server's mods, or some of them, were not taken, for this reason: the session goes
    /// on without them.
    ModsNotTaken(String),
    /// The session ended, saying what happened in a few words for the sidebar and why in a
    /// sentence for the player, with what the system said of it when there is more to know.
    Ended {
        headline: &'static str,
        reason: String,
        detail: Option<String>,
    },
}

/// What happened to a session that the panel or `b3313-bridge` itself ended or never started,
/// in the few words the panel's sidebar has room for; `crate::session::End::headline` has the
/// session's own.
mod headline {
    pub const PANEL_FAULT: &str = "Program fault";
    pub const DID_NOT_JOIN: &str = "Did not join";
    /// Not "wrong": a server that has seen too many wrong passwords from the player's network
    /// refuses the right one too, for a minute.
    pub const WRONG_PASSWORD: &str = "Password refused";
    pub const COULD_NOT_JOIN: &str = "Could not join";
    pub const NOT_A_KEY: &str = "Not a server's key";
    pub const SERVER_NOT_FOUND: &str = "Server not found";
    pub const GAME_NOT_READY: &str = "Game not ready";
    pub const LEFT: &str = "Left";
    pub const SAVE_NOT_COPIED: &str = "Save not copied";
    pub const EMULATOR_NOT_STARTED: &str = "Emulator not started";
    pub const RECOMP_NOT_STARTED: &str = "Recomp not started";
    pub const CLOSE_THE_GAME: &str = "Close the game first";
    pub const NOT_WITH_THE_RECOMP: &str = "Not with the recomp";

    #[cfg(test)]
    pub const ALL: [&str; 13] = [
        CLOSE_THE_GAME,
        NOT_WITH_THE_RECOMP,
        PANEL_FAULT,
        DID_NOT_JOIN,
        WRONG_PASSWORD,
        COULD_NOT_JOIN,
        NOT_A_KEY,
        SERVER_NOT_FOUND,
        GAME_NOT_READY,
        LEFT,
        SAVE_NOT_COPIED,
        EMULATOR_NOT_STARTED,
        RECOMP_NOT_STARTED,
    ];
}

/// Why a session did not start: what happened in a few words, why in a sentence, and what
/// more there is to know of it, if anything.
type Failure = (&'static str, String, Option<String>);

/// What a session is run with, once the game is ready for it.
struct Ready {
    options: Options,
    /// The emulator to close when the session is over: one started for a server that keeps
    /// the save its players play, whose game has nothing of the player's own to go on with.
    close: Option<u32>,
}

/// What a player is told as they join a server that keeps the save its players play
/// (`Notice::ServerSave`), by either program that joins.
pub const SERVER_SAVE: &str = "This server keeps the save its players play: your own save is not \
    touched. The game is started with the server's, which begins empty and is filled in as you \
    join, and closes when you leave the session.";

/// What a player is told who joins a server that keeps the save its players play while a
/// game is already running, which was not started with that save.
const CLOSE_THE_GAME: &str = "This server keeps the save its players play, apart from your own, \
    so the game has to be started with it. Close the emulator that is running and join again: \
    the game is then started with the server's save, and your own is not touched.";

/// What a player is told who joins a server that keeps the save its players play with the
/// recompiled game, which cannot be started with that save yet.
const NOT_WITH_THE_RECOMP: &str = "This server keeps the save its players play, and the \
    recompiled game cannot play a server's save yet. Join this server with Parallel \
    Launcher's emulator: choose it in place of the recompiled game on the Play page.";

#[derive(Debug)]
pub struct Bridge {
    stop: Arc<AtomicBool>,
    /// Whether the session's thread is still getting ready to join: reading or building the
    /// game, looking the server up, starting the emulator.
    preparing: Arc<AtomicBool>,
    notices: Receiver<Notice>,
    /// What the player types for the chat, a line at a time, and the outfits they choose.
    input: Sender<Input>,
    /// The hashes of the mods offered that the player chose to take, once asked.
    chosen: Sender<Vec<[u8; 32]>>,
    thread: Option<JoinHandle<()>>,
}

impl Bridge {
    /// Starts a session as `request` says; it attaches to the game as soon as it runs, then
    /// joins. Reading the ROM and looking up the server's name happen on the session's thread,
    /// so the panel never waits on them; what fails there ends the session with a message.
    ///
    /// # Errors
    /// Fails, with a message for the player, if the session's thread cannot start.
    pub fn start(request: Request) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let (notify, notices) = mpsc::channel();
        let (input, typed) = mpsc::channel();
        let (chosen, choices) = mpsc::channel();
        let preparing = Arc::new(AtomicBool::new(true));
        let thread = {
            let (stop, preparing) = (Arc::clone(&stop), Arc::clone(&preparing));
            let heard = Heard {
                typed,
                choices,
                notify,
            };
            thread::Builder::new()
                .name("b3313-bridge".to_owned())
                .spawn(move || play(request, (&stop, &preparing), &heard))
                .map_err(|error| format!("cannot start the bridge: {error}"))?
        };
        Ok(Self {
            stop,
            preparing,
            notices,
            input,
            chosen,
            thread: Some(thread),
        })
    }

    /// Takes the mods of these hashes of those `Notice::ModsOffered` told of, and none other.
    pub fn choose_mods(&self, taken: Vec<[u8; 32]>) {
        // Fails only once the session has ended, which `drain` reports.
        let _ = self.chosen.send(taken);
    }

    /// Sends a line the player typed to the chat; the server sends it back when it has it.
    pub fn say(&self, text: String) {
        // Fails only once the session has ended, which `drain` reports.
        let _ = self.input.send(Input::Say(text));
    }

    /// Has the player wear an outfit from now on; the roster shows it once the server has it.
    pub fn wear(&self, outfit: Outfit) {
        // Fails only once the session has ended, which `drain` reports.
        let _ = self.input.send(Input::Wear(outfit));
    }

    /// Everything reported since the last call.
    #[must_use]
    pub fn drain(&self) -> Vec<Notice> {
        self.notices.try_iter().collect()
    }

    /// Asks the session to leave. Its thread notices within a frame or two, or a quarter of
    /// a second while waiting for the game or for the server to answer, or once the game is
    /// built if it is building it; `drain` then reports the end.
    pub fn ask_to_leave(&self) {
        // In one order with the session's look at it after it says its game started: either
        // the notice is there to be drained after this, or the session sees the stop.
        self.stop.store(true, Ordering::SeqCst);
    }

    /// A bridge with no session behind it, for the tests of what holds one, and the flag
    /// `ask_to_leave` sets, which says whether it was asked to.
    #[cfg(test)]
    pub(crate) fn idle() -> (Self, Arc<AtomicBool>) {
        let stop = Arc::new(AtomicBool::new(false));
        let (_, notices) = mpsc::channel();
        let (input, _) = mpsc::channel();
        let (chosen, _) = mpsc::channel();
        let bridge = Self {
            stop: Arc::clone(&stop),
            preparing: Arc::new(AtomicBool::new(false)),
            notices,
            input,
            chosen,
            thread: None,
        };
        (bridge, stop)
    }

    fn shut_down(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // A session still getting ready, which may be building the game for a while yet,
        // has nothing in a game or on a server to take back, and is not waited for: a
        // window being closed would stand still until it had. It ends when it looks at
        // `stop`, or with the panel.
        if self.preparing.load(Ordering::Relaxed) {
            return;
        }
        if let Some(thread) = self.thread.take() {
            // A panic on that thread has already been reported by the panic hook.
            let _ = thread.join();
        }
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.shut_down();
    }
}

/// What the session's thread hears from the panel, and tells it.
struct Heard {
    typed: Receiver<Input>,
    choices: Receiver<Vec<[u8; 32]>>,
    notify: Sender<Notice>,
}

/// Says the session ended if its thread panics, which nothing else would: the Play page
/// would show it joined for good.
struct EndedOnPanic<'a>(&'a Sender<Notice>);

impl Drop for EndedOnPanic<'_> {
    fn drop(&mut self) {
        if thread::panicking() {
            // The panel writes a crash report and says so itself; `b3313-bridge` has none.
            let reason = "The session stopped for a fault in this program.".to_owned();
            let _ = self.0.send(Notice::Ended {
                headline: headline::PANEL_FAULT,
                reason,
                detail: None,
            });
        }
    }
}

/// The session's thread. `preparing` is cleared once it has what it joins with, and from
/// then on is waited for when it is to stop: it has a game to take the session out of.
fn play(request: Request, (stop, preparing): (&AtomicBool, &AtomicBool), heard: &Heard) {
    let notify = &heard.notify;
    let _ended = EndedOnPanic(notify);
    let report = |event| {
        let _ = notify.send(Notice::Event(event));
    };
    let ready = request.ready(stop, heard);
    preparing.store(false, Ordering::Relaxed);
    let (headline, reason, detail) = match ready {
        Ok(Ready { options, close }) => {
            let ended = match session::run(&options, stop, &heard.typed, report) {
                Ok(end) => (end.headline(), end.describe(), end.detail()),
                Err(error) => not_joined(&error),
            };
            // A game started with a server's save has nothing to go on with: what it holds
            // is the server's, and played on alone it would seem to be the player's own.
            if let Some(pid) = close {
                let _ = crate::emulator::close(pid);
            }
            ended
        }
        Err(failure) => failure,
    };
    let _ = notify.send(Notice::Ended {
        headline,
        reason,
        detail,
    });
}

/// How a join that failed with `error` is told: in a few words, in a sentence, and with
/// what more there is to know.
fn not_joined(error: &io::Error) -> (&'static str, String, Option<String>) {
    if let Some(wrong) = wrong_server(error) {
        let (reason, keys) = wrong_server_reason(&wrong);
        return (headline::DID_NOT_JOIN, reason, keys);
    }
    let headline = if is_wrong_password(error) {
        headline::WRONG_PASSWORD
    } else {
        headline::COULD_NOT_JOIN
    };
    (headline, format!("Could not join: {error}."), None)
}

/// What the Play page asks to join with, as the player gave it.
#[derive(Clone, Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent on/off preferences of the player's, each its own switch"
)]
pub struct Request {
    pub rom: PathBuf,
    /// The player's Super Mario 64 ROM and the B3313 patch, if they are known: what the ROM
    /// is built from again when this panel is newer than it.
    pub sources: Option<(PathBuf, PathBuf)>,
    /// The emulator already running the game, or none to start it.
    pub pid: Option<u32>,
    /// The recompiled game the player chose to play in place of Parallel Launcher's
    /// emulator, if they did: started when no game is running.
    pub recomp: Option<PathBuf>,
    /// What the player does with the Lua mods a server offers, for a recompiled game started
    /// now, and what they chose of mods offered before (`server_mods::decide`).
    pub server_mods: Taking,
    pub mod_choices: Choices,
    /// As typed or pasted: a name or an address, with its port, and after a `#` the server's
    /// key if it came from an invite. With a key, only that server is joined.
    pub server: String,
    pub password: String,
    /// The server's host password, if its owner gave the player one: whoever joins with it
    /// is the host. Empty for most players. It goes to a server that is not this panel's
    /// own; see `host_password_for`.
    pub host_password: String,
    /// The name the player chose; empty leaves it to the server.
    pub name: String,
    /// The outfit the player chose, if they have.
    pub outfit: Option<Outfit>,
    /// The key that opens the chat in the game, if the player types it there.
    pub chat_key: Option<char>,
    /// How many seconds the game shows the chat's lines for.
    pub chat_seconds: u8,
    /// How many of the chat's rows the game shows at once as lines arrive.
    pub chat_lines: u8,
    /// Whether the mouse resting on the game's chat shows it.
    pub chat_on_hover: bool,
    /// How large the game draws the chat.
    pub chat_size: ChatSize,
    /// Whether the game shows the minimap as the session begins.
    pub minimap: bool,
    /// The key that shows or hides the minimap in the game, if any.
    pub map_key: Option<char>,
    /// Whether the game shows the others' health after their names as the session begins.
    pub health: bool,
    /// Whether the game shows the session's timer and everyone's stars as the session begins.
    pub timer: bool,
    /// The port a bot on this PC may play the game through, if the player lets one.
    pub bot_port: Option<u16>,
    /// The server this panel is hosting, if it is: where it listens, its key, and its host
    /// password, which goes to that server alone, so the player hosting is the host.
    pub hosting: Option<Hosting>,
    /// For a bot's game beside the player's (`bot_games`): the player's ROM, which `rom` is
    /// made a copy of before the game starts, so that each bot's game keeps a save of its own.
    /// A bot's game is started as one (`Install::start_bot`), and its save is not copied
    /// aside, which would push the player's own copies out.
    pub bot_of: Option<PathBuf>,
}

/// The server the panel is hosting, as a session joining it needs to know it.
#[derive(Clone, Debug)]
pub struct Hosting {
    pub address: SocketAddr,
    pub key: PublicKey,
    pub host_password: String,
}

/// Where the server the player gave is, and its key if they gave one after a `#`.
///
/// # Errors
/// Fails, with a message for the player, if what follows the `#` is no key: it is never
/// taken for an address with none, which would join whatever answers there.
pub fn read_server(server: &str) -> Result<(&str, Option<PublicKey>), String> {
    split_join_code(server).map_err(|error| {
        format!(
            "What follows the # in the server's address is not a server's key ({error}). \
             Paste the invite again, or type the address without it."
        )
    })
}

/// What the player is told when the server that answered is not the one whose key they had,
/// from an invite or from joining it before, and the two keys for whoever wants them: they
/// are long, and tell the player nothing they can act on.
fn wrong_server_reason(wrong: &WrongServer) -> (String, Option<String>) {
    let reason = "Did not join: the server at this address is not the one you joined before \
                  or were invited to. This is usual when its owner set it up anew or moved it \
                  to another PC: ask them for a new invite or join code. To join what is there \
                  now anyway, forget this server (the panel's Recent list) and join again."
        .to_owned();
    let keys = format!(
        "The server that answered has the key {}; the one expected was {}.",
        wrong.met, wrong.expected
    );
    (reason, Some(keys))
}

/// Whether `server`, joined with `key` if one was given, is the one this panel hosts as
/// `hosting`: the same port on this PC, or the server's own key, as the player's own invite
/// gives it at the address others reach it at, which is not this PC's. Any other server must
/// never be sent the host password, which would let its owner join as host; the handshake
/// proves the key, so none can have it by naming the key.
fn is_own_server(server: SocketAddr, key: Option<PublicKey>, hosting: &Hosting) -> bool {
    // Only an address of this PC can be bound to.
    let is_this_pc = server.ip().is_loopback()
        || server.ip() == hosting.address.ip()
        || UdpSocket::bind((server.ip(), 0)).is_ok();
    key == Some(hosting.key) || server.port() == hosting.address.port() && is_this_pc
}

/// The host password to join with: the one this panel's own server was started with, if that
/// is the server joined, `own`, so that the player hosting is its host whatever is in the
/// field; for any other server, what the player `typed` for it.
fn host_password_for(own: Option<Hosting>, typed: String) -> String {
    own.map_or(typed, |hosting| hosting.host_password)
}

/// The bytes of the ROM at `rom`, to join with. One the panel built, as the game `built_here`,
/// is checked against the one this panel's bridge was made for, and built again with
/// `rebuild`, from the player's two files in `sources`, if an older panel made it; one the
/// player chose themself is taken as it is. `rebuild` is `game_setup::set_up`, but for tests.
fn current_rom(
    rom: &Path,
    built_here: Option<&'static Game>,
    sources: Option<&(PathBuf, PathBuf)>,
    rebuild: impl FnOnce(&Path, &Path) -> Result<Built, String>,
) -> Result<Vec<u8>, String> {
    let read = || {
        std::fs::read(rom)
            .map_err(|error| format!("Could not read the ROM {}: {error}.", rom.display()))
    };
    match read() {
        Ok(bytes) if built_here.is_none_or(|game| game.is_current(&bytes)) => Ok(bytes),
        outdated => {
            let Some((game, (sm64, patch))) = built_here.zip(sources) else {
                return outdated.and(Err(format!(
                    "This program is newer than its game. {SET_UP}"
                )));
            };
            // The player chose no file just now, so what went wrong with one needs saying.
            let built = rebuild(sm64, patch).map_err(|error| {
                format!(
                    "This program is newer than its game and could not build it again: {error} \
                     {SET_UP}"
                )
            })?;
            // The patch chosen may be another version's than the ROM joined with, and
            // building that one leaves this ROM as old as it was.
            if built.rom != rom {
                return Err(format!(
                    "This program is newer than its game, B3313 {}, and the patch chosen is for \
                     B3313 {}. Choose the patch of the version you play, and set the game up \
                     again.",
                    game.name, built.game.name
                ));
            }
            read()
        }
    }
}

/// Why the recompiled game `program` cannot play the game numbered `game`, if it is the
/// release this program downloads and that does not play that version (`Release::refuses`):
/// said before it is started, where it would end at once.
fn recomp_refusal(program: &Path, game: u8) -> Option<String> {
    #[cfg(windows)]
    {
        let folder = crate::files::folder()?;
        crate::recomp_download::RELEASE.refuses(program, &folder, game)
    }
    #[cfg(not(windows))]
    {
        // Nothing is downloaded there: a program is the player's own, and says itself.
        let _ = (program, game);
        None
    }
}

/// Why the recompiled game `program` cannot play the game the panel built at `rom`, in the
/// player's words, for the Play page to say beside the choice before anyone joins; None if it
/// can, or it is not known that it cannot (a program or ROM the player chose themself).
#[must_use]
pub fn recomp_cannot_play(program: &Path, rom: &Path) -> Option<String> {
    recomp_refusal(program, game_setup::built_at(rom)?.number())
}

/// How much of a ROM a session reads: the game's code at 0x1000, which it knows the game by in
/// the emulator's memory (`ram::attach`, `ram::find_moved`), and nothing after it.
const SESSION_ROM_BYTES: usize = 0x1040;

/// The part of the ROM `rom` that a session is given (`Options::rom`): a ROM is 50 to 96 MB,
/// and the player's session and each bot game's would keep all of it for as long as it runs.
#[must_use]
pub fn rom_for_session(mut rom: Vec<u8>) -> Vec<u8> {
    rom.truncate(SESSION_ROM_BYTES);
    rom.shrink_to_fit();
    rom
}

/// Makes `copy` a copy of the ROM at `rom`, unless it is one already: as long, and written
/// since `rom` was. The 1.0.2 ROMs are 96 MB, so a bot's copy is not made again each time; it
/// is put in place only once whole, as one cut short would pass that look for good.
fn copy_rom(rom: &Path, copy: &Path) -> Result<(), String> {
    let is_current = || -> io::Result<bool> {
        let (from, to) = (std::fs::metadata(rom)?, std::fs::metadata(copy)?);
        Ok(from.len() == to.len() && to.modified()? >= from.modified()?)
    };
    if is_current().unwrap_or(false) {
        return Ok(());
    }
    let made = || -> io::Result<()> {
        if let Some(folder) = copy.parent() {
            std::fs::create_dir_all(folder)?;
        }
        crate::files::copy_file(rom, copy)
    };
    made().map_err(|error| {
        format!(
            "Could not copy the game for a bot to {}: {error}.",
            copy.display()
        )
    })
}

impl Request {
    /// The ROM's bytes, brought up to date if the panel built it; see `current_rom`.
    fn current_rom(&self) -> Result<Vec<u8>, String> {
        current_rom(
            &self.rom,
            game_setup::built_at(&self.rom),
            self.sources.as_ref(),
            game_setup::set_up,
        )
    }

    /// The emulator to join with: the one named, or one started now with the ROM, whether it
    /// was started now, and the link its mods share their tables through, for a recompiled
    /// game started now. `server_save` says the game is to be started with a save of the
    /// server's, in place of the player's own.
    fn emulator(
        &self,
        server_save: bool,
        session_mods: &[(&'static str, String)],
    ) -> Result<(u32, bool, Option<ModListener>), String> {
        if let Some(pid) = self.pid {
            return Ok((pid, false, None));
        }
        if let Some(recomp) = self.chosen_recomp() {
            let log = crate::files::folder()
                .unwrap_or_else(std::env::temp_dir)
                .join("recomp.log");
            let started = || {
                let link = ModListener::open()?;
                let mut environment = link.environment()?.to_vec();
                environment.extend_from_slice(session_mods);
                // Its chat is drawn in Super Mario 64's own letters, which B3313's ROM has
                // only in a form made hard to read on purpose: the player's own ROM has them.
                let sm64_rom = (self.sources.as_ref()).and_then(|(sm64, _)| {
                    std::path::absolute(sm64).ok()?.to_str().map(str::to_owned)
                });
                environment.extend(sm64_rom.map(|path| (crate::recomp::SM64_ROM_VARIABLE, path)));
                let pid = recomp.start(&self.rom, &log, &environment)?;
                Ok::<_, io::Error>((pid, true, Some(link)))
            };
            return started()
                .map_err(|error| format!("Could not start the recompiled game: {error}."));
        }
        let install = Install::find().ok_or(
            "Parallel Launcher's emulator was not found. Install Parallel Launcher and start \
             any game in it once, or start the multiplayer ROM yourself.",
        )?;
        let started = if self.bot_of.is_some() {
            install.start_bot(&self.rom, server_save)
        } else {
            // The emulator's hotkeys on typing keys go for the minimap's key too.
            let typing = self.chat_key.is_some() || self.map_key.is_some();
            install.start(&self.rom, typing, server_save)
        };
        started
            .map(|pid| (pid, true, None))
            .map_err(|error| format!("Could not start the emulator: {error}."))
    }

    /// Copies the game's save aside before a session adds to it, where the emulator is the
    /// one whose saves the panel can find.
    fn back_up_save(&self) -> Result<usize, String> {
        let Some(backups) = game_setup::backups_path() else {
            return Ok(0);
        };
        let copied = if let Some(recomp) = self.chosen_recomp() {
            recomp.back_up_saves(&backups)
        } else if let Some(install) = Install::find() {
            install.back_up_saves(&self.rom, &backups)
        } else {
            return Ok(0);
        };
        copied.map_err(|error| format!("Could not copy your save aside before joining: {error}."))
    }

    /// The recompiled game to start, if the player chose it and no game is running: a bot's
    /// game is always started in the emulator, whose window and picture the panel sets.
    fn chosen_recomp(&self) -> Option<Recomp> {
        self.recomp
            .clone()
            .filter(|_| self.pid.is_none() && self.bot_of.is_none())
            .map(Recomp::new)
    }

    /// Asks the server what its session asks of the save the game numbered `game` plays, before the
    /// game is started: a server may keep the save its players play, and the game is then
    /// started with that one. What would keep the player from joining, as a wrong password,
    /// is learned here too, with no game started for it.
    fn ask(
        &self,
        server: (SocketAddr, Option<PublicKey>),
        game: u8,
        stop: &AtomicBool,
    ) -> Result<(Terms, Option<OfferLink>), Failure> {
        let mut go_on = || !stop.load(Ordering::Relaxed);
        let asked = Connection::ask(server, &self.password, game, JOIN_TIMEOUT, &mut go_on);
        asked.map_err(|error| {
            if error.kind() == io::ErrorKind::Interrupted {
                left()
            } else {
                not_joined(&error)
            }
        })
    }

    /// What the session needs, read and looked up, with the game ready for it; or why that
    /// failed.
    fn ready(mut self, stop: &AtomicBool, heard: &Heard) -> Result<Ready, Failure> {
        let notify = &heard.notify;
        let failed = |headline: &'static str| move |reason: String| (headline, reason, None);
        // Before the emulator is started, which a mistyped name or key should not do.
        let (name, key) = read_server(&self.server).map_err(failed(headline::NOT_A_KEY))?;
        let server = resolve(name)
            .map_err(|error| format!("Server not found: {name} could not be looked up. {error}."))
            .map_err(failed(headline::SERVER_NOT_FOUND))?;
        let name = name.to_owned();
        if let Some(players) = &self.bot_of {
            copy_rom(players, &self.rom).map_err(failed(headline::GAME_NOT_READY))?;
        }
        let rom = self
            .current_rom()
            .map_err(failed(headline::GAME_NOT_READY))?;
        let game = game_setup::number_of(&rom);
        // Before the server is asked: the game could not be started whatever it answered.
        if let Some(refusal) = self
            .chosen_recomp()
            .and_then(|recomp| recomp_refusal(recomp.program(), game))
        {
            return Err((headline::NOT_WITH_THE_RECOMP, refusal, None));
        }
        // Looking the name up and building the game take a while: a player who left
        // meanwhile is not to have the game start in front of them.
        if stop.load(Ordering::Relaxed) {
            return Err(left());
        }
        let own = self
            .hosting
            .clone()
            .filter(|hosting| is_own_server(server, key, hosting));
        // This panel's own server is known by the key the panel runs it with, whatever key
        // was kept for its address: one kept from before the server was set up anew would
        // refuse its own owner.
        let server_key = own.as_ref().map(|hosting| hosting.key).or(key);
        // Refused as the session would refuse it, before the server is asked or a game started.
        let host_password = host_password_for(own, std::mem::take(&mut self.host_password));
        session::check_host_password(&host_password).map_err(|error| not_joined(&error))?;
        let (terms, offers) = self.ask((server, server_key), game, stop)?;
        let server_save = plays_servers_save(terms, self.pid)?;
        if server_save && self.chosen_recomp().is_some() {
            let reason = NOT_WITH_THE_RECOMP.to_owned();
            return Err((headline::NOT_WITH_THE_RECOMP, reason, None));
        }
        if server_save {
            let _ = notify.send(Notice::ServerSave);
        } else if self.bot_of.is_none() {
            let copied = self
                .back_up_save()
                .map_err(failed(headline::SAVE_NOT_COPIED))?;
            if copied == 0 {
                // Said, not passed over: the session changes a save that then has no copy.
                let _ = notify.send(Notice::SaveNotCopied);
            }
        }
        let asked = ((server, server_key), game);
        let session_mods = self.take_mods(offers, (asked, terms.mods), stop, heard)?;
        // Asking the server and copying the save take a moment too.
        if stop.load(Ordering::SeqCst) {
            return Err(left());
        }
        let not_started = if self.chosen_recomp().is_some() {
            headline::RECOMP_NOT_STARTED
        } else {
            headline::EMULATOR_NOT_STARTED
        };
        let (pid, started, mod_link) = self
            .emulator(server_save, &session_mods)
            .map_err(failed(not_started))?;
        // Closed when the session is over, if it holds a server's save.
        let close = (started && server_save).then_some(pid);
        if started {
            let _ = notify.send(Notice::GameStarted(pid));
            // Pairs with the fence in `BotGame::stop` between its stop and its drain.
            std::sync::atomic::fence(Ordering::SeqCst);
            // A bot game stopped while its emulator was starting, which can take seconds:
            // stopped before that notice, nobody hears it to close the emulator, so it is
            // closed here; stopped after, whoever stopped it hears it and closes it too. So
            // is a game with a server's save, which nobody else closes.
            if (self.bot_of.is_some() || close.is_some()) && stop.load(Ordering::SeqCst) {
                let _ = crate::emulator::close(pid);
                return Err(left());
            }
        }
        let options = Options {
            rom: rom_for_session(rom),
            pid,
            server,
            server_name: Some(name),
            server_key,
            password: self.password,
            outfit: self.outfit,
            name: self.name,
            host_password,
            chat_key: self.chat_key,
            chat_seconds: self.chat_seconds,
            chat_lines: self.chat_lines,
            chat_on_hover: self.chat_on_hover,
            chat_size: self.chat_size,
            minimap: self.minimap,
            map_key: self.map_key,
            health: self.health,
            timer: self.timer,
            bot_port: self.bot_port,
            save: terms.save,
            mod_link,
        };
        Ok(Ready { options, close })
    }
}

/// Whether the game is to be started with a save of the server's, by the `terms` its session
/// asks, in place of the player's own, which is then neither copied aside nor opened.
///
/// # Errors
/// Fails if it is and a game is already `running`: that one was started with another save,
/// most likely the player's own, which is not to be played there.
fn plays_servers_save(terms: Terms, running: Option<u32>) -> Result<bool, Failure> {
    match (terms.save, running) {
        (None, _) => Ok(false),
        (Some(_), None) => Ok(true),
        (Some(_), Some(_)) => {
            let reason = CLOSE_THE_GAME.to_owned();
            Err((headline::CLOSE_THE_GAME, reason, None))
        }
    }
}

/// What ends a session the player left before it began.
fn left() -> Failure {
    (headline::LEFT, "You left the session.".to_owned(), None)
}

#[cfg(test)]
mod tests {
    use super::{
        Hosting, copy_rom, current_rom, headline, host_password_for, is_own_server, not_joined,
        plays_servers_save,
    };
    use crate::game_setup::{Built, GAMES, Game};
    use crate::session::HEADLINE_MOST;
    use b3313_protocol::Terms;
    use b3313_protocol::secure::{SecureError, ServerKey};
    use std::io;
    use std::net::SocketAddr;
    use std::path::{Path, PathBuf};

    /// A folder of this test's own, empty, with the player's two files named in it. Nothing
    /// reads those two here: what rebuilds the game is the test's.
    fn scratch(name: &str) -> (PathBuf, (PathBuf, PathBuf)) {
        let folder = std::env::temp_dir().join(format!("b3313-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let _ = std::fs::create_dir_all(&folder);
        let sources = (folder.join("sm64.z64"), folder.join("b3313.bps"));
        (folder, sources)
    }

    /// Two of the games the panel builds: the one a test's ROM is, and another.
    fn two_games() -> (&'static Game, &'static Game) {
        match GAMES.as_slice() {
            [first, second, ..] => (first, second),
            _ => unreachable!("the panel builds more than one game"),
        }
    }

    fn never_rebuilt(_: &Path, _: &Path) -> Result<Built, String> {
        unreachable!("this ROM is not one to build again")
    }

    /// The recompiled game this program downloads is said not to play a version it does not,
    /// before it is started; a program the player chose themself is left to say so itself.
    #[cfg(windows)]
    #[test]
    fn the_downloaded_recompiled_game_is_not_started_for_a_version_it_does_not_play() {
        use crate::recomp_download::RELEASE;
        let Some(folder) = crate::files::folder() else {
            return;
        };
        let program = folder
            .join("recomp")
            .join(format!("B3313Recompiled-{}-windows-x64", RELEASE.version))
            .join("B3313LiveRecompiled.exe");
        for game in &GAMES {
            let Some(rom) = game.rom_path() else {
                continue;
            };
            let refused = super::recomp_cannot_play(&program, &rom);
            assert_eq!(refused.is_some(), !RELEASE.plays(game.number()), "{game:?}");
            let by_hand = super::recomp_cannot_play(Path::new("Game.exe"), &rom);
            assert_eq!(by_hand, None);
        }
        // Nor is a ROM the panel did not build judged.
        assert_eq!(
            super::recomp_cannot_play(&program, Path::new("mine.z64")),
            None
        );
    }

    /// A session keeps only the start of the ROM, and that is enough to find the game by.
    #[test]
    fn the_rom_a_session_keeps_finds_the_game() -> std::io::Result<()> {
        use crate::ram::testing::{FakeProcess, rom, run_game};
        let code = rom();
        let mut whole = code.clone();
        whole.resize(4 << 20, 0xEE);
        let kept = super::rom_for_session(whole);
        assert!(kept.len() < 4 << 20);
        let process = FakeProcess::new(0, 0x0080_0000);
        run_game(&process, 0x0010_0000, &code)?;
        let found = crate::ram::attach(&process, &kept, crate::ram::Search::Everything)?;
        assert_eq!(found.base(), 0x0010_0000);
        Ok(())
    }

    #[test]
    fn a_bots_copy_of_the_rom_is_made_once_and_again_when_the_rom_changes() -> std::io::Result<()> {
        let (folder, _) = scratch("bot-copy");
        let rom = folder.join("game.z64");
        let copy = folder.join("bots").join("game-bot1.z64");
        std::fs::write(&rom, b"first")?;
        copy_rom(&rom, &copy).map_err(std::io::Error::other)?;
        assert_eq!(std::fs::read(&copy)?, b"first");

        // A copy as long as the ROM, and written since, is kept as it is.
        std::fs::write(&copy, b"FIRST")?;
        copy_rom(&rom, &copy).map_err(std::io::Error::other)?;
        assert_eq!(std::fs::read(&copy)?, b"FIRST");

        // A ROM built anew is copied again.
        std::fs::write(&rom, b"second one")?;
        copy_rom(&rom, &copy).map_err(std::io::Error::other)?;
        assert_eq!(std::fs::read(&copy)?, b"second one");
        Ok(())
    }

    #[test]
    fn a_rom_the_player_chose_themself_is_taken_as_it_is() -> std::io::Result<()> {
        let (folder, sources) = scratch("own-rom");
        let rom = folder.join("mine.z64");
        std::fs::write(&rom, b"whatever the player built")?;
        let taken = current_rom(&rom, None, Some(&sources), never_rebuilt);
        assert_eq!(
            taken.as_deref(),
            Ok(b"whatever the player built".as_slice())
        );
        Ok(())
    }

    #[test]
    fn an_older_panels_game_is_built_again_and_the_new_one_played() -> std::io::Result<()> {
        let (folder, sources) = scratch("rebuilt");
        let (game, _) = two_games();
        let rom = folder.join("game.z64");
        std::fs::write(&rom, b"built by an older panel")?;
        let rebuild = |sm64: &Path, patch: &Path| {
            // From the player's two files, and over the old game.
            assert_eq!((sm64, patch), (sources.0.as_path(), sources.1.as_path()));
            std::fs::write(&rom, b"built anew").map_err(|error| error.to_string())?;
            Ok(Built {
                rom: rom.clone(),
                game,
            })
        };
        let taken = current_rom(&rom, Some(game), Some(&sources), rebuild);
        assert_eq!(taken.as_deref(), Ok(b"built anew".as_slice()));
        Ok(())
    }

    #[test]
    fn a_game_that_another_versions_patch_cannot_renew_is_not_played() -> std::io::Result<()> {
        let (folder, sources) = scratch("other-patch");
        let (game, other) = two_games();
        let rom = folder.join("game.z64");
        std::fs::write(&rom, b"built by an older panel")?;
        // The patch chosen is the other version's, so that is the game built, elsewhere.
        let rebuild = |_: &Path, _: &Path| {
            let built = folder.join("other game.z64");
            std::fs::write(&built, b"the other version").map_err(|error| error.to_string())?;
            Ok(Built {
                rom: built,
                game: other,
            })
        };
        let Err(refusal) = current_rom(&rom, Some(game), Some(&sources), rebuild) else {
            unreachable!("the old game must not be played as though it were new");
        };
        // Both versions are named, so the player knows which patch to choose.
        assert!(refusal.contains(game.name), "{refusal}");
        assert!(refusal.contains(other.name), "{refusal}");
        Ok(())
    }

    #[test]
    fn an_older_panels_game_with_nothing_to_build_it_from_is_refused() -> std::io::Result<()> {
        let (folder, _) = scratch("no-sources");
        let (game, _) = two_games();
        let rom = folder.join("game.z64");
        std::fs::write(&rom, b"built by an older panel")?;
        let refused = current_rom(&rom, Some(game), None, never_rebuilt);
        assert!(refused.is_err_and(|message| message.contains("Set the game up again")));
        Ok(())
    }

    fn address(text: &str) -> SocketAddr {
        text.parse()
            .unwrap_or_else(|_| unreachable!("the test's address"))
    }

    #[test]
    fn a_servers_save_is_played_only_by_a_game_started_for_it() {
        let own = Terms::default();
        let servers = Terms {
            save: Some(7),
            mods: 0,
        };
        // Where players play their own, a game is joined with as it is, running or not.
        assert_eq!(plays_servers_save(own, None), Ok(false));
        assert_eq!(plays_servers_save(own, Some(41)), Ok(false));
        // Where the save is the server's, the game is started with it.
        assert_eq!(plays_servers_save(servers, None), Ok(true));
        // And one already running, which was not, is not joined with: the player is told to
        // close it, and why, so that their own save is never played there.
        let running = plays_servers_save(servers, Some(41));
        let Err((headline, reason, _)) = running else {
            unreachable!("a game with some other save was to be joined with");
        };
        assert_eq!(headline, headline::CLOSE_THE_GAME);
        assert!(
            reason.contains("Close the emulator") && reason.contains("not touched"),
            "{reason}"
        );
    }

    #[test]
    fn what_happened_to_a_session_is_said_in_few_enough_words_for_the_sidebar() {
        for headline in headline::ALL {
            let length = headline.chars().count();
            assert!((1..=HEADLINE_MOST).contains(&length), "{headline}");
        }
        // A join that failed is told by what failed, where the panel can tell.
        let wrong_password = io::Error::new(
            io::ErrorKind::PermissionDenied,
            crate::client::WrongPassword,
        );
        assert_eq!(not_joined(&wrong_password).0, headline::WRONG_PASSWORD);
        // The same kind of error from the system, as Linux refusing the emulator's memory, is
        // no wrong password.
        let not_allowed = io::Error::new(io::ErrorKind::PermissionDenied, "ptrace_scope");
        assert_eq!(not_joined(&not_allowed).0, headline::COULD_NOT_JOIN);
        let full = io::Error::other("the session is full");
        let (headline, reason, _) = not_joined(&full);
        assert_eq!(headline, headline::COULD_NOT_JOIN);
        assert_eq!(reason, "Could not join: the session is full.");
    }

    #[test]
    fn only_this_pcs_own_server_is_sent_the_host_password() -> Result<(), SecureError> {
        let hosting = Hosting {
            address: address("0.0.0.0:41313"),
            key: ServerKey::generate()?.public(),
            host_password: String::new(),
        };
        assert!(is_own_server(address("127.0.0.1:41313"), None, &hosting));
        assert!(is_own_server(address("[::1]:41313"), None, &hosting));
        // Another server on this PC, and one on another PC at the same port: 203.0.113.0/24 is
        // kept for documentation, so it is no address of this PC.
        assert!(!is_own_server(address("127.0.0.1:41314"), None, &hosting));
        assert!(!is_own_server(address("203.0.113.7:41313"), None, &hosting));
        // The player's own invite: the address others reach the server at, with its key.
        let public = address("203.0.113.7:41313");
        assert!(is_own_server(public, Some(hosting.key), &hosting));
        let another = ServerKey::generate()?.public();
        assert!(!is_own_server(public, Some(another), &hosting));
        Ok(())
    }

    #[test]
    fn the_host_password_typed_goes_to_any_server_but_this_panels_own() -> Result<(), SecureError> {
        let typed = || "given by its owner".to_owned();
        // Someone else's server: what the player typed, or nothing if they typed nothing.
        assert_eq!(host_password_for(None, typed()), "given by its owner");
        assert_eq!(host_password_for(None, String::new()), "");
        // This panel's own: the password it was started with, whatever is in the field.
        let own = Hosting {
            address: address("127.0.0.1:41313"),
            key: ServerKey::generate()?.public(),
            host_password: "made up by the panel".to_owned(),
        };
        assert_eq!(
            host_password_for(Some(own), typed()),
            "made up by the panel"
        );
        Ok(())
    }

    /// A host password the server could never take is refused before the server is asked or
    /// a game started, in the words a session would refuse it with.
    #[test]
    fn a_host_password_that_cannot_be_sent_is_refused_before_anything_starts() -> io::Result<()> {
        let (folder, _) = scratch("unsendable-host-password");
        let rom = folder.join("game.z64");
        std::fs::write(&rom, [0; 0x1040])?;
        // A server that is there and never answers, which a join would wait out.
        let silent = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let request = super::Request {
            rom,
            sources: None,
            pid: None,
            recomp: None,
            server_mods: super::Taking::Ask,
            mod_choices: super::Choices::new(),
            server: silent.local_addr()?.to_string(),
            password: String::new(),
            host_password: "é".to_owned(),
            name: String::new(),
            outfit: None,
            chat_key: None,
            chat_seconds: 8,
            chat_lines: 6,
            chat_on_hover: false,
            chat_size: crate::text::ChatSize::Normal,
            minimap: true,
            map_key: None,
            health: true,
            timer: true,
            bot_port: None,
            hosting: None,
            bot_of: None,
        };
        let (notify, notices) = std::sync::mpsc::channel();
        let heard = super::Heard {
            typed: std::sync::mpsc::channel().1,
            choices: std::sync::mpsc::channel().1,
            notify,
        };
        let started = std::time::Instant::now();
        let ready = request.ready(&std::sync::atomic::AtomicBool::new(false), &heard);
        let _ = std::fs::remove_dir_all(&folder);

        let Err((_, reason, _)) = ready else {
            return Err(io::Error::other("ready to join"));
        };
        assert!(
            reason.contains("The host password may hold only"),
            "{reason}"
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert!(notices.try_recv().is_err(), "something was started");
        Ok(())
    }
}
