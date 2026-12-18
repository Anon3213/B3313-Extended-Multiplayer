//! Commands the server's owner types into its console: its own, and by the table of
//! `commands` those it shares with the chat.

use crate::SERVER_NAME;
use crate::commands::{self, AtConsole};
use crate::hide_and_seek::Start;
use b3313_protocol::{MAX_MESSAGE_LENGTH, Message, PlayerId, Rule, Setting, game};
use std::net::IpAddr;

/// What the console's `help` prints, up to the versions' words.
const HELP: &str = "Commands: list | status | kick <player> | ban <player or IP address> \
                        | unban <IP address> | bans | mod <player> | unmod <player> | \
                        host <player> | allow <rule> | forbid <rule> | settings | \
                        setting <setting> <value> | say <message> | \
                        reset [stars] | \
                        hide [player] [30s] [3m] | race [10m] [new] [many] | \
                        hunt [players] [2 runners] [3 stars] [1 life] [20m] | \
                        whereami [3 rounds] [15s] [4m] | tag [player] [3m] | endgame | \
                        timer [start | stop | reset] | invite \
                        | restart | end. A player is their number from list, or their name; a \
                        rule is warps, bots, hits, mods or modwrites, which status shows; a \
                        setting is bumping, knockback, on_star, pause_anywhere, skip_intro \
                        or nametags, which settings shows with its value; \
                        hide starts \
                        hide-and-seek, \
                        the player named among the first seekers, with seconds to hide and \
                        minutes to seek; race starts a race to one star the players collected, \
                        or with new one seen that nobody has, for the minutes given, and with \
                        many to one star after another; hunt has runners, those named (commas \
                        between) and more chosen at random, collect stars while the others \
                        hunt them; whereami shows everyone a place, takes them back to where \
                        the first player in a level stands, and has them find their way there; \
                        tag has the player named, or one chosen at random, be it, passed on by \
                        a touch or hit, and whoever is it longest in the minutes given loses; \
                        endgame ends any game; timer says what the session's timer reads and \
                        the stars each player collected since it was reset, and starts, stops \
                        or resets it; reset empties the shared progress and the stars and places \
                        recorded, and reset stars those alone. The server has a \
                        session for each version of the game: begin a command with a \
                        version's word (";
/// What `help` prints after the versions' words.
const HELP_AFTER_WORDS: &str = " for a version this server does not know) to mean that \
                                session alone, as `a2ae kick 3` or `v102h3 reset`.";

/// What the console's `help` prints.
#[must_use]
pub fn help() -> String {
    format!("{HELP}{}{HELP_AFTER_WORDS}", game::words())
}

/// The longest message `say` takes: a line of the chat, less the mark before it that tells
/// the players it is the server's.
const MOST_SAID: usize = MAX_MESSAGE_LENGTH - "[] ".len() - SERVER_NAME.len();

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Show who is in the session: numbers, names, roles, addresses and links.
    List,
    /// Sum the session up: players, the host, tick times, traffic, password and bans.
    Status,
    /// Show the IP addresses banned.
    Bans,
    /// Show who can join and the join code to give players: the panel shows its invites.
    /// Carried out by the program that runs the server, which knows where players reach it;
    /// `serve` ignores it.
    Invite,
    /// Remove a player; they may join again.
    Kick(PlayerId),
    /// Remove a player and refuse their IP address from now on.
    Ban(PlayerId),
    /// Refuse an IP address from now on, removing anyone playing from it.
    BanAddress(IpAddr),
    /// Let a banned IP address join again.
    Unban(IpAddr),
    /// Make a player a moderator, who may kick and ban from the chat.
    Mod(PlayerId),
    /// Make a moderator an ordinary player again.
    Unmod(PlayerId),
    /// Make a player the host; whoever was is an ordinary player again.
    Host(PlayerId),
    /// Let the players of a session do what the rule covers again; of every session with
    /// none named, and of those begun later, until the server stops.
    Allow(Rule),
    /// Turn what the rule covers off, as `Allow` turns it on.
    Forbid(Rule),
    /// Say how the game plays in a session, as its players do with `/settings`.
    Settings,
    /// Change how the game plays in a session, as its host does with `/setting`: the setting
    /// and the word of its new value, which `commands::setting_named` has checked. Of every
    /// session with none named, and of those begun later, until the server stops.
    Setting(Setting, String),
    /// Start a game of hide-and-seek in a session, as its host does with `/hide`.
    Hide(Start),
    /// Start a race to one star in a session, as its host does with `/race`.
    Race(crate::race::Start),
    /// Start a hunt in a session, as its host does with `/hunt`.
    Hunt(crate::hunt::Start),
    /// Start a game of "Where am I?" in a session, as its host does with `/whereami`.
    WhereAmI(crate::where_am_i::Start),
    /// Start a game of tag in a session, as its host does with `/tag`.
    Tag(crate::tag::Start),
    /// End the game a session plays, as its host does with `/endgame`.
    EndGame,
    /// Say what a session's timer reads, or start, stop or reset it, as its host does with
    /// `/timer`.
    Timer(crate::timer::Order),
    /// Say something to everyone in the chat, as the server.
    Say(Message),
    /// Empty the progress a session's players share, in its kept save too, and the stars it
    /// knows of, and end the session for whoever is in it: one left in would hand the old
    /// progress straight back.
    Reset,
    /// Empty the record of stars and places a game's races, hunts and "Where am I?" go by, in
    /// its file too, leaving the shared progress and the session as they are.
    ResetStars,
    /// End the session: every player is told it has ended. Of one game's session, it begins
    /// afresh with whoever joins next; of the whole server's, the server stops, unless a
    /// service manager starts it again, as the Linux service does.
    End,
    /// Stop the server to start it again: every player's bridge is told to join again by
    /// itself. Whoever sends it starts the server again, with its settings read anew: the
    /// panel, or `b3313-server`, which checks the settings file before it sends it.
    Restart,
}

