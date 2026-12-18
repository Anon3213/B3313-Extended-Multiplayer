//! The commands a player types in the chat, as the session reads them, and what `/help` tells
//! each kind of player.

use super::People;
use crate::commands::{self, Rule};
use b3313_protocol::{Message, PlayerId, Role, Setting, rules};

/// What the chat's `/help` says to every player, a line to each message. Each line is short
/// enough to be one row of the chat in the game, which is 200 pixels wide and shows six.
const HELP: &[&str] = &[
    "/list: who is here. /color: your colors.",
    "/name <new name> renames you.",
    "/ping marks you on others' minimaps.",
    "/rules: what this session allows.",
    "/settings: how the game plays here.",
    "/timer: the time, and stars this run.",
];
/// What it says after `HELP` to the host alone, before the moderators' lines.
const HOST_RULES_HELP: &[&str] = &[
    "/allow, /forbid a rule in /rules.",
    "/setting <name> <value>: see /settings.",
    "/timer start, stop or reset: the timer.",
];
/// What it says to the moderators and the host: the host's own lines go between the two.
const KICK_HELP: &str = "/kick <player>, /ban <player>.";
const ROLES_HELP: &str = "/mod, /unmod, /host <player>.";
const PLAYER_HELP: &str = "<player>: a name, or a number in /list.";
/// What it says to the host last: the games.
const GAMES_HELP: &[&str] = &[
    "/hide [player]: start hide-and-seek,",
    "45s to hide, 8m to seek if given.",
    "/race [15m] [new] [many]: star race,",
    "new: for one nobody has collected,",
    "many: one star after another.",
    "/hunt [players] [2 runners] [3 stars]",
    "[1 life] [20m]: runners and hunters.",
    "/whereami [3 rounds] [15s] [4m]: find",
    "your way to a place you were shown.",
    "/tag [player] [3m]: pass on being it;",
    "whoever is it longest loses.",
    "/endgame ends the game early.",
    "/end ends the session for everyone.",
];

/// A player named in a chat command: by number, as `/list` shows, or by name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Number(u8),
    Name(String),
}

impl Target {
    /// The player `words` name: a number, as `/list` shows, or else a name.
    #[must_use]
    pub fn named(words: &str) -> Self {
        words
            .parse()
            .map_or_else(|_| Self::Name(words.to_owned()), Self::Number)
    }
}

/// A command given in the chat, as `/kick Luigi`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatCommand {
    Help,
    List,
    Kick(Target),
    Ban(Target),
    /// Make a player a moderator.
    Mod(Target),
    /// Make a moderator an ordinary player again.
    Unmod(Target),
    /// Pass the host's role on to a player.
    Host(Target),
    /// Wear the outfit named, or list the outfits if none is.
    Color(String),
    /// Take the name given, or be told one's own if none is.
    Name(String),
    /// End the session for everyone.
    End,
    /// Be told what the session allows.
    Rules,
    /// Let the session's players do what a rule covers again.
    Allow(rules::Rule),
    /// Turn what a rule covers off for the session's players.
    Forbid(rules::Rule),
    /// Be told how the game plays in the session.
    Settings,
    /// Change how the game plays in the session: the setting and the word of its new value.
    Setting(Setting, String),
    /// Mark one's place on the minimaps of the others in one's level.
    Ping,
    /// Start a game of hide-and-seek.
    Hide(crate::hide_and_seek::Start),
    /// Start a race to one star.
    Race(crate::race::Start),
    /// Start a hunt.
    Hunt(crate::hunt::Start),
    /// Start a game of "Where am I?".
    WhereAmI(crate::where_am_i::Start),
    /// Start a game of tag.
    Tag(crate::tag::Start),
    /// End the game being played.
    EndGame,
    /// Be told what the session's timer reads, or start, stop or reset it.
    Timer(crate::timer::Order),
}

impl ChatCommand {
    /// Reads a chat message that starts with `/`, by the table of `commands`.
    ///
    /// # Errors
    /// Fails, with a line for the player who typed it, on anything that is not a command.
    pub fn parse(text: &str) -> Result<Self, String> {
        commands::read(text).map(|(command, _)| command)
    }
}

/// What came of something a player said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Spoken {
    /// A repeat, or more than the player may say yet.
    Nothing,
    /// Sent on to everyone.
    Chat(Message),
    /// A command, for the session to carry out if the player's role is one that may give it.
    Command(ChatCommand, Rule),
}

impl People {
    /// What `/help` tells `player`, a line to each message.
    #[must_use]
    pub fn help_for(&self, player: PlayerId) -> Vec<&'static str> {
        help(self.role_of(player))
    }
}

/// What `/help` tells a player of `role`, a line to each message.
pub(crate) fn help(role: Role) -> Vec<&'static str> {
    let mut lines = HELP.to_vec();
    match role {
        Role::Player => {}
        Role::Moderator => lines.extend([KICK_HELP, PLAYER_HELP]),
        Role::Host => {
            lines.extend(HOST_RULES_HELP);
            lines.extend([KICK_HELP, ROLES_HELP, PLAYER_HELP]);
            lines.extend(GAMES_HELP);
        }
    }
    lines
}
