//! One multiplayer session: attaches to a running game, joins a server, and moves players,
//! hits, objects and progress between them until the session ends. The command-line bridge and
//! the panel's Play page both run it, each showing what it reports in its own way.

use crate::assist::{Assist, BotNotice};
use crate::client::{
    Connection, JOIN_TIMEOUT, NamesTold, PingTold, Playing, Received, ShownPlayers, apply_snapshot,
    clear_all, is_no_network, is_session_full, is_unproven_refusal, name_order, player_for,
    resolve_within, slot_for,
};
use crate::interpolation::Interpolator;
use crate::keyboard::{Keyboard, SystemKeys};
use crate::mailbox::{Mailbox, RemoteSlot};
use crate::minimap_turn::Minimap;
use crate::objects::ObjectSync;
use crate::pacing::{FRAME_INTERVAL, SEND_INTERVAL, Schedule};
use crate::people::People;
use crate::pointer::SystemPointer;
use crate::process::Process;
use crate::progress::ProgressSync;
use crate::ram::{N64Ram, ProcessMemory, Search, TimersSeen, attach};
use crate::stars::StarWatch;
use crate::text::{self, ChatSize};
use crate::vitals::OwnVitals;
use b3313_protocol::metrics::LinkReport;
use b3313_protocol::secure::PublicKey;
use b3313_protocol::{
    Claim, HitKind, Hurt, Outfit, PlayerId, PlayerState, RemoveReason, RosterEntry, Rules, Terms,
    Vitals, Whereabouts, WorldInputs,
};
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::{Duration, Instant};

const WORLD_OFFER_INTERVAL: Duration = Duration::from_secs(1);
/// How long a bridge whose server has gone silent keeps trying to join it again: long enough
/// for a server to be started again, or a connection to come back, and not for ever.
const REJOIN_FOR: Duration = Duration::from_secs(120);
/// How long one try to join again waits for the server: as long as the first join does, so a
/// link slow enough for a join to take seconds, as over a satellite, joins again too. The
/// game is kept going while it waits (`play_alone`).
const REJOIN_ATTEMPT: Duration = JOIN_TIMEOUT;
/// The longest the game goes without its bridge between two tries to join again: a lookup of
/// the server's name, or the wait before the next try with no network to try over. Well
/// within the bridge's lease, which the game counts down meanwhile.
const REJOIN_PAUSE: Duration = Duration::from_secs(1);
/// A game that has not published its Mario for this many send slots, half a second, has
/// stopped running its objects. It publishes once a frame, about once a slot, so a slot or
/// two without is nothing.
const STALLED_AFTER: u32 = 15;
/// A game that has not run a frame for this long is taken for stopped, and its player for
/// away. Long enough for the emulator's menu to be opened and closed, or a hitch as a level
/// loads, without the player's Mario going from the others' games and coming back.
const STOPPED_AFTER: Duration = Duration::from_secs(10);
/// A game that has not marked its mailbox for this long is not about to: it starts within a
/// few seconds, and one being started again is back sooner.
const WRONG_ROM_AFTER: Duration = Duration::from_secs(10);
/// A failure this soon after the last is one of a run, and a run longer than `MOST_FAULTS`
/// ends the session: joining again does not mend whatever fails that often.
const FAULT_WINDOW: Duration = Duration::from_secs(10);
const MOST_FAULTS: u32 = 3;
/// The game's chat says how long is left to join again in, in steps of this many seconds.
const COUNTDOWN_STEP: u64 = 10;
const BOOT_TIMEOUT: Duration = Duration::from_secs(60);
const BOOT_POLL_INTERVAL: Duration = Duration::from_millis(250);
/// How long the game is looked for only in the memory the emulator has in use, and how long
/// between the searches of all its memory after that: see `Search`. A game boots well within
/// this, so one that starts with its bridge is found the cheap way; only a game long running
/// whose code Windows has taken out of memory waits this long and pays for a full search.
const FULL_SEARCH_EVERY: Duration = Duration::from_secs(20);
/// A game whose mailbox has been unmarked this long where it was found is looked for elsewhere
/// in the emulator's memory, where the emulator may have loaded it again: longer than a reset
/// leaves it unmarked. One whose memory there cannot be read is looked for at once, and one
/// whose frames stand still once its player is taken for away (`STOPPED_AFTER`).
const LOOK_ELSEWHERE_AFTER: Duration = Duration::from_secs(2);
/// How often it is looked for meanwhile, as long as it is not running: each look reads all
/// the memory the emulator has in use, which holds the session up for a moment, and the
/// emulator's menu may be open for minutes. While the game is still where it was, marked and
/// standing still, as behind that menu, each wait is twice the last, up to `LOOK_AGAIN_MOST`;
/// and that is the wait for a game the player was told is the wrong ROM.
const LOOK_AGAIN_EVERY: Duration = Duration::from_secs(5);
const LOOK_AGAIN_MOST: Duration = Duration::from_secs(60);
/// How long a game whose memory cannot be read is looked for, in an emulator that runs on,
/// before the session ends as for a game closed: as long as a server is waited for, and long
/// enough to load the game again from the emulator's menu.
const FIND_AGAIN_FOR: Duration = REJOIN_FOR;

/// What a session needs: the multiplayer ROM's bytes, to find the game in the emulator's
/// memory, the emulator's process, and the server to join.
#[derive(Clone, Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent on/off preferences of the player's, each its own switch"
)]
pub struct Options {
    pub rom: Vec<u8>,
    pub pid: u32,
    pub server: SocketAddr,
    /// What the player gave as the server, if it was a name: looked up again each time the
    /// bridge joins again, as a home connection's address changes and the name follows it.
    /// None keeps to `server`.
    pub server_name: Option<String>,
    /// The key the server must have, from a join code or an earlier join; none joins whatever
    /// answers at the address. Either way the server joined first is the only one joined
    /// again.
    pub server_key: Option<PublicKey>,
    pub password: String,
    /// The name the player chose; empty leaves it to the server, which makes one up.
    pub name: String,
    /// The outfit the player chose; none leaves it to the server, which gives one by number.
    pub outfit: Option<Outfit>,
    /// The host's own password, which makes this player the host; empty for everyone else.
    pub host_password: String,
    /// The character whose key opens the chat in the game, where the player then types a
    /// line; none leaves the chat to the panel or the console, and the keyboard unread unless
    /// `map_key` names a key.
    pub chat_key: Option<char>,
    /// How many seconds the game shows the chat's rows after the newest arrived. Timed by
    /// the bridge, in real time: the game's own rate varies with the emulator.
    pub chat_seconds: u8,
    /// How many of the chat's rows the game shows at once as lines arrive, from
    /// `typing::CHAT_LINES_MIN` to `typing::DEFAULT_CHAT_LINES`, all of them; opening the chat
    /// shows all whatever this is.
    pub chat_lines: u8,
    /// Whether the mouse resting on the game's chat shows it, as opening it does.
    pub chat_on_hover: bool,
    /// How large the game draws the chat.
    pub chat_size: ChatSize,
    /// Whether the game shows the minimap of the walls about Mario and the players near him
    /// (`crate::minimap`) when the session begins.
    pub minimap: bool,
    /// The key that shows or hides the minimap while the game's window is in front and the
    /// chat is closed, as `/map` does; none leaves that to `/map`.
    pub map_key: Option<char>,
    /// Whether the game shows the others' health after their names when the session begins;
    /// `/health` turns it on and off.
    pub health: bool,
    /// Whether the game shows the session's timer and everyone's stars, in the list of
    /// players and after the others' names, when the session begins; `/timer show` and
    /// `/timer hide` turn them on and off.
    pub timer: bool,
    /// The port on 127.0.0.1 a bot may connect to, to play this game (`crate::bots`); none
    /// opens none.
    pub bot_port: Option<u16>,
    /// The save of the server's own that the game was started with, by its number, where the
    /// server keeps the save its players play (`Connection::ask`); none where the game plays
    /// the player's own. Said at every join, as the server lets in only a game that plays
    /// the save its session wants.
    pub save: Option<u64>,
}

/// What the player is told of a host password the server could never be given.
const HOST_PASSWORD_UNSENDABLE: &str = "The host password may hold only plain characters \
    (letters, digits, punctuation and spaces), up to 64 of them";
const _: () = assert!(b3313_protocol::MAX_HOST_PASSWORD_LENGTH == 64);

impl Options {
    /// Refuses options the session could not be played with, before anything is started.
    ///
    /// # Errors
    /// Fails for a host password the server can never be told, which would make this player
    /// the host of nothing: one of characters other than printable ASCII, or too long.
    fn check(&self) -> io::Result<()> {
        let password = &self.host_password;
        let is_printable = password.bytes().all(|byte| (0x20..=0x7E).contains(&byte));
        if password.len() > b3313_protocol::MAX_HOST_PASSWORD_LENGTH || !is_printable {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                HOST_PASSWORD_UNSENDABLE,
            ));
        }
        Ok(())
    }

    /// What the bridge joins with, its game being the version numbered `game`.
    const fn playing(&self, game: u8) -> Playing {
        Playing {
            game,
            claim: Claim::of(Terms { save: self.save }),
        }
    }
}

/// What a session reports as it goes.
#[derive(Clone, Debug)]
pub enum Event {
    /// The emulator is open but its game has not started yet.
    WaitingForGame,
    /// The game is running; joining the server.
    Joining,
    /// In the session, as this player. Again after `Reconnecting`, and not always as the same.
    Joined(PlayerId),
    /// The key of the server joined, said once, after the first `Joined`: what whoever keeps
    /// the player's servers knows this one by from now on.
    Server(PublicKey),
    /// The server went silent, or is being started again; joining it again, for this long
    /// at most.
    Reconnecting(Duration),
    /// In the session, but the game running is not one this bridge can show it in: it marked
    /// itself with this mailbox version, or with none. Said once; `describe_wrong_rom`
    /// puts it in words.
    WrongRom(Option<u32>),
    /// The local player hit another.
    Hit(PlayerId, HitKind),
    /// Another player hit the local one.
    HitBy(PlayerId, HitKind),
    /// How the link went over the last few seconds.
    Link(Box<LinkReport>),
    /// Everyone in the session, with their roles and names, whenever the server sends it.
    Roster(Vec<RosterEntry>),
    /// The outfit the player wears as their own, as the roster that follows lists it: said only
    /// while no game played may dress them in another, as a seeker's orange, and no outfit
    /// asked for (`Input::Wear`) is still to be listed. Whoever keeps the player's outfit for
    /// the next session learns from it of one chosen by /color in the game.
    OwnOutfit(Outfit),
    /// A line of chat: from a player, with their name, or from the server itself.
    Said {
        from: Option<PlayerId>,
        name: String,
        text: String,
    },
    /// What became of the bot API: where a bot may connect, or why none can, and a bot
    /// connecting and leaving.
    Bot(BotNotice),
    /// What the session allows, each time the server says it is other than the bridge knew:
    /// everything is until the server says otherwise. The bridge obeys it itself; whoever
    /// shows the session only learns of it.
    Rules(Rules),
    /// The game's memory can no longer be read where it was found, though its emulator runs:
    /// the emulator closed the game, or is loading it again. The bridge looks for it there,
    /// with the player away to the others meanwhile. `LOOKING_FOR_GAME` puts it in words.
    LookingForGame,
    /// The game was found running again, where it was or elsewhere in the emulator's memory,
    /// and is back in the session as after a reset. `GAME_FOUND` puts it in words.
    GameFound,
    /// The player's Mario is in this level and area, said when he comes to be in another:
    /// for a record of where a session went, which a report of a problem wants.
    Place { level: i16, area: u8 },
}

/// What `Event::LookingForGame` means for the player.
pub const LOOKING_FOR_GAME: &str = "The game is no longer where it was in the emulator's memory, \
    as when the emulator closes it or loads it again: looking for it, with you away to the others \
    until it is found";
/// What `Event::GameFound` means for the player.
pub const GAME_FOUND: &str = "Found the game again in the emulator: back in the session";

/// What `Event::WrongRom` means for the player, and what to do about it.
#[must_use]
pub fn describe_wrong_rom(found: Option<u32>) -> String {
    match found {
        Some(version) => format!(
            "The game running is built for another version of this program (its mailbox is \
             version {version}, and this one's is {}), so the session cannot be shown in it. \
             {} Or start the ROM this version built.",
            crate::mailbox::VERSION,
            crate::join::SET_UP
        ),
        None => "The game running is not the multiplayer ROM, so the session cannot be shown \
                 in it. Start the multiplayer ROM."
            .to_owned(),
    }
}

/// Why a session ended, once it had joined.
#[derive(Debug)]
pub enum End {
    /// Asked to stop, as by the panel's Leave or Ctrl+C at the command line.
    Left,
    GameClosed(io::Error),
    /// The emulator now runs another game than the session plays: another version of B3313,
    /// or another build, loaded in place of the one joined with.
    OtherGame,
    /// The server went silent, and stayed so for as long as the bridge tried to join again.
    ServerSilent,
    Removed(RemoveReason),
    /// The server was there again but would not have this player back.
    Refused(io::Error),
    /// The network failed again each time the bridge had joined again, with the game still
    /// running.
    NetworkFailing(io::Error),
}

/// The most characters in the few words that say how a session stands, where there is room
/// for no more: the panel's sidebar shows them on every page, in a box they must not run
/// out of.
pub const HEADLINE_MOST: usize = 20;