impl Command {
    /// A command that names a player as it is typed, such as `kick 3`, to show whoever typed
    /// it how to say which session is meant; the word alone for any other.
    #[must_use]
    pub fn as_typed(&self) -> String {
        let of = |word: &str, player: &PlayerId| format!("{word} {}", player.get());
        match self {
            Self::Kick(player) => of("kick", player),
            Self::Ban(player) => of("ban", player),
            Self::Mod(player) => of("mod", player),
            Self::Unmod(player) => of("unmod", player),
            Self::Host(player) => of("host", player),
            Self::Timer(order) => order.as_typed(),
            _ => "the command".to_owned(),
        }
    }

    /// Reads one console line, such as `kick 3`. A slash before the command, as the chat's
    /// commands have, is allowed, so nobody need remember which place wants which.
    ///
    /// # Errors
    /// Fails, with a message for whoever typed it, on anything that is not a command.
    pub fn parse(line: &str) -> Result<Self, String> {
        let line = line.trim_start();
        let line = line.strip_prefix('/').unwrap_or(line).trim_start();
        // The command's word in any case, as the chat's.
        let command = line.split_whitespace().next().map(str::to_ascii_lowercase);
        let words: Vec<&str> = command
            .as_deref()
            .into_iter()
            .chain(line.split_whitespace().skip(1))
            .collect();
        let player = |word: &str| {
            word.parse()
                .ok()
                .and_then(PlayerId::new)
                .ok_or_else(|| format!("{word} is not a player number; `list` shows them"))
        };
        match words.as_slice() {
            // The message as typed, with its own spacing, after the word.
            ["say", _, ..] => {
                let said = line.get("say".len()..).unwrap_or_default();
                let said = said.trim();
                // Said so here, as the chat would cut the line's end off without a word.
                if said.chars().count() > MOST_SAID {
                    return Err(format!(
                        "say takes at most {MOST_SAID} characters, to fit a line of the chat"
                    ));
                }
                Message::new(said)
                    .map(Self::Say)
                    .ok_or_else(|| "say needs a message in plain letters".to_owned())
            }
            // No IP address is a bare number, so the two cannot be confused.
            ["ban", target] => match target.parse() {
                Ok(address) => Ok(Self::BanAddress(address)),
                Err(_) => player(target)
                    .map(Self::Ban)
                    .map_err(|_| format!("{target} is not a player number or an IP address")),
            },
            ["unban", address] => address
                .parse()
                .map(Self::Unban)
                .map_err(|_| format!("{address} is not an IP address")),
            // The console's own, which the chat has not.
            ["status"] => Ok(Self::Status),
            ["reset"] => Ok(Self::Reset),
            ["reset", which] if which.eq_ignore_ascii_case("stars") => Ok(Self::ResetStars),
            ["bans"] => Ok(Self::Bans),
            ["invite"] => Ok(Self::Invite),
            ["restart"] => Ok(Self::Restart),
            // The words the console shares with the chat, taking a player by number.
            [word, rest @ ..] => match (commands::at_console(word), rest) {
                (Some(AtConsole::Alone(command)), []) => Ok(command()),
                (Some(AtConsole::Player(command)), [number]) => Ok(command(player(number)?)),
                (Some(AtConsole::Rule(command)), [] | [_]) => {
                    let named = rest.first().copied().unwrap_or_default();
                    commands::rule_named(word, named).map(command)
                }
                (Some(AtConsole::Setting(command)), _) => {
                    commands::setting_named(word, &rest.join(" "))
                        .map(|(setting, value)| command(setting, value))
                }
                (Some(AtConsole::Game(command)), _) => command(&rest.join(" ")),
                (Some(AtConsole::Timer(command)), [] | [_]) => {
                    crate::timer::Order::parse(&rest.join(" ")).map(command)
                }
                _ => Err(help()),
            },
            [] => Err(help()),
        }
    }
}

