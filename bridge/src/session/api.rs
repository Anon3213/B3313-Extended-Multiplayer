//! What a session is given and what it says: its options, what it reports as it goes, why it
//! ended, and what the player does in it from outside the game, with the words the player is
//! told of them.

use crate::assist::BotNotice;
use crate::client::Playing;
use crate::text::ChatSize;
use b3313_protocol::metrics::LinkReport;
use b3313_protocol::secure::PublicKey;
use b3313_protocol::{
    Claim, GameSettings, HitKind, Outfit, PlayerId, RemoveReason, RosterEntry, Rules, Terms,
};
use std::io;
use std::net::SocketAddr;
use std::time::Duration;

/// What a session needs: the start of the multiplayer ROM, to find the game in the emulator's
/// memory, the emulator's process, and the server to join.
#[derive(Clone, Debug)]
pub struct Options {
    /// The multiplayer ROM's first 0x1040 bytes (`join::rom_for_session`), which hold the
    /// game's code the session knows the game by in the emulator's memory; more is not read.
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
    /// `typing::CHAT_LINES_MIN` to `typing::CHAT_LINES_MAX`, all of them; opening the chat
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
    /// The link a recompiled game started for the session connects to, through which its Lua
    /// mods share their tables with the session (`crate::mod_link`); none for any other game.
    pub mod_link: Option<crate::mod_link::ModListener>,
}

/// What the player is told of a host password the server could never be given.
pub(super) const HOST_PASSWORD_UNSENDABLE: &str = "The host password may hold only plain characters \
    (letters, digits, punctuation and spaces), up to 64 of them";
// The words name the protocol's limit.
const _: () = assert!(b3313_protocol::MAX_HOST_PASSWORD_LENGTH == 64);

/// Refuses a host password the server can never be told, which would make its player the host
/// of nothing: one of characters other than printable ASCII, or too long.
///
/// # Errors
/// Fails so, with `HOST_PASSWORD_UNSENDABLE`.
pub(crate) fn check_host_password(password: &str) -> io::Result<()> {
    if b3313_protocol::chat::is_sendable_host_password(password.as_bytes()) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            HOST_PASSWORD_UNSENDABLE,
        ))
    }
}

impl Options {
    /// Refuses options the session could not be played with, before anything is started.
    ///
    /// # Errors
    /// Fails for a host password the server can never be told (`check_host_password`).
    pub(super) fn check(&self) -> io::Result<()> {
        check_host_password(&self.host_password)
    }

    /// What the bridge joins with, its game being the version numbered `game`.
    pub(super) const fn playing(&self, game: u8) -> Playing {
        Playing {
            game,
            claim: Claim::of(Terms {
                save: self.save,
                mods: 0,
            }),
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
    /// The player changed how their game shows the chat, the minimap and the timer, or the keys
    /// for them, in the recompiled game's menu: all of those settings as they now are, and as
    /// they were before, so that only those changed there are kept (one changed elsewhere
    /// meanwhile, as in the panel, stays). They hold for this session already; whoever keeps
    /// the player's settings has the next begin so.
    Personal {
        now: crate::game_menu::Personal,
        before: crate::game_menu::Personal,
    },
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
    /// How the game plays in the session, each time the server says it is other than the bridge
    /// knew: as the game plays alone until the server says otherwise. The bridge gives it to
    /// the game itself; whoever shows the session only learns of it.
    GameSettings(GameSettings),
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