impl End {
    /// What happened, in at most `HEADLINE_MOST` characters; `describe` says it in full.
    #[must_use]
    pub const fn headline(&self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::GameClosed(_) => "Game closed",
            Self::OtherGame => "Other game started",
            Self::ServerSilent => "Server went silent",
            Self::Removed(RemoveReason::Kicked) => "Removed",
            Self::Removed(RemoveReason::Banned) => "Banned",
            Self::Removed(RemoveReason::Ended) => "Session ended",
            Self::Removed(RemoveReason::Restarting) => "Server restarting",
            Self::Refused(_) => "Could not rejoin",
            Self::NetworkFailing(_) => "Connection failing",
        }
    }

    /// What it means for the player, in a sentence.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::Left => "You left the session.".to_owned(),
            // What the system said of it is `detail`: long, and the same whenever a game closes.
            Self::GameClosed(_) => "The game closed.".to_owned(),
            Self::OtherGame => "The emulator started another game than the one this session \
                                plays. Join again to play it."
                .to_owned(),
            Self::ServerSilent => "The server stopped answering.".to_owned(),
            // Not "the host": a moderator may remove a player, and the server's owner, who
            // need not be playing, may end a session.
            Self::Removed(RemoveReason::Kicked) => "You were removed from the session.".to_owned(),
            Self::Removed(RemoveReason::Banned) => "You were banned from the session.".to_owned(),
            Self::Removed(RemoveReason::Ended) => "The session was ended.".to_owned(),
            // Only a bridge that could not join again ends on this; one that can, does.
            Self::Removed(RemoveReason::Restarting) => "The server is starting again.".to_owned(),
            Self::Refused(error) => format!("Could not join the session again: {error}."),
            Self::NetworkFailing(error) => format!("The connection kept failing: {error}."),
        }
    }

    /// Whether the player chose this ending or expects it, so that it is no failure: leaving,
    /// closing the game, or the session ended for everyone.
    #[must_use]
    pub const fn is_expected(&self) -> bool {
        matches!(
            self,
            Self::Left | Self::GameClosed(_) | Self::Removed(RemoveReason::Ended)
        )
    }

    /// Whether `headline` is one of an ending `is_expected` takes, for what reports only that.
    #[must_use]
    pub fn is_expected_headline(headline: &str) -> bool {
        let expected = [
            Self::Left,
            Self::GameClosed(io::Error::other("")),
            Self::Removed(RemoveReason::Ended),
        ];
        expected.iter().any(|end| end.headline() == headline)
    }

    /// What the system said when the game could no longer be reached, for whoever wants to
    /// know more than that it closed.
    #[must_use]
    pub fn detail(&self) -> Option<String> {
        match self {
            Self::GameClosed(error) => Some(error.to_string()),
            Self::Left
            | Self::OtherGame
            | Self::ServerSilent
            | Self::Removed(_)
            | Self::Refused(_)
            | Self::NetworkFailing(_) => None,
        }
    }
}

/// What the player does in the session from outside the game.
#[derive(Clone, Debug)]
pub enum Input {
    /// A line typed for the chat.
    Say(String),
    /// An outfit chosen to wear from now on.
    Wear(Outfit),
}

/// Runs a session until it ends or `stop` is set, reporting to `events` as it goes. What the
/// player types for the chat, and the outfits they choose, come in on `input`.
///
/// # Errors
/// Fails before joining: the options cannot be played with, the emulator cannot be opened, the
/// game is not found in it in time, or the server cannot be joined, as with a wrong password.
pub fn run(
    options: &Options,
    stop: &AtomicBool,
    input: &Receiver<Input>,
    mut events: impl FnMut(Event),
) -> io::Result<End> {
    options.check()?;
    let process = Process::open(options.pid)?;
    let Some(ram) = attach_when_running(&process, &options.rom, stop, &mut events)? else {
        return Ok(End::Left);
    };
    let mut mailbox = Mailbox::new(ram);
    events(Event::Joining);
    // The version the session plays, which a game found again must be.
    let game = mailbox.game()?;
    let Some(mut connection) = join_first(options, stop, game, &mut events)? else {
        return Ok(End::Left);
    };
    let mut session = Session::new(Instant::now());
    session.game = game;
    let mut people = People::new(options);
    let (mut keyboard, mut pointer) = player_devices(options);
    let mut assist = assist_for(options, &mut events);
    let mut minimap = Minimap::new(options.minimap);
    let mut faults = Faults::default();
    let mut lookout = Lookout::default();
    let end = loop {
        if stop.load(Ordering::Relaxed) {
            break End::Left;
        }
        let now = Instant::now();
        let over_chat = take_player_input(
            (keyboard.as_mut(), pointer.as_mut()),
            &mut people,
            &mut connection,
            session.play.is_playing(),
            now,
        );
        let stepped = people
            .send(&mut connection, input, now)
            .and_then(|()| {
                session.step(
                    &mailbox,
                    &mut connection,
                    now,
                    &mut people,
                    &mut events,
                    over_chat,
                )
            })
            .and_then(|removed| {
                // They have nothing to do without the game, which is looked for meanwhile.
                if removed.is_none() && lookout.can_read_game() {
                    let link = (&mailbox, &mut connection, &mut people);
                    helpers_turn(&session, (&mut assist, &mut minimap), link, &mut events)?;
                }
                Ok(removed)
            });
        let is_lost = match stepped {
            Err(error) if is_other_game(&error) => break End::OtherGame,
            // The game's memory or the network failed. With the game still there to read, it
            // was the network, as when Wi-Fi drops: the way back is to join again. With the
            // game gone from where it was, `see_to_game` sees to it.
            Err(_) if mailbox.is_ready().is_err() => false,
            // Unless it fails again as soon as it has joined again, over and over: that is
            // no network coming back. The game is still there, and is told the session is over.
            Err(error) if faults.is_one_too_many(now) => break End::NetworkFailing(error),
            Err(_) | Ok(Some(RemoveReason::Restarting)) => true,
            Ok(Some(reason)) => break End::Removed(reason),
            Ok(None) => !connection.is_server_alive(now),
        };
        if let Err(end) = see_to_game(
            &process,
            (&options.rom, game),
            &mut mailbox,
            (&mut session, &mut lookout),
            now,
            &mut events,
        ) {
            break end;
        }
        if is_lost {
            let mut link = Link {
                connection: &mut connection,
                session: &mut session,
                people: &mut people,
            };
            let game_kept = (&mut mailbox, &mut lookout);
            if let Err(end) = rejoin(options, stop, game_kept, &mut link, &mut events) {
                break end;
            }
            // A key tapped meanwhile must not open the chat now.
            if let Some(keyboard) = &mut keyboard {
                keyboard.look_afresh();
            }
            continue;
        }
        if let Some(report) = connection.report_if_due(now) {
            events(Event::Link(Box::new(report)));
        }
    };
    connection.leave();
    // A game that closed has nothing left to clear, nor has the memory where one was before
    // the emulator started another.
    if !matches!(end, End::GameClosed(_) | End::OtherGame) {
        let size = people.chat_size();
        let _ = leave_game(
            &mailbox,
            &mut session.shown,
            &end,
            people.holds_keys(),
            size,
        );
    }
    Ok(end)
}

/// Joins the server as at first, with the game the version numbered `game`, and says who the
/// player is there and which server it is. None if asked to stop before it answered.
fn join_first(
    options: &Options,
    stop: &AtomicBool,
    game: u8,
    events: &mut impl FnMut(Event),
) -> io::Result<Option<Connection>> {
    let joined = Connection::join_unless(
        (options.server, options.server_key),
        &options.password,
        options.playing(game),
        JOIN_TIMEOUT,
        &mut || !stop.load(Ordering::Relaxed),
    );
    match joined {
        Ok(connection) => {
            events(Event::Joined(connection.player()));
            events(Event::Server(connection.server_key()));
            Ok(Some(connection))
        }
        Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(None),
        Err(error) => Err(error),
    }
}

/// The player's travels and bot, with the bot API open if they let one play, and a bot's
/// pictures refused where the game's program keeps none to read.
fn assist_for(options: &Options, events: &mut impl FnMut(Event)) -> Assist {
    Assist::new(options.bot_port, &mut |notice| events(Event::Bot(notice)))
        .keeping_no_picture(crate::recomp::runs_as(options.pid))
}

/// What the session reads of the player at the PC: the keyboard, for a player who types in the
/// game or has a key for the minimap, and the mouse, for one who asked for the chat to show
/// under it.
fn player_devices(options: &Options) -> (Option<Keyboard<SystemKeys>>, Option<SystemPointer>) {
    // On Linux, none without an X server to ask, as on a Wayland desktop without XWayland:
    // the panel's or the console's chat is all there is then.
    let keyboard = (options.chat_key.is_some() || options.map_key.is_some())
        .then(|| SystemKeys::open(options.pid))
        .flatten()
        .map(|keys| Keyboard::new(keys, options.chat_key).with_map_key(options.map_key));
    let pointer = options
        .chat_on_hover
        .then(|| SystemPointer::open(options.pid))
        .flatten();
    (keyboard, pointer)
}

/// Gives the player's travels and bot, and the minimap, their turn after the session's.
fn helpers_turn<M: ProcessMemory>(
    session: &Session,
    (assist, minimap): (&mut Assist, &mut Minimap),
    (mailbox, connection, people): (&Mailbox<M>, &mut Connection, &mut People),
    events: &mut impl FnMut(Event),
) -> io::Result<()> {
    let mut notices = |notice| events(Event::Bot(notice));
    // Travel steers and warps only a game that runs: not one paused, where a warp would leave
    // the pause menu over the next level.
    let running = (&session.interpolator, session.play == Play::Running);
    assist.turn(mailbox, connection, people, running, &mut notices)?;
    let drawn = (&session.interpolator, session.play.is_playing());
    minimap.turn(mailbox, people, connection.player(), drawn)
}

/// Takes what the player does at the PC for the game: the keys typed into its chat, if the
/// keyboard is read, and whether the pointer rests on its chat, if that is looked at, which is
/// returned.
fn take_player_input(
    (keyboard, pointer): (
        Option<&mut Keyboard<SystemKeys>>,
        Option<&mut SystemPointer>,
    ),
    people: &mut People,
    connection: &mut Connection,
    playing: bool,
    now: Instant,
) -> bool {
    if let Some(keyboard) = keyboard {
        let keys = keyboard.poll(people.is_typing(), now);
        let keys = keyboard.has_keyboard().then_some(keys.as_slice());
        let held = keyboard.is_settling(now);
        people.take_keys(keys, held, playing, connection, now);
    }
    pointer.is_some_and(|pointer| pointer.is_over_chat(people.chat_size(), now))
}

/// The session's failures that were taken for the network's and answered by joining again.
#[derive(Debug, Default)]
struct Faults {
    /// How many came each within `FAULT_WINDOW` of the one before, and when the last did.
    running: u32,
    last: Option<Instant>,
}

impl Faults {
    /// Notes a failure at `now`, and says whether it is one more than joining again is
    /// tried for: the fourth in a row, each soon after the last.
    fn is_one_too_many(&mut self, now: Instant) -> bool {
        let is_soon = self
            .last
            .is_some_and(|last| now.saturating_duration_since(last) < FAULT_WINDOW);
        self.running = if is_soon { self.running + 1 } else { 1 };
        self.last = Some(now);
        self.running > MOST_FAULTS
    }
}

/// Why a session's step stopped short: the game was started again where it was as another
/// version of B3313 than the session plays, as from the emulator's menu, and nothing of the
/// session is to be written into it.
#[derive(Debug)]
struct OtherGameStarted;

impl std::fmt::Display for OtherGameStarted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the emulator started another version of B3313 than the session plays")
    }
}

impl std::error::Error for OtherGameStarted {}

fn other_game_started() -> io::Error {
    io::Error::other(OtherGameStarted)
}

fn is_other_game(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(<dyn std::error::Error + Send + Sync>::is::<OtherGameStarted>)
}

/// A session's hold on its server, and what it keeps of it, for `rejoin` to make anew.
struct Link<'a> {
    connection: &'a mut Connection,
    session: &'a mut Session,
    people: &'a mut People,
}