/// A command, and which of the server's sessions it is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Order {
    /// The game whose session is meant, as `b3313_protocol::game` numbers them, 0 being the
    /// session of the games not known. None leaves it to the command: `list`, `status` and
    /// `say` are then of every session, `reset` of every save, `end` stops the server, and a
    /// command that names a player is of the one session that has players.
    pub game: Option<u8>,
    pub command: Command,
}

impl Order {
    /// A command for the session of `game`.
    #[must_use]
    pub const fn of_game(game: u8, command: Command) -> Self {
        Self {
            game: Some(game),
            command,
        }
    }

    /// Reads one console line, which may begin with a game's word to mean that game's
    /// session: `a2ae kick 3`, or `kick 3`.
    ///
    /// # Errors
    /// Fails, with a message for whoever typed it, on anything that is not a command.
    pub fn parse(line: &str) -> Result<Self, String> {
        let (game, command) = split_game(line);
        Ok(Self {
            game,
            command: Command::parse(command)?,
        })
    }
}

/// A command with no game named.
impl From<Command> for Order {
    fn from(command: Command) -> Self {
        Self {
            game: None,
            command,
        }
    }
}

/// A console line's game, if it begins with a game's word, and the rest of it. A slash may
/// come before the word, as before a command.
#[must_use]
pub fn split_game(line: &str) -> (Option<u8>, &str) {
    let line = line.trim();
    let unslashed = line.strip_prefix('/').unwrap_or(line).trim_start();
    let (word, rest) = unslashed.split_once(' ').unwrap_or((unslashed, ""));
    match game::by_word(word) {
        Some(number) => (Some(number), rest.trim_start()),
        None => (None, line),
    }
}

