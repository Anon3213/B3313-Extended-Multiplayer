//! Commands the server's owner types into its console: its own, and by the table of
//! `commands` those it shares with the chat.

use crate::SERVER_NAME;
use crate::commands::{self, AtConsole};
use b3313_protocol::{MAX_MESSAGE_LENGTH, Message, PlayerId};
use std::net::IpAddr;

/// What the console's `help` prints.
pub const HELP: &str = "Commands: list | status | kick <player> | ban <player or IP address> \
                        | unban <IP address> | bans | mod <player> | unmod <player> | \
                        host <player> | say <message> | invite | restart | end. A player is \
                        their number from list, or their name.";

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
    /// Say something to everyone in the chat, as the server.
    Say(Message),
    /// End the session: every player is told it has ended, and the server stops, unless a
    /// service manager starts it again, as the Linux service does.
    End,
    /// Stop the server to start it again: every player's bridge is told to join again by
    /// itself. Whoever sends it starts the server again, with its settings read anew: the
    /// panel, or `b3313-server`, which checks the settings file before it sends it.
    Restart,
}

impl Command {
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
            ["bans"] => Ok(Self::Bans),
            ["invite"] => Ok(Self::Invite),
            ["restart"] => Ok(Self::Restart),
            // The words the console shares with the chat, taking a player by number.
            [word, rest @ ..] => match (commands::at_console(word), rest) {
                (Some(AtConsole::Alone(command)), []) => Ok(command()),
                (Some(AtConsole::Player(command)), [number]) => Ok(command(player(number)?)),
                _ => Err(HELP.to_owned()),
            },
            [] => Err(HELP.to_owned()),
        }
    }
}

/// A command typed at the console or into the panel's Server chat, with a player it names by
/// name given by number instead, which is how `Command::parse` takes one: `kick Luigi` as
/// `kick 3`, and `/kick Luigi` as `/kick 3`. The players' own chat takes either, so the server
/// owner's places must, or the same line would work in one and not the other. Anything else is
/// as typed; `players` are those in the session, by number and name.
///
/// # Errors
/// Fails, with a line for whoever typed it, if nobody playing has the name.
pub fn with_numbers<'a>(
    typed: &str,
    mut players: impl Iterator<Item = (PlayerId, &'a str)>,
) -> Result<String, String> {
    let line = typed.trim();
    let (command, who) = line.split_once(' ').unwrap_or((line, ""));
    let who = who.trim();
    let bare = command.strip_prefix('/').unwrap_or(command);
    // A number is a player's already, and an address is one to ban.
    let is_named = !who.is_empty() && who.parse::<u8>().is_err() && who.parse::<IpAddr>().is_err();
    if !(commands::names_a_player(bare) && is_named) {
        return Ok(line.to_owned());
    }
    players
        .find(|(_, name)| name.eq_ignore_ascii_case(who))
        .map(|(player, _)| format!("{command} {}", player.get()))
        .ok_or_else(|| format!("Nobody playing is called {who}."))
}

#[cfg(test)]
mod tests {
    use super::{Command, HELP, with_numbers};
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
        assert_eq!(Command::parse("//end"), Err(HELP.to_owned()));
    }

    #[test]
    fn the_consoles_own_commands_are_read() {
        assert_eq!(Command::parse("status"), Ok(Command::Status));
        assert_eq!(Command::parse("bans"), Ok(Command::Bans));
        assert_eq!(Command::parse("/invite"), Ok(Command::Invite));
        assert_eq!(Command::parse("restart"), Ok(Command::Restart));
        for word in ["status", "bans", "invite", "restart"] {
            assert!(HELP.contains(word), "{word}");
        }
    }

    #[test]
    fn a_player_may_be_named_by_name_as_in_the_players_chat() {
        let luigi = PlayerId::new(3);
        let players = || luigi.map(|id| (id, "Luigi")).into_iter();

        assert_eq!(
            with_numbers("/kick luigi", players()),
            Ok("/kick 3".to_owned())
        );
        assert_eq!(
            with_numbers("kick luigi", players()),
            Ok("kick 3".to_owned())
        );
        assert_eq!(
            with_numbers(" /mod  Luigi ", players()),
            Ok("/mod 3".to_owned())
        );
        assert_eq!(
            with_numbers("host Luigi", players()),
            Ok("host 3".to_owned())
        );
        // The command's word in any case, as the chat takes it.
        assert_eq!(
            with_numbers("/Kick luigi", players()),
            Ok("/Kick 3".to_owned())
        );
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
    fn mistakes_explain_themselves() {
        assert!(Command::parse("kick 16").is_err_and(|e| e.contains("not a player")));
        assert!(Command::parse("kick three").is_err_and(|e| e.contains("not a player")));
        assert!(Command::parse("ban 1.2.3").is_err_and(|e| e.contains("or an IP")));
        assert!(Command::parse("unban nowhere").is_err_and(|e| e.contains("not an IP")));
        assert_eq!(Command::parse("help"), Err(HELP.to_owned()));
        assert_eq!(Command::parse(""), Err(HELP.to_owned()));
    }
}