/// Joins the server again, after it went silent or said it is being started again, for as
/// long as `REJOIN_FOR`. Meanwhile the game plays on alone: the other players fade out of it,
/// its objects run as they would without a session, and a row of chat says why.
///
/// The player may come back under another number, and the server may be a new one that knows
/// nothing of the session: so the bridge introduces its player again, and offers the world
/// the session had, which every game in it was made with.
///
/// The game is the session's, where `mailbox` was last found, and `lookout` what is kept of it
/// while it is looked for elsewhere: the emulator may load it again while the server is away.
///
/// Fails with how the session ended instead, if it did.
fn rejoin<M: ProcessMemory>(
    options: &Options,
    stop: &AtomicBool,
    (mailbox, lookout): (&mut Mailbox<'_, M>, &mut Lookout),
    link: &mut Link<'_>,
    events: &mut impl FnMut(Event),
) -> Result<(), End> {
    events(Event::Reconnecting(REJOIN_FOR));
    events(Event::Roster(Vec::new()));
    let me = link.connection.player();
    // Only the server that was joined is joined again: what answers at its address now may
    // be another, and the session's world and progress would not be this one's.
    let server_key = link.connection.server_key();
    // And as the version the session plays: a game started again as another ends it.
    let game = link.session.game;
    let mut server = options.server;
    link.people.lose_link();
    let deadline = Instant::now() + REJOIN_FOR;
    // The last refusal that may not last, to say why if the time runs out.
    let mut refused = None;
    let mut said_full = false;
    let joined = loop {
        if stop.load(Ordering::Relaxed) {
            return Err(End::Left);
        }
        let now = Instant::now();
        tend_alone(&options.rom, (mailbox, lookout), link, me, deadline, events)?;
        // To a server that is there again but still has this player down as here: so their
        // place is free, and their name and role kept for them, when they ask again. One that
        // started again ignores it.
        link.connection.leave_to_return();
        // The name may lead elsewhere by now, as when the server's router started again
        // with a new address. Following it unasked is safe because the key is checked. A
        // lookup that fails or takes too long leaves the address last known.
        if let Some(name) = &options.server_name {
            server = resolve_within(name, REJOIN_PAUSE).unwrap_or(server);
        }
        // The game goes on alone while the server is waited for, and is seen to as it is
        // between two tries.
        let mut ended = None;
        let attempt = Connection::join_unless(
            (server, Some(server_key)),
            &options.password,
            options.playing(game),
            REJOIN_ATTEMPT.min(deadline.saturating_duration_since(Instant::now())),
            &mut || {
                if stop.load(Ordering::Relaxed) {
                    return false;
                }
                let game_kept = (&mut *mailbox, &mut *lookout);
                match tend_alone(&options.rom, game_kept, link, me, deadline, events) {
                    Ok(()) => true,
                    Err(end) => {
                        ended = Some(end);
                        false
                    }
                }
            },
        );
        if let Some(end) = ended {
            return Err(end);
        }
        match attempt {
            Ok(joined) => break joined,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return Err(End::Left),
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {}
            // No network to ask over, which may come back: said at once, where a silent
            // server is waited out, so the wait between two tries is made here.
            Err(error) if is_no_network(&error) => {
                thread::sleep(REJOIN_PAUSE.saturating_sub(now.elapsed()));
            }
            // Most often the player's own place, still taken until the server hears they have
            // gone, which the next try tells it.
            Err(error) if is_session_full(&error) => {
                if !std::mem::replace(&mut said_full, true) {
                    link.people
                        .say_here("The session is full for now: trying to join again.");
                }
                refused = Some(error);
                thread::sleep(REJOIN_PAUSE.saturating_sub(now.elapsed()));
            }
            // Said outside the handshake, by the server or by anyone who can send from its
            // address: not believed until the time runs out.
            Err(error) if is_unproven_refusal(&error) => {
                refused = Some(error);
                thread::sleep(REJOIN_PAUSE.saturating_sub(now.elapsed()));
            }
            // Another server at the address, one that now wants another save played, or a
            // session that now plays another game.
            Err(error) => return Err(End::Refused(error)),
        }
        if Instant::now() >= deadline {
            return Err(refused.map_or(End::ServerSilent, End::Refused));
        }
    };
    let mut joined = joined;
    // The coins collected as the server went silent, which it never had.
    joined.carry_coins_from(link.connection);
    // Who the player was there, which only this bridge can show: a server that still keeps
    // their name and role gives them back. A server started again knows nobody, and the
    // player joins it as anyone does.
    joined.come_back_from(link.connection);
    *link.connection = joined;
    link.session.start_again(Instant::now());
    link.people.rejoined();
    events(Event::Joined(link.connection.player()));
    Ok(())
}

/// The seconds left until `deadline` at `now`, as the game's chat says them: rounded up to
/// the ten seconds, often enough to be believed, and not a row a second.
fn time_left(deadline: Instant, now: Instant) -> u64 {
    let left = deadline.saturating_duration_since(now).as_secs();
    left.div_ceil(COUNTDOWN_STEP) * COUNTDOWN_STEP
}

/// Keeps the game going alone while its server is joined again (`play_alone`), and sees to it
/// as the session's own loop does when it is no longer where it was (`see_to_game`): the
/// emulator may be loading it again, which may take longer than a try to join.
fn tend_alone<M: ProcessMemory>(
    rom: &[u8],
    (mailbox, lookout): (&mut Mailbox<'_, M>, &mut Lookout),
    link: &mut Link<'_>,
    me: PlayerId,
    deadline: Instant,
    events: &mut impl FnMut(Event),
) -> Result<(), End> {
    let now = Instant::now();
    match play_alone(mailbox, link, me, time_left(deadline, now), now) {
        Err(error) if is_other_game(&error) => return Err(End::OtherGame),
        // Memory that can no longer be read or written is seen to next, as an emulator that
        // closed, or a game to look for elsewhere.
        Ok(()) | Err(_) => {}
    }
    let memory = mailbox.ram().memory();
    let game = link.session.game;
    see_to_game(
        memory,
        (rom, game),
        mailbox,
        (link.session, lookout),
        now,
        events,
    )
}

/// Keeps a game going with no server: nobody else in it, every object its own to run, the
/// coins its Mario collects kept for the server, the bridge's lease kept up, and the chat's
/// rows shown, among them the one that says why and the one that says how many seconds are
/// `left` to join again in.
fn play_alone<M: ProcessMemory>(
    mailbox: &Mailbox<M>,
    link: &mut Link<'_>,
    me: PlayerId,
    left: u64,
    now: Instant,
) -> io::Result<()> {
    let ready = mailbox.is_ready();
    if !ready.as_ref().is_ok_and(|&ready| ready) {
        // Started again, or gone from where it was: once it is back, the session's next step
        // takes it for a game started again.
        link.session.unready_since.get_or_insert(now);
        return ready.map(|_| ());
    }
    link.session.refuse_other_game(mailbox)?;
    // Noted as the session's step notes them, so that a game that runs on is not looked for
    // elsewhere (`Session::may_have_moved`).
    link.session.is_game_stopped(mailbox, now)?;
    link.people.tell_time_left(mailbox, left, now)?;
    clear_all(mailbox, &mut link.session.shown)?;
    mailbox.run_every_object()?;
    // The game's ring holds only its last few coins: those beyond would be lost by the time
    // the server is back (`Connection::carry_coins_from`).
    link.session
        .objects
        .collect_coins(mailbox, link.connection)?;
    mailbox.renew_lease()?;
    link.people.show(mailbox, me, now, false)
}

/// Takes the session out of a game that goes on without it: other players must not stay frozen
/// there, nor its chat on the screen, nor its objects waiting on games that no longer say what
/// they do. A player who did not choose to leave is told in the game why the others are gone.
/// `keys_held` says the keys were the chat's as the session ended, and may still be down, and
/// `size` is the chat text's.
fn leave_game<M: ProcessMemory>(
    mailbox: &Mailbox<M>,
    shown: &mut ShownPlayers,
    end: &End,
    keys_held: bool,
    size: ChatSize,
) -> io::Result<()> {
    if !mailbox.is_ready()? {
        return Ok(());
    }
    clear_all(mailbox, shown)?;
    let parting = match end {
        End::Left | End::GameClosed(_) | End::OtherGame => Vec::new(),
        End::ServerSilent | End::Removed(_) | End::Refused(_) | End::NetworkFailing(_) => {
            text::rows(&format!("- {}", end.describe()), size)
        }
    };
    mailbox.end_session(&parting, keys_held, size)
}

/// Attaches as soon as the game is running, so a session can start with the emulator. None if
/// asked to stop while waiting.
fn attach_when_running<'a>(
    process: &'a Process,
    rom: &[u8],
    stop: &AtomicBool,
    events: &mut impl FnMut(Event),
) -> io::Result<Option<N64Ram<'a, Process>>> {
    let deadline = Instant::now() + BOOT_TIMEOUT;
    let mut full_search_due = Instant::now() + FULL_SEARCH_EVERY;
    let mut waiting_said = false;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        // Said at once: an emulator that has closed reads as one whose game has not started,
        // and would be waited on until the time for that ran out.
        if process.has_exited() {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the emulator closed before its game had started",
            ));
        }
        let search = if Instant::now() >= full_search_due {
            full_search_due = Instant::now() + FULL_SEARCH_EVERY;
            Search::Everything
        } else {
            Search::InUse
        };
        match attach(process, rom, search) {
            // The game's code is not in memory, or not running, until the emulator has booted it.
            Err(error) if error.kind() == io::ErrorKind::NotFound && Instant::now() < deadline => {
                // Found where the emulator works, but paused, or behind its menu: searching
                // all its memory finds nothing more, and leaves it holding 1.5 GB for good.
                if crate::ram::found_not_running(&error) {
                    full_search_due = Instant::now() + FULL_SEARCH_EVERY;
                }
                if !waiting_said {
                    events(Event::WaitingForGame);
                    waiting_said = true;
                }
                thread::sleep(BOOT_POLL_INTERVAL);
            }
            result => return result.map(Some),
        }
    }
}

/// When a game that is not running where it was found is looked for elsewhere, and what the
/// player has been told of it.
#[derive(Debug, Default)]
struct Lookout {
    /// When it may next be looked for; none for at once.
    next: Option<Instant>,
    /// Since when its memory could not be read where it was found, and what the system said
    /// the first time: what the player is told if it is never found again.
    unreadable: Option<(Instant, io::Error)>,
    /// Whether the player was told it is being looked for.
    told: bool,
    /// What the last look read of each copy elsewhere, for the next to tell which runs.
    timers: TimersSeen,
    /// The wait after the last look, while the game it looked for stood still where it was.
    backed_off: Option<Duration>,
}

/// How a game looked for elsewhere was left where it was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Left {
    /// Its memory cannot be read: the emulator closed it, or is loading it again.
    Unreadable,
    /// Not marked as a game of this mailbox: started again, and soon marked again, or
    /// another game in its place.
    Unmarked,
    /// Not marked, for so long that the player was told it is the wrong ROM.
    WrongRom,
    /// Marked, and not running: paused, or behind the emulator's menu.
    StandingStill,
}

impl Lookout {
    /// Whether the game's memory could be read where it was found, when last tried.
    const fn can_read_game(&self) -> bool {
        self.unreadable.is_none()
    }

    /// How long to wait after a look made now for a game `left` as it is: see
    /// `LOOK_AGAIN_EVERY`.
    fn wait_after_look(&mut self, left: Left) -> Duration {
        let wait = match left {
            Left::StandingStill => {
                (self.backed_off).map_or(LOOK_AGAIN_EVERY, |wait| (wait * 2).min(LOOK_AGAIN_MOST))
            }
            Left::WrongRom => LOOK_AGAIN_MOST,
            Left::Unreadable | Left::Unmarked => LOOK_AGAIN_EVERY,
        };
        self.backed_off = (left == Left::StandingStill).then_some(wait);
        wait
    }
}

/// Sees to a game that has not run where it was found: ends the session for one whose emulator
/// closed, or whose memory cannot be read for `FIND_AGAIN_FOR`, and looks for it elsewhere in
/// the emulator's memory, moving `mailbox` there when it is found running as the session's
/// `game`. `rom` is the game's, to know its code by. A game found running as another ends the
/// session: it would be shown players and objects of a game it is not.
fn see_to_game<M: ProcessMemory>(
    memory: &M,
    (rom, game): (&[u8], u8),
    mailbox: &mut Mailbox<'_, M>,
    (session, lookout): (&mut Session, &mut Lookout),
    now: Instant,
    events: &mut impl FnMut(Event),
) -> Result<(), End> {
    // As the session's step read it this turn, if it did.
    let left = match session
        .readiness
        .take()
        .unwrap_or_else(|| mailbox.is_ready())
    {
        Err(error) => {
            if memory.has_exited() {
                return Err(End::GameClosed(error));
            }
            let (since, first) = lookout.unreadable.take().unwrap_or((now, error));
            if now.saturating_duration_since(since) >= FIND_AGAIN_FOR {
                return Err(End::GameClosed(first));
            }
            lookout.unreadable = Some((since, first));
            if !lookout.told {
                lookout.told = true;
                events(Event::LookingForGame);
            }
            Left::Unreadable
        }
        Ok(ready) => {
            lookout.unreadable = None;
            match (ready, session.said_wrong_rom) {
                (true, _) => Left::StandingStill,
                (false, false) => Left::Unmarked,
                (false, true) => Left::WrongRom,
            }
        }
    };
    // Back where it was, as after a reset, or never gone.
    if lookout.can_read_game() && !session.may_have_moved(now) {
        if lookout.told {
            events(Event::GameFound);
        }
        *lookout = Lookout::default();
        return Ok(());
    }
    if lookout.next.is_some_and(|next| now < next) {
        return Ok(());
    }
    lookout.next = Some(now + lookout.wait_after_look(left));
    // The ROM was searched for once already, so it is long enough to be searched for again.
    let left_at = mailbox.ram().base();
    let found = crate::ram::find_moved(memory, rom, left_at, &mut lookout.timers);
    let Some(base) = found.ok().flatten() else {
        return Ok(());
    };
    match Mailbox::new(N64Ram::new(memory, base)).game() {
        Ok(found) if found == game => {}
        Ok(_) => return Err(End::OtherGame),
        // Gone again as soon as it was found: looked for again at the next look.
        Err(_) => return Ok(()),
    }
    mailbox.move_to(base);
    session.game_moved(now);
    *lookout = Lookout::default();
    events(Event::GameFound);
    Ok(())
}

/// Where the bridge is in the game's two hit rings. Both start from the game's counts when the
/// bridge first finds the mailbox ready, so hits from before it attached are not replayed.
#[derive(Default)]
struct HitRings {
    out_seen: Option<u32>,
    in_count: Option<u32>,
}

/// How the game was when the local player was last sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Play {
    /// With no Mario, at a menu.
    Away,
    /// With a Mario, and the chat on its screen, who has not moved on since: paused, or
    /// stopped. His last state stays published, as it does after the game goes to a menu.
    Still,
    /// With a Mario who published anew.
    Running,
}

impl Play {
    /// Whether the game has a Mario, and with him the chat on its screen.
    fn is_playing(self) -> bool {
        self != Self::Away
    }
}