/// A command typed at the console or into the panel's Server chat, with a player it names by
/// name given by number instead, and the game of that player's session before it, which is
/// how `Order::parse` takes one: `kick Luigi` as `a2ae kick 3`, and `/kick Luigi` as
/// `a2ae /kick 3`. The players' own chat takes a name, so the server owner's places must, or
/// the same line would work in one and not the other. Anything else is as typed; `players`
/// are those in the server's sessions, by game, number and name. A line that begins with a
/// game's word looks for the name in that game's session alone. Whoever knows the players of
/// one session only, and not which game it plays, as a player who hosts from a command line
/// does, gives them with no game, and the line then names none either.
///
/// # Errors
/// Fails, with a line for whoever typed it, if nobody playing has the name, or players of
/// two sessions have.
pub fn with_numbers<'a>(
    typed: &str,
    players: impl Iterator<Item = (Option<u8>, PlayerId, &'a str)>,
) -> Result<String, String> {
    let line = typed.trim();
    let (in_game, rest) = split_game(line);
    let (command, who) = rest.split_once(' ').unwrap_or((rest, ""));
    let who = who.trim();
    let bare = command.strip_prefix('/').unwrap_or(command);
    // A number is a player's already, and an address is one to ban.
    let is_named = !who.is_empty() && who.parse::<u8>().is_err() && who.parse::<IpAddr>().is_err();
    if !(commands::names_a_player(bare) && is_named) {
        return Ok(line.to_owned());
    }
    let is_meant = |game: Option<u8>| match (in_game, game) {
        (Some(meant), Some(game)) => meant == game,
        _ => true,
    };
    let called: Vec<(Option<u8>, PlayerId)> = players
        .filter(|(game, _, name)| is_meant(*game) && name.eq_ignore_ascii_case(who))
        .map(|(game, player, _)| (game, player))
        .collect();
    match called.as_slice() {
        [] => Err(format!("Nobody playing is called {who}.")),
        [(game, player)] => Ok(match game.or(in_game) {
            Some(game) => format!("{} {command} {}", game::word(game), player.get()),
            None => format!("{command} {}", player.get()),
        }),
        [(game, _), ..] => Err(format!(
            "Players of more than one session are called {who}: begin with the version, as \
             `{} {command} {who}`.",
            game::word(game.unwrap_or_default())
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Order, help, split_game, with_numbers};
    use b3313_protocol::{Message, PlayerId};
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    fn id(value: u8) -> PlayerId {
        PlayerId::new(value).unwrap_or_else(|| unreachable!())
    }

    #[test]
    fn commands_are_read_with_their_arguments() {
        assert_eq!(Command::parse("list"), Ok(Command::List));
        assert_eq!(Command::parse("  kick   3 "), Ok(Command::Kick(id(3))));
        assert_eq!(Command::parse("ban 15"), Ok(Command::Ban(id(15))));
        let address = IpAddr::from(Ipv4Addr::new(192, 168, 1, 20));
        let unban = Command::parse("unban 192.168.1.20");
        assert_eq!(unban, Ok(Command::Unban(address)));
        let ban = Command::parse("ban 192.168.1.20");
        assert_eq!(ban, Ok(Command::BanAddress(address)));
        let ipv6 = Command::parse("ban ::1").ok();
        assert_eq!(ipv6, Some(Command::BanAddress(Ipv6Addr::LOCALHOST.into())));
        assert_eq!(Command::parse("mod 2"), Ok(Command::Mod(id(2))));
        assert_eq!(Command::parse("unmod 2"), Ok(Command::Unmod(id(2))));
        assert_eq!(Command::parse("host 2"), Ok(Command::Host(id(2))));
        let said = Command::parse(" say  back in  five ");
        assert_eq!(
            said,
            Message::new("back in  five")
                .map(Command::Say)
                .ok_or_else(String::new)
        );
        assert!(Command::parse("say").is_err());
        assert!(Command::parse("/ say hello").is_ok());
        let fits = format!("say {}", "a".repeat(super::MOST_SAID));
        assert!(Command::parse(&fits).is_ok());
        assert!(Command::parse(&format!("{fits}a")).is_err());
        assert_eq!(Command::parse("end"), Ok(Command::End));
    }

    #[test]
    fn a_command_may_start_with_the_chats_slash() {
        assert_eq!(Command::parse("/end"), Ok(Command::End));
        assert_eq!(Command::parse(" /kick 3"), Ok(Command::Kick(id(3))));
        let said = Command::parse("/say hello");
        assert_eq!(
            said,
            Message::new("hello")
                .map(Command::Say)
                .ok_or_else(String::new)
        );
        // Only one, and only before the command: this is no command.
        assert_eq!(Command::parse("//end"), Err(help()));
    }

    #[test]
    fn the_consoles_own_commands_are_read() {
        assert_eq!(Command::parse("status"), Ok(Command::Status));
        assert_eq!(Command::parse("bans"), Ok(Command::Bans));
        assert_eq!(Command::parse("/invite"), Ok(Command::Invite));
        assert_eq!(Command::parse("restart"), Ok(Command::Restart));
        assert_eq!(Command::parse("reset Stars"), Ok(Command::ResetStars));
        assert_eq!(
            Order::parse("a2ae /reset stars"),
            Ok(Order::of_game(1, Command::ResetStars))
        );
        assert_eq!(Command::parse("reset everything"), Err(help()));
        for word in ["status", "bans", "invite", "restart", "reset stars"] {
            assert!(help().contains(word), "{word}");
        }
    }

    #[test]
    fn a_line_may_begin_with_a_games_word_to_mean_its_session() {
        let kick = Order::parse("a2ae kick 3");
        assert_eq!(kick, Ok(Order::of_game(1, Command::Kick(id(3)))));
        // In any case, with the chat's slash before the word or the command, and the game
        // this server does not know by `other`.
        let reset = Order::parse(" /V102H3  reset ");
        assert_eq!(reset, Ok(Order::of_game(2, Command::Reset)));
        let end = Order::parse("v102h3ua /end");
        assert_eq!(end, Ok(Order::of_game(3, Command::End)));
        let list = Order::parse("other list");
        assert_eq!(list, Ok(Order::of_game(0, Command::List)));
        // With none, the command is left to say what it is of.
        assert_eq!(Order::parse("reset"), Ok(Command::Reset.into()));
        assert_eq!(Order::parse("kick 3"), Ok(Command::Kick(id(3)).into()));
        // A word alone is no command, and what is no game's word is the command's own.
        assert_eq!(Order::parse("a2ae"), Err(help()));
        assert_eq!(Order::parse("a2ae a2ae list"), Err(help()));
        assert_eq!(split_game("say a2ae is up"), (None, "say a2ae is up"));
        for word in ["reset", "a2ae", "v102h3", "v102h3ua", "other"] {
            assert!(help().contains(word), "{word}");
        }
    }

    #[test]
    fn a_player_may_be_named_by_name_as_in_the_players_chat() {
        let luigi = PlayerId::new(3);
        let players = || luigi.map(|id| (Some(2), id, "Luigi")).into_iter();

        assert_eq!(
            with_numbers("/kick luigi", players()),
            Ok("v102h3 /kick 3".to_owned())
        );
        assert_eq!(
            with_numbers("kick luigi", players()),
            Ok("v102h3 kick 3".to_owned())
        );
        assert_eq!(
            with_numbers(" /mod  Luigi ", players()),
            Ok("v102h3 /mod 3".to_owned())
        );
        assert_eq!(
            with_numbers("host Luigi", players()),
            Ok("v102h3 host 3".to_owned())
        );
        // The command's word in any case, as the chat takes it.
        assert_eq!(
            with_numbers("/Kick luigi", players()),
            Ok("v102h3 /Kick 3".to_owned())
        );
        // What it gives is what `Order::parse` takes.
        let given = with_numbers("/kick luigi", players()).and_then(|line| Order::parse(&line));
        assert_eq!(given, Ok(Order::of_game(2, Command::Kick(id(3)))));
        // A number, an address and a command that names nobody are as typed.
        assert_eq!(with_numbers("kick 5", players()), Ok("kick 5".to_owned()));
        assert_eq!(
            with_numbers("/ban 192.168.1.20", players()),
            Ok("/ban 192.168.1.20".to_owned())
        );
        assert_eq!(
            with_numbers("say Luigi", players()),
            Ok("say Luigi".to_owned())
        );
        assert_eq!(with_numbers("/end", players()), Ok("/end".to_owned()));
        assert!(with_numbers("kick Peach", players()).is_err_and(|why| why.contains("Peach")));
    }

    #[test]
    fn a_name_two_sessions_have_needs_the_game_said() {
        let seats = [
            (1, id(3), "Luigi"),
            (2, id(1), "Luigi"),
            (2, id(4), "Peach"),
        ];
        let players = || {
            seats
                .iter()
                .map(|&(game, player, name)| (Some(game), player, name))
        };

        let unclear = with_numbers("kick luigi", players());
        assert!(
            unclear
                .as_ref()
                .is_err_and(|why| why.contains("a2ae kick luigi")),
            "{unclear:?}"
        );
        assert_eq!(
            with_numbers("v102h3 kick luigi", players()),
            Ok("v102h3 kick 1".to_owned())
        );
        // A name only one session has needs no game, and is not found in another's.
        assert_eq!(
            with_numbers("kick peach", players()),
            Ok("v102h3 kick 4".to_owned())
        );
        assert!(with_numbers("a2ae kick peach", players()).is_err());
    }

    #[test]
    fn players_of_a_session_whose_game_is_not_known_are_named_with_no_game() {
        let own = [(None, id(3), "Luigi")];
        let players = || own.iter().copied();
        assert_eq!(
            with_numbers("/kick luigi", players()),
            Ok("/kick 3".to_owned())
        );
        // A game typed is kept, as whoever typed it knows which session they are in.
        assert_eq!(
            with_numbers("a2ae kick luigi", players()),
            Ok("a2ae kick 3".to_owned())
        );
    }

    #[test]
    fn mistakes_explain_themselves() {
        assert!(Command::parse("kick 16").is_err_and(|e| e.contains("not a player")));
        assert!(Command::parse("kick three").is_err_and(|e| e.contains("not a player")));
        assert!(Command::parse("ban 1.2.3").is_err_and(|e| e.contains("or an IP")));
        assert!(Command::parse("unban nowhere").is_err_and(|e| e.contains("not an IP")));
        assert_eq!(Command::parse("help"), Err(help()));
        assert_eq!(Command::parse(""), Err(help()));
    }
}