/// What a session keeps from one step to the next.
struct Session {
    /// The version of B3313 the session plays, as `b3313_protocol::game` numbers them, or 0
    /// if it is not known: a game started again as another is none of the session's.
    game: u8,
    /// Whether the game was ready to be written into, as this turn's step read it, for
    /// `see_to_game` to take rather than read it again.
    readiness: Option<io::Result<bool>>,
    shown: ShownPlayers,
    interpolator: Interpolator,
    has_session_world: bool,
    /// The world the session last gave this game, which every game in it was made with. A
    /// bridge that joins again offers it, so a server that started again takes up the same.
    world: Option<Box<WorldInputs>>,
    last_offer: Option<Instant>,
    sends: Schedule,
    frames: Schedule,
    rings: HitRings,
    objects: ObjectSync,
    progress: ProgressSync,
    stars: StarWatch,
    /// How the game was when the local player was last sent.
    play: Play,
    /// The count of its Mario's publishings the game last showed, and for how many send
    /// slots it has stood still: see `is_game_running`.
    published: Option<u32>,
    slots_unpublished: u32,
    /// The game's count of frames run as last read, and since when it has been that: see
    /// `is_game_stopped`.
    frames_run: Option<(u32, Instant)>,
    /// Since when the game has not been one to write into, and whether the player has been
    /// told that it is the wrong game.
    unready_since: Option<Instant>,
    said_wrong_rom: bool,
    /// The level and area the player was last said to be in.
    place: Option<(i16, u8)>,
    /// The local Mario as the game last published him, from whom the names over the others go
    /// to the nearest, the order of them the game was last given, and the round trip.
    here: Option<PlayerState>,
    names_told: NamesTold,
    ping_told: PingTold,
    /// The local Mario's health and the deaths counted of him, which each state sent carries.
    vitals: OwnVitals,
}

/// The level and area `state` is in, if that is not where the player was last said to be,
/// which is then remembered in `said`: what `Event::Place` is made of, once for each change.
fn place_if_new(said: &mut Option<(i16, u8)>, state: &PlayerState) -> Option<(i16, u8)> {
    let Whereabouts { level, area, .. } = Whereabouts::of(state);
    let place = Some((level, area));
    (*said != place).then(|| {
        *said = place;
        (level, area)
    })
}

impl Session {
    fn new(now: Instant) -> Self {
        Self {
            game: 0,
            readiness: None,
            world: None,
            play: Play::Away,
            published: None,
            slots_unpublished: 0,
            frames_run: None,
            unready_since: None,
            said_wrong_rom: false,
            place: None,
            here: None,
            names_told: NamesTold::default(),
            ping_told: PingTold::default(),
            vitals: OwnVitals::default(),
            shown: ShownPlayers::default(),
            interpolator: Interpolator::default(),
            has_session_world: false,
            last_offer: None,
            sends: Schedule::new(now, SEND_INTERVAL),
            frames: Schedule::new(now, FRAME_INTERVAL),
            rings: HitRings::default(),
            objects: ObjectSync::default(),
            progress: ProgressSync::default(),
            stars: StarWatch::default(),
        }
    }

    /// Draws the other players and their objects in the game as they are `now`, the order of
    /// the names over them, and the player's round trip.
    fn draw<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        connection: &Connection,
        now: Instant,
    ) -> io::Result<()> {
        let me = connection.player();
        let players = self.interpolator.sample(now);
        apply_snapshot(mailbox, me, &players, &mut self.shown)?;
        let order = name_order(me, self.here.as_ref(), &players);
        self.names_told.tell(mailbox, order, now)?;
        self.ping_told.tell(mailbox, connection.round_trip())?;
        self.objects.draw(mailbox, &self.interpolator, now)
    }

    /// Takes the players' states that arrived: to draw them from, and their health for the
    /// names over them.
    fn take_snapshots(&mut self, received: &mut Received, people: &mut People) {
        for snapshot in received.snapshots.drain(..) {
            for update in &snapshot.players {
                people.note_vitals(update.player, Vitals::of(&update.state));
            }
            self.interpolator
                .receive(snapshot.arrived, snapshot.present, &snapshot.players);
        }
    }

    /// Begins anew with a server joined again, which may know nothing of what went before:
    /// all is as at first, but for the version the session plays, who is drawn in the game,
    /// the world the session had, whether the game is in play, since when it has not been
    /// ready, so that one started again meanwhile is taken for that, whether the player was
    /// told it is the wrong game, what the player had before the session, which is what its
    /// progress is told apart from, which coins the game was told were collected before it
    /// came, and the lives its Mario had, so that a death meanwhile is counted.
    fn start_again(&mut self, now: Instant) {
        let mut progress = std::mem::take(&mut self.progress);
        progress.start_again();
        *self = Self {
            game: self.game,
            objects: self.objects.for_server_joined_again(),
            shown: std::mem::take(&mut self.shown),
            world: self.world.take(),
            play: self.play,
            unready_since: self.unready_since,
            said_wrong_rom: self.said_wrong_rom,
            progress,
            vitals: std::mem::take(&mut self.vitals),
            ..Self::new(now)
        };
    }

    /// Fails, as `is_other_game` tells, if the game, ready, is another version of B3313 than
    /// the session plays.
    ///
    /// # Errors
    /// Fails so, or if the game's memory cannot be read.
    fn refuse_other_game<M: ProcessMemory>(&self, mailbox: &Mailbox<M>) -> io::Result<()> {
        if self.game != 0 && mailbox.game()? != self.game {
            return Err(other_game_started());
        }
        Ok(())
    }

    /// Whether the game has not run a frame for `STOPPED_AFTER`: it crashed, or its emulator
    /// is held. A paused game runs on, and is not this. Call it once per send slot while the
    /// game is ready.
    fn is_game_stopped<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        now: Instant,
    ) -> io::Result<bool> {
        let frames = mailbox.frames_run()?;
        if self.frames_run.is_none_or(|(seen, _)| seen != frames) {
            self.frames_run = Some((frames, now));
        }
        Ok(self
            .frames_run
            .is_some_and(|(_, since)| now.saturating_duration_since(since) >= STOPPED_AFTER))
    }

    /// Whether the game may have gone from where it was found: unmarked there for longer than
    /// a reset leaves it so, or its frames standing still for as long as it takes its player
    /// to be taken for away. The emulator's menu holds a game still too, and may be open for
    /// minutes, each of which would have it looked for elsewhere a dozen times.
    fn may_have_moved(&self, now: Instant) -> bool {
        let for_as_long = |since: Option<Instant>, long| {
            since.is_some_and(|since| now.saturating_duration_since(since) >= long)
        };
        for_as_long(self.unready_since, LOOK_ELSEWHERE_AFTER)
            || for_as_long(self.frames_run.map(|(_, since)| since), STOPPED_AFTER)
    }

    /// Takes in that the game runs elsewhere in the emulator's memory now, where the mailbox
    /// was moved to: started again there, as after a reset, which the next step sees to.
    fn game_moved(&mut self, now: Instant) {
        self.unready_since.get_or_insert(now);
        self.frames_run = None;
    }

    /// Whether the game has published its Mario again within the last `STALLED_AFTER` send
    /// slots, which it does in every frame in which it runs its objects, given its count of
    /// publishings now (`Mailbox::read_local_published`). Call it once per send slot.
    fn is_game_running(&mut self, published: u32) -> bool {
        if self.published == Some(published) {
            self.slots_unpublished = self.slots_unpublished.saturating_add(1);
        } else {
            self.published = Some(published);
            self.slots_unpublished = 0;
        }
        self.slots_unpublished < STALLED_AFTER
    }

    /// Takes the session's world, which the server sends again every few seconds for the
    /// whole session, into a ready game. It is written when it is news, or when the game's
    /// copy is not it, as after a save state from before the session, or from another, is
    /// loaded: the game makes its levels from that copy and nothing else puts it right. It is
    /// not written otherwise: the game reads it once for each step of making a level, with no
    /// second try, and a read that fell in the middle of a write made that step from the
    /// player's own world, unlike everyone else's.
    fn take_world<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        world: Box<WorldInputs>,
    ) -> io::Result<()> {
        let is_news = !self.has_session_world || self.world.as_ref() != Some(&world);
        if is_news || mailbox.read_session_world()? != Some(*world) {
            mailbox.write_session_world(&world)?;
        }
        self.has_session_world = true;
        self.world = Some(world);
        Ok(())
    }

    /// Until the session has a world, offers one now and then; the server keeps the world
    /// owner's, the player longest in the session. This game's own, or, joining again, the
    /// one the session had.
    fn offer_world_if_due<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        connection: &mut Connection,
        now: Instant,
    ) -> io::Result<()> {
        let offer_due = self
            .last_offer
            .is_none_or(|sent| now.saturating_duration_since(sent) >= WORLD_OFFER_INTERVAL);
        if self.has_session_world || !offer_due {
            return Ok(());
        }
        let world = match &self.world {
            Some(world) => Some(world.clone()),
            None => mailbox.read_local_world()?.map(Box::new),
        };
        if let Some(world) = world {
            connection.offer_world(&world)?;
            self.last_offer = Some(now);
        }
        Ok(())
    }

    /// Queues for the server the stars the game shows now (`StarWatch::look`): `published` is
    /// the state the game published its Mario in, if he runs.
    fn look_for_stars<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        connection: &mut Connection,
        published: Option<&PlayerState>,
        now: Instant,
    ) -> io::Result<()> {
        let here = published.map(|state| {
            let here = Whereabouts::of(state);
            (here.level, here.area)
        });
        let loads = mailbox.area_loads()?;
        for (sighting, star) in self.stars.look(mailbox.ram(), here, loads, now)? {
            connection.queue_star(sighting, star);
        }
        Ok(())
    }

    /// One turn of the session: sends what is due, draws the others, and takes in what arrived.
    /// `over_chat` says the mouse rests on the game's chat, which then shows. Returns why the
    /// server removed this player, if it did.
    fn step<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        connection: &mut Connection,
        now: Instant,
        people: &mut People,
        events: &mut impl FnMut(Event),
        over_chat: bool,
    ) -> io::Result<Option<RemoveReason>> {
        // Memory that cannot be read is no game's to write into either: the emulator closed
        // the game, or loaded it again elsewhere. The session goes on as with a game not
        // ready, and `see_to_game` sees to it.
        let readable = self.readiness.insert(mailbox.is_ready());
        let ready = readable.as_ref().is_ok_and(|&ready| ready);
        let can_read = readable.is_ok();
        if !ready {
            let since = *self.unready_since.get_or_insert(now);
            let is_long = now.saturating_duration_since(since) >= WRONG_ROM_AFTER;
            if can_read && !self.said_wrong_rom && is_long {
                // Without this the player is in the session, sees nobody, and is told nothing.
                self.said_wrong_rom = true;
                events(Event::WrongRom(mailbox.mailbox_version()?));
            }
        } else if self.unready_since.take().is_some() {
            // Started again as another version, as from the emulator's menu, with the same
            // mailbox: nothing of this session is to be written into it.
            self.refuse_other_game(mailbox)?;
            // Marked now and not at the last step: the game was reset and has started again.
            // Its rings count from nothing and nobody is shown in it, so what is kept of the
            // game that was would be wrong for this one.
            self.rings = HitRings::default();
            self.shown = ShownPlayers::default();
            self.names_told = NamesTold::default();
            self.ping_told = PingTold::default();
            self.frames_run = None;
            self.objects.game_started_again();
            self.stars = StarWatch::default();
            self.vitals.game_started_again();
            people.game_started_again();
            // The session's world again, before the game makes its first level: the server
            // sends it only now and then, and a level made from the game's own world numbers
            // its objects unlike everyone else's.
            if let Some(world) = &self.world {
                mailbox.write_session_world(world)?;
            }
        }
        if self.sends.is_due(now) {
            // Once a slot is far more often than the lease, of seconds of the game, needs.
            let published = if ready {
                mailbox.renew_lease()?;
                mailbox.read_local_published()?
            } else {
                None
            };
            self.here = published.map(|(state, _)| state);
            let playing = published.is_some();
            // A game that is paused, or has stopped for anything else, runs no objects: its
            // state is not sent, so the server has others run the ones it had, where they
            // would stand still for everyone until it went on.
            let running = published.is_some_and(|(_, count)| self.is_game_running(count));
            let state = published.map(|(state, _)| state);
            // Noted in every slot, so that how long the game has stood still is known
            // whatever it shows (`may_have_moved`).
            let stopped = ready && self.is_game_stopped(mailbox, now)?;
            self.play = match (playing, running) {
                (_, true) => Play::Running,
                (true, false) => Play::Still,
                (false, false) => Play::Away,
            };
            // Asked after the state was read: an area the state is in was loaded before it.
            let state = match state.filter(|_| running) {
                Some(state) if self.objects.state_may_go(mailbox)? => Some(state),
                _ => None,
            };
            if let Some(mut state) = state {
                if let Some((level, area)) = place_if_new(&mut self.place, &state) {
                    events(Event::Place { level, area });
                }
                let (lives, health) = crate::game::lives_and_health(mailbox.ram())?;
                self.vitals.note(lives, health).write(&mut state);
                connection.send_state(state)?;
            } else {
                // The player stays in the session all the same. A game that is only paused
                // has its Mario stand where he was for the others; one with no Mario to
                // show, at a menu or stopped for good, is said to be away, and they stop
                // showing him.
                self.objects.no_state_went();
                connection.keep_alive(!playing || stopped)?;
            }
            if ready {
                collect_hits(mailbox, connection, &mut self.rings, events)?;
            }
            connection.send_hits()?;
            connection.send_says()?;
            if ready {
                self.objects.send(mailbox, connection, now, running)?;
                self.progress.send(mailbox, connection, now)?;
                // Only while he runs: his last state stays published at the menus and while
                // paused.
                let here = published.filter(|_| running).map(|(state, _)| state);
                self.look_for_stars(mailbox, connection, here.as_ref(), now)?;
            }
            connection.send_stars()?;
        }
        if ready {
            self.offer_world_if_due(mailbox, connection, now)?;
        }
        connection.ping_if_due(now)?;
        // Only into a game that has marked its mailbox: any other uses that RAM as its own.
        // The frames are counted off either way: their next is how long `poll` waits, and one
        // left in the past would have the loop spin while the game is not ready.
        let frame_due = self.frames.is_due(now);
        if ready && frame_due {
            self.draw(mailbox, connection, now)?;
        }
        // Waiting in `poll` paces the loop, and times pongs as they arrive.
        let mut received = connection.poll(self.sends.next().min(self.frames.next()))?;
        self.take_snapshots(&mut received, people);
        if ready && let Some(world) = received.world.take() {
            self.take_world(mailbox, world)?;
        }
        people.receive(connection.player(), &mut received, events);
        if ready {
            people.show(mailbox, connection.player(), now, over_chat)?;
        }
        if ready {
            deliver_hurts(
                mailbox,
                connection.player(),
                &received.hurts,
                &mut self.rings,
                events,
            )?;
            self.objects
                .receive(mailbox, &received, &self.interpolator, now)?;
            self.progress.receive(mailbox, &received)?;
        }
        Ok(received.removed)
    }
}

/// Queues the hits the local player landed since the last call.
fn collect_hits<M: ProcessMemory>(
    mailbox: &Mailbox<M>,
    connection: &mut Connection,
    rings: &mut HitRings,
    events: &mut impl FnMut(Event),
) -> io::Result<()> {
    let seen = match rings.out_seen {
        Some(seen) => seen,
        None => mailbox.hits_out_count()?,
    };
    let (hits, count) = mailbox.read_hits_out(seen)?;
    rings.out_seen = Some(count);
    let me = connection.player();
    for (slot, code) in hits {
        let target = RemoteSlot::new(slot).and_then(|slot| player_for(me, slot));
        if let (Some(target), Some(kind)) = (target, HitKind::from_code(code)) {
            events(Event::Hit(target, kind));
            connection.queue_hit(target, kind);
        }
    }
    Ok(())
}

/// Gives the game the hits on the local player that the server accepted.
fn deliver_hurts<M: ProcessMemory>(
    mailbox: &Mailbox<M>,
    me: PlayerId,
    hurts: &[Hurt],
    rings: &mut HitRings,
    events: &mut impl FnMut(Event),
) -> io::Result<()> {
    if hurts.is_empty() {
        return Ok(());
    }
    let mut count = match rings.in_count {
        Some(count) => count,
        None => mailbox.hits_in_count()?,
    };
    for hurt in hurts {
        if let Some(slot) = slot_for(me, hurt.attacker) {
            events(Event::HitBy(hurt.attacker, hurt.kind));
            count = mailbox.write_hit_in(count, slot, hurt.kind.code())?;
        }
    }
    rings.in_count = Some(count);
    Ok(())
}

/// What the tests of a session and of its `People` both use.
#[cfg(test)]
pub(crate) mod testing {
    use super::Options;
    use crate::layout::len;
    use crate::mailbox::testing::raw;
    use crate::text;
    use std::io;

    pub fn options(server: std::net::SocketAddr) -> Options {
        Options {
            rom: Vec::new(),
            pid: 0,
            server,
            server_name: None,
            server_key: None,
            password: String::new(),
            name: String::new(),
            outfit: None,
            host_password: String::new(),
            chat_key: Some('t'),
            chat_seconds: 8,
            chat_lines: crate::typing::DEFAULT_CHAT_LINES,
            chat_on_hover: false,
            chat_size: crate::text::ChatSize::Normal,
            minimap: true,
            map_key: Some(crate::typing::DEFAULT_MAP_KEY),
            health: true,
            timer: true,
            bot_port: None,
            save: None,
        }
    }

    /// Where the game keeps the chat a session gave it, from the mailbox's start, as
    /// `TrollEngine/Multiplayer/mailbox.h` lays it out.
    pub const CHAT_COUNT: usize = len::MAILBOX_CHAT_OFFSET;
    /// The rows shown, then the frames a line is typed for.
    pub const CHAT_SHOWN: usize = CHAT_COUNT + len::CHAT_SHOWN_OFFSET;
    pub const CHAT_ROWS: usize = CHAT_COUNT + len::CHAT_ROWS_OFFSET;
    pub const CHAT_DRAFT: usize = CHAT_COUNT + len::CHAT_DRAFT_OFFSET;

    /// The text in the game's memory at `offset`, up to its end code.
    pub fn text_at(
        process: &crate::ram::testing::FakeProcess,
        offset: usize,
    ) -> io::Result<String> {
        let field = raw(process, offset, text::ROW_BYTES)?;
        let end = field.iter().position(|&byte| byte == 0);
        let text = field.get(..end.unwrap_or(field.len())).unwrap_or_default();
        Ok(String::from_utf8_lossy(text).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{CHAT_DRAFT, CHAT_ROWS, CHAT_SHOWN, options, text_at};
    use super::{
        End, Event, FIND_AGAIN_FOR, HEADLINE_MOST, LOOK_AGAIN_EVERY, LOOK_AGAIN_MOST,
        LOOK_ELSEWHERE_AFTER, Left, Link, Lookout, Options, STOPPED_AFTER, Session, leave_game,
        place_if_new, rejoin, see_to_game,
    };

    /// A report of a problem gives where the session went: each place once, as the player
    /// comes to it, and not again in every send slot they stay there.
    #[test]
    fn a_place_is_said_once_for_each_change_of_level_or_area() {
        let state_in = |level: i16, area: u8| {
            let mut state = [0_u8; b3313_protocol::PLAYER_STATE_SIZE];
            let [high, low] = level.to_be_bytes();
            for (at, byte) in [
                (b3313_protocol::Whereabouts::AREA_AT, area),
                (b3313_protocol::Whereabouts::LEVEL_AT, high),
                (b3313_protocol::Whereabouts::LEVEL_AT + 1, low),
            ] {
                if let Some(place) = state.get_mut(at) {
                    *place = byte;
                }
            }
            state
        };
        let mut said = None;
        assert_eq!(place_if_new(&mut said, &state_in(9, 1)), Some((9, 1)));
        assert_eq!(place_if_new(&mut said, &state_in(9, 1)), None);
        assert_eq!(place_if_new(&mut said, &state_in(9, 2)), Some((9, 2)));
        assert_eq!(place_if_new(&mut said, &state_in(300, 2)), Some((300, 2)));
        assert_eq!(place_if_new(&mut said, &state_in(9, 2)), Some((9, 2)));
    }
    use crate::client::{Connection, ShownPlayers, apply_snapshot, wrong_server};
    use crate::layout::{self, len};
    use crate::mailbox::testing::{game, make_ready, make_ready_at, raw};
    use crate::mailbox::{Mailbox, Person};
    use crate::people::People;
    use crate::ram::N64Ram;
    use crate::ram::testing::FakeProcess;
    use crate::text::{self, ChatSize};
    use b3313_protocol::secure::ServerKey;
    use b3313_protocol::{
        ObjectSet, Outfit, PLAYER_STATE_SIZE, PROGRESS_SIZE, PlayerId, Progress, RemoveReason,
        Role, TICK_INTERVAL, WORLD_INPUTS_SIZE,
    };
    use b3313_server::{Command, Config, StopOnDrop, serve, serve_with_console};
    use std::io;
    use std::net::{Ipv4Addr, UdpSocket};
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    /// Where the game keeps what a session gave it, from the mailbox's start, as
    /// `TrollEngine/Multiplayer/mailbox.h` lays it out.
    const BRIDGE_LEASE: usize = len::MAILBOX_BRIDGE_LEASE_OFFSET;
    const FIRST_REMOTE_PLAYER: usize = len::MAILBOX_PLAYERS_OFFSET;
    const OBJECTS_OWNED: usize = len::MAILBOX_OBJECTS_OWNED_OFFSET;
    const PEOPLE: usize = len::MAILBOX_PEOPLE_OFFSET;
    /// The lease as an address, to write there as the game does.
    const BRIDGE_LEASE_ADDRESS: u32 = layout::MAILBOX_ADDR + layout::MAILBOX_BRIDGE_LEASE_OFFSET;

    /// Steps a session until `done`, for five seconds at most, and returns why the server
    /// removed its player, if it did.
    fn play_on(
        link: &mut Link<'_>,
        mailbox: &Mailbox<'_, crate::ram::testing::FakeProcess>,
        done: impl Fn(&Session, &People) -> bool,
    ) -> io::Result<Option<RemoveReason>> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let (_, nothing_typed) = mpsc::channel();
        while Instant::now() < deadline && !done(link.session, link.people) {
            let now = Instant::now();
            link.people.send(link.connection, &nothing_typed, now)?;
            let removed = link.session.step(
                mailbox,
                link.connection,
                now,
                link.people,
                &mut |_| {},
                false,
            )?;
            if removed.is_some() {
                return Ok(removed);
            }
        }
        Ok(None)
    }

    /// A server's settings with a key of its own, as a server started again has the same.
    fn with_a_key() -> io::Result<Config> {
        let key = ServerKey::generate().map_err(io::Error::other)?;
        Ok(Config {
            key: Some(key),
            ..Config::default()
        })
    }

    #[test]
    fn a_session_says_at_every_join_which_save_its_game_was_started_with() {
        use crate::client::Playing;
        use b3313_protocol::Claim;
        let server = (Ipv4Addr::LOCALHOST, 1).into();
        // The player's own, unless the game was started for a server that keeps its own.
        let own = options(server);
        let claim = Claim::OwnSave;
        assert_eq!(own.playing(2), Playing { game: 2, claim });
        let servers = Options {
            save: Some(7),
            ..options(server)
        };
        let claim = Claim::ServerSave(7);
        assert_eq!(servers.playing(3), Playing { game: 3, claim });
    }

    #[test]
    fn a_bridge_joins_again_only_the_server_it_was_in() -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            let (socket, stop) = (&socket, &stop);
            let first = scope.spawn(move || serve(socket, Config::default(), stop, |_| {}));
            let process = game();
            make_ready(&process)?;
            let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
            let options = options(server);
            let mut people = People::new(&options);
            let mut connection = Connection::join(server, "", 0)?;
            let was_in = connection.server_key();
            let mut session = Session::new(Instant::now());
            let mut link = Link {
                connection: &mut connection,
                session: &mut session,
                people: &mut people,
            };

            // The server goes, and another, with a key of its own, answers at its address:
            // as when the address has come to be someone else's, or someone poses as it.
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            first
                .join()
                .map_err(|_| io::Error::other("the first server panicked"))??;
            stop.store(false, std::sync::atomic::Ordering::Relaxed);
            scope.spawn(move || serve(socket, Config::default(), stop, |_| {}));
            let _stopping = StopOnDrop(stop);

            let never = AtomicBool::new(false);
            let game_kept = (&mut mailbox, &mut Lookout::default());
            let ended = rejoin(&options, &never, game_kept, &mut link, &mut |_| {});

            let Err(End::Refused(error)) = ended else {
                return Err(io::Error::other(format!("joined or ended as {ended:?}")));
            };
            let wrong = wrong_server(&error).ok_or_else(|| io::Error::other(error))?;
            assert_eq!(wrong.expected, was_in);
            assert_ne!(wrong.met, was_in);
            Ok(())
        })
    }

    #[test]
    fn a_bridge_whose_server_starts_again_joins_the_new_one() -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        let (commands, received) = mpsc::channel();
        let config = with_a_key()?;
        let again = config.clone();
        thread::scope(|scope| {
            let (socket, stop) = (&socket, &stop);
            let first =
                scope.spawn(move || serve_with_console(socket, config, stop, &received, |_| {}));
            let _stopping = StopOnDrop(stop);
            let process = game();
            make_ready(&process)?;
            let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
            let options = Options {
                name: "Luigi".to_owned(),
                ..options(server)
            };
            let mut people = People::new(&options);
            let mut connection = Connection::join(server, "", 0)?;
            let mut session = Session::new(Instant::now());
            // As if the session had given this game its world, which the first server did.
            session.world = Some(Box::new([7; WORLD_INPUTS_SIZE]));
            let mut link = Link {
                connection: &mut connection,
                session: &mut session,
                people: &mut people,
            };
            play_on(&mut link, &mailbox, |_, people| people.is_listed())?;
            assert!(link.people.is_listed());

            // The server's owner restarts it: it says so and stops, and another takes its place.
            commands
                .send(Command::Restart.into())
                .map_err(|_| io::Error::other("the first server has gone"))?;
            let told = play_on(&mut link, &mailbox, |_, _| false)?;
            assert_eq!(told, Some(RemoveReason::Restarting));
            first
                .join()
                .map_err(|_| io::Error::other("the first server panicked"))??;
            scope.spawn(move || serve(socket, again, stop, |_| {}));

            let mut said = Vec::new();
            let never = AtomicBool::new(false);
            let rejoined = rejoin(
                &options,
                &never,
                (&mut mailbox, &mut Lookout::default()),
                &mut link,
                &mut |event| match event {
                    Event::Reconnecting(_) => said.push("reconnecting"),
                    Event::Joined(_) => said.push("joined"),
                    _ => {}
                },
            );
            assert!(rejoined.is_ok(), "{rejoined:?}");
            assert_eq!(said, ["reconnecting", "joined"]);

            // The new server knows nothing of the session: the bridge says again who its
            // player is, and gives it the world the session had, which it takes for its own.
            play_on(&mut link, &mailbox, |session, people| {
                people.is_listed() && session.has_session_world
            })?;
            assert!(link.people.is_listed());
            assert!(link.session.has_session_world);
            let name = link
                .people
                .roster()
                .first()
                .map(|entry| entry.name.as_str());
            assert_eq!(name, Some("Luigi"));
            // And the player in the game was told what went on.
            let rows = raw(&process, CHAT_ROWS, 8 * text::ROW_BYTES)?;
            let rows = String::from_utf8_lossy(&rows).into_owned();
            assert!(rows.contains("Connection lost"), "{rows}");
            assert!(rows.contains("Joined again"), "{rows}");
            Ok(())
        })
    }

    /// A connection that drops and comes back while the server runs on: the bridge joins again
    /// from a socket of its own, so from another address, and the player is who they were,
    /// though someone else who knows the host password asked for their name meanwhile.
    #[test]
    fn a_bridge_back_at_a_server_that_ran_on_has_its_players_name_and_role() -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        let config = Config {
            host_password: "my own".to_owned(),
            ..Config::default()
        };
        thread::scope(|scope| {
            scope.spawn(|| serve(&socket, config, &stop, |_| {}));
            let _stopping = StopOnDrop(&stop);
            let process = game();
            make_ready(&process)?;
            let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
            let options = Options {
                name: "Mario".to_owned(),
                host_password: "my own".to_owned(),
                ..options(server)
            };
            let mut people = People::new(&options);
            let mut connection = Connection::join(server, "", 0)?;
            let mut session = Session::new(Instant::now());
            let mut link = Link {
                connection: &mut connection,
                session: &mut session,
                people: &mut people,
            };
            play_on(&mut link, &mailbox, |_, people| people.is_listed())?;
            let mut other = Connection::join(server, "", 0)?;
            other.introduce(b3313_protocol::Name::new("Mario").as_ref(), None, "my own")?;

            let never = AtomicBool::new(false);
            let game_kept = (&mut mailbox, &mut Lookout::default());
            let rejoined = rejoin(&options, &never, game_kept, &mut link, &mut |_| {});
            assert!(rejoined.is_ok(), "{rejoined:?}");
            let me = link.connection.player();
            let is_back = |people: &People| {
                let roster = people.roster();
                let mine = roster.iter().find(|entry| entry.player == me);
                mine.is_some_and(|entry| entry.name.as_str() == "Mario" && entry.role == Role::Host)
            };
            play_on(&mut link, &mailbox, |_, people| is_back(people))?;
            assert!(is_back(link.people), "{:?}", link.people.roster());
            Ok(())
        })
    }

    /// A server's cookie period may turn while a bridge joins again, which sends it two
    /// Challenges: that is no refusal, and must not end the session.
    #[test]
    fn a_bridge_joins_again_though_the_servers_cookie_period_turned_as_it_did() -> io::Result<()> {
        // Joined as ever the first time, and the period turns as it joins again.
        let server = crate::client::testing::server_whose_cookie_period_turns(1)?;
        let process = game();
        make_ready(&process)?;
        let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let options = options(server);
        let mut people = People::new(&options);
        let mut connection = Connection::join_within(server, "", 0, Duration::from_secs(5))?;
        let mut session = Session::new(Instant::now());
        let mut link = Link {
            connection: &mut connection,
            session: &mut session,
            people: &mut people,
        };

        // Given up after a while, should it never join, rather than after two minutes.
        let leaving = AtomicBool::new(false);
        let (joined, ended) = mpsc::channel::<()>();
        let rejoined = thread::scope(|inner| {
            let leaving = &leaving;
            inner.spawn(move || {
                if ended.recv_timeout(Duration::from_secs(8)).is_err() {
                    leaving.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            });
            let game_kept = (&mut mailbox, &mut Lookout::default());
            let rejoined = rejoin(&options, leaving, game_kept, &mut link, &mut |_| {});
            let _ = joined.send(());
            rejoined
        });
        assert!(rejoined.is_ok(), "{rejoined:?}");
        Ok(())
    }

    /// A link to `server` that holds every datagram `delay` on its way each way, as a satellite
    /// does, for the one bridge that sends to it. Its threads run until the test ends.
    fn slow_link(
        server: std::net::SocketAddr,
        delay: Duration,
    ) -> io::Result<std::net::SocketAddr> {
        let near = std::sync::Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?);
        let far = std::sync::Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?);
        far.connect(server)?;
        let address = near.local_addr()?;
        // The bridge's address, which changes with each try to join.
        let bridge = std::sync::Arc::new(std::sync::Mutex::new(None));
        let held = move |send: Box<dyn FnOnce() + Send>| {
            thread::spawn(move || {
                thread::sleep(delay);
                send();
            });
        };
        let (out_near, out_far, out_bridge) = (near.clone(), far.clone(), bridge.clone());
        thread::spawn(move || {
            let mut buffer = [0; 2048];
            while let Ok((length, from)) = out_near.recv_from(&mut buffer) {
                if let Ok(mut bridge) = out_bridge.lock() {
                    *bridge = Some(from);
                }
                let datagram = buffer.get(..length).unwrap_or_default().to_vec();
                let far = out_far.clone();
                held(Box::new(move || {
                    let _ = far.send(&datagram);
                }));
            }
        });
        thread::spawn(move || {
            let mut buffer = [0; 2048];
            while let Ok(length) = far.recv(&mut buffer) {
                let to = bridge.lock().ok().and_then(|bridge| *bridge);
                let datagram = buffer.get(..length).unwrap_or_default().to_vec();
                let near = near.clone();
                if let Some(to) = to {
                    held(Box::new(move || {
                        let _ = near.send_to(&datagram, to);
                    }));
                }
            }
        });
        Ok(address)
    }

    #[test]
    fn a_bridge_joins_again_over_a_link_slower_than_a_second_a_join() -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
            let _stopping = StopOnDrop(&stop);
            // 300 ms each way: a join's two round trips take 1.2 s, longer than the second
            // each try to join again once had.
            let slow = slow_link(server, Duration::from_millis(300))?;
            let process = game();
            make_ready(&process)?;
            let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
            let options = options(slow);
            let mut people = People::new(&options);
            let mut connection = Connection::join(server, "", 0)?;
            let mut session = Session::new(Instant::now());
            let mut link = Link {
                connection: &mut connection,
                session: &mut session,
                people: &mut people,
            };

            // Given up after a while, should it never join, rather than after two minutes.
            let leaving = AtomicBool::new(false);
            let (joined, ended) = mpsc::channel::<()>();
            let rejoined = thread::scope(|inner| {
                let leaving = &leaving;
                inner.spawn(move || {
                    if ended.recv_timeout(Duration::from_secs(8)).is_err() {
                        leaving.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                });
                let game_kept = (&mut mailbox, &mut Lookout::default());
                let rejoined = rejoin(&options, leaving, game_kept, &mut link, &mut |_| {});
                let _ = joined.send(());
                rejoined
            });

            assert!(rejoined.is_ok(), "{rejoined:?}");
            Ok(())
        })
    }

    #[test]
    fn a_player_who_leaves_while_the_server_is_gone_is_let_go_at_once() -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
            let process = game();
            make_ready(&process)?;
            let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
            let options = options(server);
            let mut people = People::new(&options);
            let mut connection = Connection::join(server, "", 0)?;
            let mut session = Session::new(Instant::now());
            let me = connection.player();
            let other = PlayerId::new(1).ok_or_else(|| io::Error::other("no player 1"))?;
            let drawn = [(other, [7; PLAYER_STATE_SIZE])];
            apply_snapshot(&mailbox, me, &drawn, &mut session.shown)?;
            // The server goes for good, and the player presses Leave.
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            let leaving = AtomicBool::new(true);
            let mut link = Link {
                connection: &mut connection,
                session: &mut session,
                people: &mut people,
            };

            let game_kept = (&mut mailbox, &mut Lookout::default());
            let ended = rejoin(&options, &leaving, game_kept, &mut link, &mut |_| {});

            assert!(matches!(ended, Err(End::Left)), "{ended:?}");
            Ok(())
        })
    }

    /// Where an emulator that loads the game again while it runs keeps it in the tests: after
    /// the RAM it had at first, at 0.
    const ELSEWHERE: usize = 0x0080_0000;

    /// An emulator whose memory holds a game of `rom` running at 0, as version `game` of
    /// B3313, and room for it to be loaded again `ELSEWHERE`.
    fn emulator_with_game(rom: &[u8], game: u8) -> io::Result<FakeProcess> {
        let process = FakeProcess::new(0, 2 * ELSEWHERE);
        start_game(&process, 0, rom, game)?;
        Ok(process)
    }

    /// Starts a game of `rom` in `process` with its RAM at `base`, which marks itself at boot
    /// as version `game`.
    fn start_game(process: &FakeProcess, base: usize, rom: &[u8], game: u8) -> io::Result<()> {
        crate::ram::testing::run_game(process, base, rom)?;
        make_ready_at(process, base)?;
        let address = layout::MAILBOX_ADDR + layout::MAILBOX_GAME_OFFSET;
        N64Ram::new(process, base).write(address, &u32::from(game).to_be_bytes())
    }

    /// The emulator gives back the RAM of the game as it was found, at 0.
    fn free_first_game(process: &FakeProcess) {
        process.freed.set(Some(crate::ram::Region {
            address: 0,
            size: ELSEWHERE,
        }));
    }

    /// What the player is told of the game being looked for.
    fn told_of_the_game(event: &Event, told: &mut Vec<&'static str>) {
        match event {
            Event::LookingForGame => told.push("looking"),
            Event::GameFound => told.push("found"),
            _ => {}
        }
    }

    #[test]
    fn a_game_the_emulator_loads_again_elsewhere_is_found_and_the_session_goes_on_in_it()
    -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
            let _stopping = StopOnDrop(&stop);
            let rom = crate::ram::testing::rom();
            let process = emulator_with_game(&rom, 1)?;
            let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
            let mut people = People::new(&options(server));
            let mut connection = Connection::join(server, "", 0)?;
            let mut session = Session::new(Instant::now());
            let mut lookout = Lookout::default();
            let mut told = Vec::new();
            let world = [7; WORLD_INPUTS_SIZE];
            session.take_world(&mailbox, Box::new(world))?;

            // The emulator closes the game, and its memory with it, and runs on.
            free_first_game(&process);
            let stepped = session.step(
                &mailbox,
                &mut connection,
                Instant::now(),
                &mut people,
                &mut |_| {},
                false,
            );
            assert!(stepped.is_ok(), "the session ended with {stepped:?}");
            let now = Instant::now();
            let seen = see_to_game(
                &process,
                (&rom, 1),
                &mut mailbox,
                (&mut session, &mut lookout),
                now,
                &mut |event| told_of_the_game(&event, &mut told),
            );
            assert!(seen.is_ok(), "{seen:?}");
            assert_eq!(told, ["looking"]);

            // It loads the game again, elsewhere in its memory: found at the second look that
            // sees it, which tells that it runs.
            start_game(&process, ELSEWHERE, &rom, 1)?;
            for looks in 1..=2 {
                let seen = see_to_game(
                    &process,
                    (&rom, 1),
                    &mut mailbox,
                    (&mut session, &mut lookout),
                    now + LOOK_AGAIN_EVERY * looks,
                    &mut |event| told_of_the_game(&event, &mut told),
                );
                assert!(seen.is_ok(), "{seen:?}");
            }
            assert_eq!(told, ["looking", "found"]);
            assert_eq!(mailbox.ram().base(), ELSEWHERE);

            // The session goes on in it as in a game started again: given the session's world
            // before it makes a level, and its bridge's lease.
            let world_at = layout::MAILBOX_ADDR + layout::MAILBOX_SESSION_WORLD_OFFSET;
            let moved = N64Ram::new(&process, ELSEWHERE);
            let has_session = || -> io::Result<bool> {
                let mut in_game = [0; WORLD_INPUTS_SIZE];
                moved.read(world_at, &mut in_game)?;
                let lease = moved.read_u32(BRIDGE_LEASE_ADDRESS)?;
                Ok(in_game == world && lease > 100)
            };
            let given = step_until(
                &mut session,
                &mailbox,
                &mut connection,
                &mut people,
                has_session,
            )?;
            assert!(given);
            Ok(())
        })
    }

    #[test]
    fn a_game_left_standing_where_it_was_is_followed_to_where_it_runs_now() -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
            let _stopping = StopOnDrop(&stop);
            let rom = crate::ram::testing::rom();
            let process = emulator_with_game(&rom, 1)?;
            let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
            let mut people = People::new(&options(server));
            let mut connection = Connection::join(server, "", 0)?;
            let start = Instant::now();
            let mut session = Session::new(start);
            let mut lookout = Lookout::default();
            let mut told = Vec::new();

            // The game stops where it was and its memory stays as it was, as behind the
            // emulator's menu, or as when the emulator loads it again elsewhere and keeps the
            // memory it had. It is at its own menus, with no Mario: only its frames tell.
            crate::ram::testing::stop_game(&process, 0)?;
            session.step(
                &mailbox,
                &mut connection,
                start,
                &mut people,
                &mut |_| {},
                false,
            )?;
            let mut look =
                |mailbox: &mut Mailbox<'_, FakeProcess>, session: &mut Session, now: Instant| {
                    see_to_game(
                        &process,
                        (&rom, 1),
                        mailbox,
                        (session, &mut lookout),
                        now,
                        &mut |event| told_of_the_game(&event, &mut told),
                    )
                };
            // With no game running elsewhere, it is left where it is, and nothing is said:
            // it may be the emulator's menu.
            let later = start + STOPPED_AFTER;
            assert!(look(&mut mailbox, &mut session, later).is_ok());
            assert_eq!(mailbox.ram().base(), 0);

            // The game is running elsewhere: seen at the next look, and not before, as each
            // look reads all the memory the emulator has in use; and found to run at the look
            // after, which, with the game standing still where it was, waits twice as long.
            start_game(&process, ELSEWHERE, &rom, 1)?;
            let too_soon = later + LOOK_AGAIN_EVERY / 2;
            assert!(look(&mut mailbox, &mut session, too_soon).is_ok());
            assert_eq!(mailbox.ram().base(), 0);
            let later = later + LOOK_AGAIN_EVERY;
            assert!(look(&mut mailbox, &mut session, later).is_ok());
            assert_eq!(mailbox.ram().base(), 0);
            let too_soon = later + LOOK_AGAIN_EVERY;
            assert!(look(&mut mailbox, &mut session, too_soon).is_ok());
            assert_eq!(mailbox.ram().base(), 0);
            assert!(look(&mut mailbox, &mut session, later + LOOK_AGAIN_EVERY * 2).is_ok());
            assert_eq!(mailbox.ram().base(), ELSEWHERE);
            assert_eq!(told, ["found"]);

            // From now on nothing is written where it was: that memory is no longer the game's.
            process.written.take();
            let is_away_from_first = || Ok(false);
            step_until(
                &mut session,
                &mailbox,
                &mut connection,
                &mut people,
                is_away_from_first,
            )?;
            let written = process.written.take();
            assert_ne!(written, Vec::<usize>::new());
            assert!(written.iter().all(|&at| at >= ELSEWHERE), "{written:x?}");
            Ok(())
        })
    }

    #[test]
    fn a_game_whose_memory_is_used_again_is_found_where_it_runs_now() -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
            let _stopping = StopOnDrop(&stop);
            let rom = crate::ram::testing::rom();
            let process = emulator_with_game(&rom, 1)?;
            let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
            let mut people = People::new(&options(server));
            let mut connection = Connection::join(server, "", 0)?;
            let start = Instant::now();
            let mut session = Session::new(start);
            let mut lookout = Lookout::default();

            // The emulator loads the game again elsewhere, and puts something else of its own
            // where the game was, over the mailbox's mark.
            crate::ram::testing::stop_game(&process, 0)?;
            N64Ram::new(&process, 0).write(layout::MAILBOX_ADDR, &[0; 4])?;
            start_game(&process, ELSEWHERE, &rom, 1)?;
            session.step(
                &mailbox,
                &mut connection,
                start,
                &mut people,
                &mut |_| {},
                false,
            )?;
            // Looked for once it has been unmarked for longer than a reset leaves it so, and
            // found at the second look, which sees it has run since the first.
            for looks in 0..2 {
                let seen = see_to_game(
                    &process,
                    (&rom, 1),
                    &mut mailbox,
                    (&mut session, &mut lookout),
                    start + LOOK_ELSEWHERE_AFTER + LOOK_AGAIN_EVERY * looks,
                    &mut |_| {},
                );
                assert!(seen.is_ok(), "{seen:?}");
            }

            assert_eq!(mailbox.ram().base(), ELSEWHERE);
            Ok(())
        })
    }

    #[test]
    fn a_game_whose_emulator_closed_ends_the_session_as_closed() -> io::Result<()> {
        let rom = crate::ram::testing::rom();
        let process = emulator_with_game(&rom, 1)?;
        let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut session = Session::new(Instant::now());
        let mut lookout = Lookout::default();

        free_first_game(&process);
        process.exited.set(true);
        let seen = see_to_game(
            &process,
            (&rom, 1),
            &mut mailbox,
            (&mut session, &mut lookout),
            Instant::now(),
            &mut |_| {},
        );

        assert!(matches!(seen, Err(End::GameClosed(_))), "{seen:?}");
        Ok(())
    }

    #[test]
    fn a_game_not_found_again_in_time_ends_the_session_as_closed() -> io::Result<()> {
        let rom = crate::ram::testing::rom();
        let process = emulator_with_game(&rom, 1)?;
        let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let start = Instant::now();
        let mut session = Session::new(start);
        let mut lookout = Lookout::default();
        let mut look = |now| {
            see_to_game(
                &process,
                (&rom, 1),
                &mut mailbox,
                (&mut session, &mut lookout),
                now,
                &mut |_| {},
            )
        };

        // The emulator closes the game, runs on, and is given no game again.
        free_first_game(&process);
        assert!(look(start).is_ok());
        let almost = start + FIND_AGAIN_FOR.saturating_sub(LOOK_AGAIN_EVERY);
        assert!(look(almost).is_ok());
        let seen = look(start + FIND_AGAIN_FOR);

        assert!(matches!(seen, Err(End::GameClosed(_))), "{seen:?}");
        Ok(())
    }

    #[test]
    fn another_version_loaded_in_place_of_the_sessions_ends_the_session() -> io::Result<()> {
        let rom = crate::ram::testing::rom();
        let process = emulator_with_game(&rom, 1)?;
        let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut session = Session::new(Instant::now());
        let mut lookout = Lookout::default();

        free_first_game(&process);
        start_game(&process, ELSEWHERE, &rom, 2)?;
        process.written.take();
        let now = Instant::now();
        let mut look = |now| {
            see_to_game(
                &process,
                (&rom, 1),
                &mut mailbox,
                (&mut session, &mut lookout),
                now,
                &mut |_| {},
            )
        };
        assert!(look(now).is_ok());
        let seen = look(now + LOOK_AGAIN_EVERY);

        assert!(matches!(seen, Err(End::OtherGame)), "{seen:?}");
        // Nothing is written into a game the session does not play.
        assert_eq!(process.written.take(), Vec::<usize>::new());
        Ok(())
    }

    /// A game left standing still where it was, as behind the emulator's menu for minutes, is
    /// looked for elsewhere less and less often, as each look reads all the memory the emulator
    /// has in use; one the player was told is the wrong ROM once a minute; any other at the
    /// usual pace, as it may be loading again.
    #[test]
    fn a_game_standing_still_is_looked_for_less_and_less_often() {
        let mut lookout = Lookout::default();
        let waits: Vec<u64> = (0..6)
            .map(|_| lookout.wait_after_look(Left::StandingStill).as_secs())
            .collect();
        assert_eq!(waits, [5, 10, 20, 40, 60, 60]);
        assert_eq!(lookout.wait_after_look(Left::Unmarked), LOOK_AGAIN_EVERY);
        assert_eq!(
            lookout.wait_after_look(Left::StandingStill),
            LOOK_AGAIN_EVERY
        );
        assert_eq!(lookout.wait_after_look(Left::Unreadable), LOOK_AGAIN_EVERY);
        assert_eq!(lookout.wait_after_look(Left::WrongRom), LOOK_AGAIN_MOST);
        assert_eq!(LOOK_AGAIN_MOST, Duration::from_mins(1));
    }

    /// A game reset in place as another version, as from the emulator's menu, is no game of
    /// the session's: nothing of it is written there, and the session ends.
    #[test]
    fn a_game_started_again_in_place_as_another_version_is_given_nothing() -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
            let _stopping = StopOnDrop(&stop);
            let rom = crate::ram::testing::rom();
            let process = emulator_with_game(&rom, 1)?;
            let mailbox = Mailbox::new(N64Ram::new(&process, 0));
            let mut people = People::new(&options(server));
            let mut connection = Connection::join(server, "", 0)?;
            let mut session = Session::new(Instant::now());
            session.game = 1;
            session.world = Some(Box::new([7; WORLD_INPUTS_SIZE]));
            let mut take_turn = |session: &mut Session| {
                let now = Instant::now();
                session.step(
                    &mailbox,
                    &mut connection,
                    now,
                    &mut people,
                    &mut |_| {},
                    false,
                )
            };
            take_turn(&mut session)?;

            // Reset, which unmarks the mailbox, and booted as version 2, which marks it again.
            N64Ram::new(&process, 0).write(layout::MAILBOX_ADDR, &[0; 4])?;
            take_turn(&mut session)?;
            start_game(&process, 0, &rom, 2)?;
            process.written.take();
            let stepped = take_turn(&mut session);

            assert!(
                stepped.as_ref().is_err_and(super::is_other_game),
                "{stepped:?}"
            );
            assert_eq!(process.written.take(), Vec::<usize>::new());
            Ok(())
        })
    }

    /// A game that cannot be read while the server is joined again may be one the emulator is
    /// loading again: it is looked for, and the session goes on. One whose emulator closed ends
    /// it as closed.
    #[test]
    fn a_game_unreadable_while_joining_again_is_looked_for_unless_its_emulator_closed()
    -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
            let _stopping = StopOnDrop(&stop);
            let rom = crate::ram::testing::rom();
            let process = emulator_with_game(&rom, 1)?;
            let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
            let options = Options {
                rom: rom.clone(),
                ..options(server)
            };
            let mut people = People::new(&options);
            let mut connection = Connection::join(server, "", 0)?;
            let mut session = Session::new(Instant::now());
            session.game = 1;
            let mut lookout = Lookout::default();
            let mut link = Link {
                connection: &mut connection,
                session: &mut session,
                people: &mut people,
            };
            let never = AtomicBool::new(false);
            let mut told = Vec::new();

            free_first_game(&process);
            let rejoined = rejoin(
                &options,
                &never,
                (&mut mailbox, &mut lookout),
                &mut link,
                &mut |event| told_of_the_game(&event, &mut told),
            );
            assert!(rejoined.is_ok(), "{rejoined:?}");
            assert_eq!(told, ["looking"]);

            process.exited.set(true);
            let game_kept = (&mut mailbox, &mut lookout);
            let ended = rejoin(&options, &never, game_kept, &mut link, &mut |_| {});
            assert!(matches!(ended, Err(End::GameClosed(_))), "{ended:?}");
            Ok(())
        })
    }

    /// A session full as the bridge joins again, most often with its own place not yet freed,
    /// is tried again, and the player told so once, until there is room.
    #[test]
    fn a_session_full_as_the_bridge_joins_again_is_waited_out() -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        let config = Config {
            max_players: 1,
            ..Config::default()
        };
        thread::scope(|scope| {
            scope.spawn(|| serve(&socket, config, &stop, |_| {}));
            let _stopping = StopOnDrop(&stop);
            let process = game();
            make_ready(&process)?;
            let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
            let options = options(server);
            let mut people = People::new(&options);
            let mut connection = Connection::join(server, "", 0)?;
            let mut session = Session::new(Instant::now());
            // Someone else takes the one place while this player is away, for two seconds.
            connection.leave();
            let mut other = Connection::join(server, "", 0)?;
            scope.spawn(move || {
                thread::sleep(Duration::from_secs(2));
                other.leave();
            });
            let mut link = Link {
                connection: &mut connection,
                session: &mut session,
                people: &mut people,
            };

            let never = AtomicBool::new(false);
            let game_kept = (&mut mailbox, &mut Lookout::default());
            let rejoined = rejoin(&options, &never, game_kept, &mut link, &mut |_| {});

            assert!(rejoined.is_ok(), "{rejoined:?}");
            let rows = raw(&process, CHAT_ROWS, 8 * text::ROW_BYTES)?;
            let rows = String::from_utf8_lossy(&rows).into_owned();
            assert_eq!(rows.matches("is full").count(), 1, "{rows}");
            Ok(())
        })
    }

    /// The coins the game's Mario collects while the server is away are kept for it as they
    /// come, beyond the few the game's ring holds.
    #[test]
    fn coins_collected_while_the_server_is_away_are_all_kept() -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
            let _stopping = StopOnDrop(&stop);
            let process = game();
            make_ready(&process)?;
            let mailbox = Mailbox::new(N64Ram::new(&process, 0));
            let options = options(server);
            let mut people = People::new(&options);
            let mut connection = Connection::join(server, "", 0)?;
            let me = connection.player();
            let mut session = Session::new(Instant::now());
            let mut link = Link {
                connection: &mut connection,
                session: &mut session,
                people: &mut people,
            };
            let ram = N64Ram::new(&process, 0);
            let ring = layout::MAILBOX_ADDR + layout::MAILBOX_COINS_OUT_OFFSET;
            let collect = |from: u32, to: u32| -> io::Result<()> {
                for count in from..to {
                    let [n0, n1] = u16::try_from(count).unwrap_or(0).to_be_bytes();
                    let entry = ring + 4 + count % layout::COIN_ENTRIES * 8;
                    ram.write(entry, &[0, 9, 1, 1, n0, n1, 0, 0])?;
                    ram.write(ring, &(count + 1).to_be_bytes())?;
                }
                Ok(())
            };

            super::play_alone(&mailbox, &mut link, me, 120, Instant::now())?;
            collect(0, 10)?;
            super::play_alone(&mailbox, &mut link, me, 120, Instant::now())?;
            collect(10, 20)?;
            super::play_alone(&mailbox, &mut link, me, 120, Instant::now())?;

            assert_eq!(link.connection.coins_waiting(), 20);
            Ok(())
        })
    }

    /// Lives lost before the server went and after it came back are counted as one run of
    /// deaths: the count goes on, as the server's games judge by it.
    #[test]
    fn deaths_are_counted_on_across_joining_again() {
        let mut session = Session::new(Instant::now());
        session.vitals.note(4, 0x880);
        session.start_again(Instant::now());
        assert_eq!(session.vitals.note(3, 0x480).deaths, 1);
    }

    /// A host password the server could never take is refused before the game is looked for,
    /// in words the player can act on.
    #[test]
    fn a_host_password_that_cannot_be_sent_is_refused_before_joining() -> io::Result<()> {
        let server = (Ipv4Addr::LOCALHOST, 9).into();
        let (_input, inputs) = mpsc::channel();
        let with = |host_password: String| Options {
            host_password,
            ..options(server)
        };
        for password in ["x".repeat(65), "tab\there".to_owned(), "é".to_owned()] {
            let ran = super::run(&with(password), &AtomicBool::new(false), &inputs, |_| {});
            let Err(error) = ran else {
                return Err(io::Error::other(format!("ran as {ran:?}")));
            };
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            assert_eq!(error.to_string(), super::HOST_PASSWORD_UNSENDABLE);
        }
        assert!(with("x".repeat(64)).check().is_ok());
        assert!(with(String::new()).check().is_ok(), "none at all");
        Ok(())
    }

    #[test]
    fn every_way_a_session_ends_is_said_in_few_enough_words_for_the_sidebar() {
        let failed = || io::Error::other("the system's own words, however long they are");
        let ends = [
            End::Left,
            End::GameClosed(failed()),
            End::OtherGame,
            End::ServerSilent,
            End::Removed(RemoveReason::Kicked),
            End::Removed(RemoveReason::Banned),
            End::Removed(RemoveReason::Ended),
            End::Removed(RemoveReason::Restarting),
            End::Refused(failed()),
            End::NetworkFailing(failed()),
        ];
        for end in ends {
            let headline = end.headline();
            let length = headline.chars().count();
            assert!((1..=HEADLINE_MOST).contains(&length), "{headline}");
            // A few words of its own, not the sentence cut short.
            assert!(!headline.ends_with('.'), "{headline}");
        }
    }

    #[test]
    fn a_player_the_session_leaves_is_told_why_in_the_game() -> io::Result<()> {
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let ended = End::Removed(b3313_protocol::RemoveReason::Ended);

        leave_game(
            &mailbox,
            &mut ShownPlayers::default(),
            &ended,
            false,
            ChatSize::Normal,
        )?;

        assert_eq!(text_at(&process, CHAT_ROWS)?, "- The session was ended.");
        assert_eq!(raw(&process, CHAT_SHOWN, 4)?, [1, 0, 0, 0]);
        // No bridge is left to take the row off again. The game does, when it has counted
        // the lease down, so the lease is left running.
        let lease = raw(&process, BRIDGE_LEASE, 4)?;
        assert!(lease.last().is_some_and(|&frames| frames > 100));
        Ok(())
    }

    #[test]
    fn a_session_that_ends_as_a_line_is_sent_leaves_the_keys_to_be_let_go() -> io::Result<()> {
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let ended = End::Removed(b3313_protocol::RemoveReason::Ended);
        mailbox.write_chat_draft(&text::field("> /end_"))?;

        // The host typed /end: the Enter that sent it is the game's Start button, and is
        // still down when the server's answer ends the session.
        leave_game(
            &mailbox,
            &mut ShownPlayers::default(),
            &ended,
            true,
            ChatSize::Normal,
        )?;

        // No line is left to draw a box round, and the game counts the keys' lease down
        // by itself, with no bridge left to.
        assert_eq!(text_at(&process, CHAT_DRAFT)?, "");
        assert_eq!(raw(&process, CHAT_SHOWN, 4)?, [1, 30, 0, 0]);
        Ok(())
    }

    /// A paused game publishes nothing: its bridge is then to send no state, so the server
    /// has other games run the objects it had.
    #[test]
    fn a_game_that_stops_publishing_its_mario_is_not_running() -> io::Result<()> {
        let process = game();
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut session = Session::new(Instant::now());
        let state = [1; PLAYER_STATE_SIZE];
        let count = || -> io::Result<u32> {
            let published = mailbox.read_local_published()?;
            published
                .map(|(_, count)| count)
                .ok_or_else(|| io::Error::other("nothing published"))
        };

        // A frame or two without a new publishing is nothing; half a second is a stop.
        crate::mailbox::testing::publish(&process, &state, 2)?;
        let mut running = Vec::new();
        for _ in 0..=super::STALLED_AFTER {
            running.push(session.is_game_running(count()?));
        }
        assert_eq!(running.pop(), Some(false));
        assert!(running.iter().all(|&running| running));

        // It goes on as soon as the game does.
        crate::mailbox::testing::publish(&process, &state, 4)?;
        assert!(session.is_game_running(count()?));
        Ok(())
    }

    /// A save state loaded from before the session, or from another, puts another world in
    /// the game, which goes on making its levels from it while the server sends the right one.
    #[test]
    fn the_sessions_world_is_put_back_in_a_game_that_has_another() -> io::Result<()> {
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut session = Session::new(Instant::now());
        let world = [7; WORLD_INPUTS_SIZE];
        let world_at = len::MAILBOX_SESSION_WORLD_OFFSET;
        let in_game = || raw(&process, world_at, WORLD_INPUTS_SIZE);

        session.take_world(&mailbox, Box::new(world))?;
        assert_eq!(in_game()?, world);

        // Sent again while the game has it: left alone, as a write could tear a read of it.
        crate::mailbox::testing::written(&process);
        session.take_world(&mailbox, Box::new(world))?;
        assert_eq!(
            crate::mailbox::testing::written(&process),
            Vec::<usize>::new()
        );

        // The save state, as from before the game had a session world.
        let address = layout::MAILBOX_ADDR + layout::MAILBOX_SESSION_WORLD_OFFSET;
        N64Ram::new(&process, 0).write(address, &[0; WORLD_INPUTS_SIZE])?;
        session.take_world(&mailbox, Box::new(world))?;
        assert_eq!(in_game()?, world);
        Ok(())
    }

    #[test]
    fn joining_again_is_given_up_only_for_failures_in_a_quick_run() {
        let start = Instant::now();
        let mut faults = super::Faults::default();
        // Now and then, as a network that drops does: joined again every time.
        for minute in 0..10 {
            assert!(!faults.is_one_too_many(start + Duration::from_mins(minute)));
        }
        // One after another: the fourth ends it.
        let run = start + Duration::from_hours(1);
        let ends: Vec<bool> = (0..4)
            .map(|second| faults.is_one_too_many(run + Duration::from_secs(second)))
            .collect();
        assert_eq!(ends, [false, false, false, true]);
    }

    #[test]
    fn leaving_takes_the_session_out_of_the_game() -> io::Result<()> {
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let me = PlayerId::new(0).ok_or_else(|| io::Error::other("no player 0"))?;
        let other = PlayerId::new(1).ok_or_else(|| io::Error::other("no player 1"))?;
        let gold = Outfit::named("gold").ok_or_else(|| io::Error::other("no gold"))?;

        // A session as the game has it: another player, a name and an outfit, a line of chat
        // on screen, and an area whose objects all but one are other games' to run.
        let mut shown = ShownPlayers::default();
        apply_snapshot(&mailbox, me, &[(other, [7; PLAYER_STATE_SIZE])], &mut shown)?;
        let mine = Person {
            role: Role::Host,
            outfit: gold,
            name: "Luigi",
        };
        mailbox.write_people(&mine, &[])?;
        for row in text::rows("Luigi: hello", ChatSize::Normal) {
            mailbox.write_chat_row(0, &row)?;
        }
        mailbox.show_chat(1, false, ChatSize::Normal)?;
        let mut owned = ObjectSet::default();
        owned.insert(3);
        mailbox.write_objects_owned((9, 1), &owned, &ObjectSet::default())?;
        mailbox.write_session_progress(&Progress::from_bytes([0xFF; PROGRESS_SIZE]))?;

        leave_game(&mailbox, &mut shown, &End::Left, false, ChatSize::Normal)?;

        // The game takes a sequence of nothing for no progress to add to a save.
        let progress = len::MAILBOX_PROGRESS_IN_OFFSET + len::PROGRESS_SEQUENCE_OFFSET;
        assert_eq!(raw(&process, progress, 4)?, [0; 4]);

        assert_eq!(raw(&process, FIRST_REMOTE_PLAYER, 4)?.first(), Some(&0));
        assert_eq!(raw(&process, CHAT_SHOWN, 4)?.first(), Some(&0));
        // Nobody has a name, a role or an outfit: Mario wears the game's own colors again.
        let people = raw(&process, PEOPLE, len::PEOPLE_SEQUENCE_OFFSET)?;
        assert!(people.iter().all(|&byte| byte == 0));
        // The game takes its word on who runs what only for the level it is in, and no level
        // has a negative number, so every object runs as it would in a game alone.
        let place = raw(&process, OBJECTS_OWNED, 4)?;
        let level = place.first_chunk().map(|bytes| i16::from_be_bytes(*bytes));
        assert!(level.is_some_and(|level| level < 0));
        // Each record is whole: an odd sequence would have the game ignore it.
        for sequence_at in [
            OBJECTS_OWNED + len::OBJECTS_OWNED_SEQUENCE_OFFSET,
            PEOPLE + len::PEOPLE_SEQUENCE_OFFSET,
        ] {
            let sequence = raw(&process, sequence_at, 4)?;
            assert_eq!(sequence.last().map(|low| low % 2), Some(0));
        }
        Ok(())
    }

    /// Steps a session with no other player in it until `done`, for a second at most.
    fn step_until(
        session: &mut Session,
        mailbox: &Mailbox<'_, crate::ram::testing::FakeProcess>,
        connection: &mut Connection,
        people: &mut People,
        done: impl Fn() -> io::Result<bool>,
    ) -> io::Result<bool> {
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            session.step(
                mailbox,
                connection,
                Instant::now(),
                people,
                &mut |_| {},
                false,
            )?;
            if done()? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// A game that is reset counts its rings from nothing: a place the bridge kept in one
    /// would be far ahead of the game's, and what the bridge wrote there never taken.
    #[test]
    fn a_game_started_again_has_its_rings_read_anew() -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
            let _stopping = StopOnDrop(&stop);
            let process = game();
            make_ready(&process)?;
            let mailbox = Mailbox::new(N64Ram::new(&process, 0));
            let mut people = People::new(&options(server));
            let mut connection = Connection::join(server, "", 0)?;
            let mut session = Session::new(Instant::now());
            let mut advance = |session: &mut Session| {
                let now = Instant::now();
                session.step(
                    &mailbox,
                    &mut connection,
                    now,
                    &mut people,
                    &mut |_| {},
                    false,
                )
            };
            advance(&mut session)?;

            // Far into the game's rings, as after a long session; then the game is reset,
            // and for a moment has no mailbox.
            let far = Some(4000);
            session.rings.in_count = far;
            N64Ram::new(&process, 0).write(layout::MAILBOX_ADDR, &[0; 4])?;
            advance(&mut session)?;
            assert_eq!(session.rings.in_count, far, "kept while there is no game");

            make_ready(&process)?;
            advance(&mut session)?;
            assert_ne!(session.rings.in_count, far);
            Ok(())
        })
    }

    #[test]
    fn the_game_is_told_its_bridge_is_here_for_as_long_as_it_is() -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
            let _stopping = StopOnDrop(&stop);
            let process = game();
            make_ready(&process)?;
            let mailbox = Mailbox::new(N64Ram::new(&process, 0));
            let mut people = People::new(&options(server));
            let mut connection = Connection::join(server, "", 0)?;
            let mut session = Session::new(Instant::now());
            let lease = || -> io::Result<Option<u8>> {
                Ok(raw(&process, BRIDGE_LEASE, 4)?.last().copied())
            };
            let is_fresh = || Ok(lease()?.is_some_and(|frames| frames > 100));

            let given = step_until(
                &mut session,
                &mailbox,
                &mut connection,
                &mut people,
                is_fresh,
            )?;
            assert!(given);

            // The game counts it down as it runs, and the bridge puts it back.
            N64Ram::new(&process, 0).write(BRIDGE_LEASE_ADDRESS, &1_u32.to_be_bytes())?;
            let renewed = step_until(
                &mut session,
                &mailbox,
                &mut connection,
                &mut people,
                is_fresh,
            )?;
            assert!(renewed);

            // A bridge that leaves says so at once, and does not leave the game to find out.
            leave_game(
                &mailbox,
                &mut session.shown,
                &End::Left,
                false,
                ChatSize::Normal,
            )?;
            assert_eq!(lease()?, Some(0));
            Ok(())
        })
    }

    #[test]
    fn leaving_writes_nothing_to_a_game_that_is_not_the_multiplayer_one() -> io::Result<()> {
        let process = game();
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));

        leave_game(
            &mailbox,
            &mut ShownPlayers::default(),
            &End::Left,
            false,
            ChatSize::Normal,
        )?;

        assert!(process.bytes.borrow().iter().all(|&byte| byte == 0));
        Ok(())
    }

    #[test]
    fn a_game_not_ready_still_paces_the_loop() -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
            let _stopping = StopOnDrop(&stop);
            // Never made ready, as a game being reset is for a moment, or another ROM for good.
            let process = game();
            let mailbox = Mailbox::new(N64Ram::new(&process, 0));
            let mut people = People::new(&options(server));
            let mut connection = Connection::join(server, "", 0)?;
            let mut session = Session::new(Instant::now());

            let span = Duration::from_millis(300);
            let deadline = Instant::now() + span;
            let mut steps = 0_u32;
            while Instant::now() < deadline {
                session.step(
                    &mailbox,
                    &mut connection,
                    Instant::now(),
                    &mut people,
                    &mut |_| {},
                    false,
                )?;
                steps += 1;
            }
            // Each step waits for the next send or frame, as it does with the game ready; a
            // loop that did not would take a whole core and read the game's RAM thousands of
            // times a second.
            // The frames are the shorter of the two; a few times as many steps is still paced.
            let paced = span.as_millis() / super::FRAME_INTERVAL.as_millis();
            assert!(u128::from(steps) <= paced * 3, "{steps} steps in {span:?}");
            Ok(())
        })
    }

    #[test]
    fn other_players_are_not_written_to_a_game_that_is_not_the_multiplayer_one() -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
            let _stopping = StopOnDrop(&stop);
            // Never made ready: a game without the mailbox, whose RAM here is its own.
            let process = game();
            let mailbox = Mailbox::new(N64Ram::new(&process, 0));
            let mut people = People::new(&options(server));
            let mut connection = Connection::join(server, "", 0)?;
            let mut other = Connection::join(server, "", 0)?;
            let mut session = Session::new(Instant::now());

            // Long enough for the other player, who is elsewhere to a game in no level, to be
            // sent and then drawn.
            let deadline = Instant::now() + Duration::from_millis(1500);
            let mut next_state = Instant::now();
            while Instant::now() < deadline {
                let now = Instant::now();
                if now >= next_state {
                    other.send_state([1; PLAYER_STATE_SIZE])?;
                    next_state = now + TICK_INTERVAL;
                }
                other.poll(now)?;
                session.step(
                    &mailbox,
                    &mut connection,
                    now,
                    &mut people,
                    &mut |_| {},
                    false,
                )?;
            }

            assert!(process.bytes.borrow().iter().all(|&byte| byte == 0));

            // The player, who sees nobody, is told why: once, and that the game has no
            // mailbox at all.
            let mut told = Vec::new();
            for later in [super::WRONG_ROM_AFTER, super::WRONG_ROM_AFTER * 2] {
                let now = Instant::now() + later;
                let mut note = |event| {
                    if let Event::WrongRom(found) = event {
                        told.push(found);
                    }
                };
                session.step(
                    &mailbox,
                    &mut connection,
                    now,
                    &mut people,
                    &mut note,
                    false,
                )?;
            }
            assert_eq!(told, [None]);
            Ok(())
        })
    }
}
