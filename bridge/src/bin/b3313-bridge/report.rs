//! What the player is told of their session, a line each: who is in it, the chat, hits by
//! name, and why it ended.

use b3313_bridge::session::{self, Event};
use b3313_protocol::{Message, PlayerId, RosterEntry};

/// A line typed into the console for the chat, trimmed, if the chat carries it as it is: a
/// line it would cut or drop is not sent, and the player is told why.
pub fn chat_line(typed: &str) -> Option<String> {
    let line = typed.trim();
    if line.is_empty() {
        return None;
    }
    if let Some(why) = Message::refusal(line) {
        eprintln!("{why}: not sent.");
        return None;
    }
    Some(line.to_owned())
}

pub struct Reporter {
    /// The server as given, as the player knows it.
    server: String,
    /// Who is in the session, to name players by.
    roster: Vec<RosterEntry>,
    /// Whether each link report is printed.
    reports: bool,
}

impl Reporter {
    pub fn new(server: &str, reports: bool) -> Self {
        Self {
            server: server.to_owned(),
            roster: Vec::new(),
            reports,
        }
    }

    /// The name `player` is listed under, or their number until they are listed.
    pub fn name_of(&self, player: PlayerId) -> String {
        self.roster
            .iter()
            .find(|entry| entry.player == player)
            .map_or_else(
                || format!("player {}", player.get()),
                |entry| entry.name.as_str().to_owned(),
            )
    }

    /// Everyone listed, by number and name, for naming them in commands.
    pub fn names(&self) -> impl Iterator<Item = (PlayerId, &str)> {
        self.roster
            .iter()
            .map(|entry| (entry.player, entry.name.as_str()))
    }

    pub fn event(&mut self, event: &Event) {
        match event {
            Event::WaitingForGame => println!("Waiting for the game to start."),
            Event::Joining => println!("Joining {}...", self.server),
            Event::Reconnecting(limit) => println!(
                "Lost {}. Joining again, for {} seconds at most; the game plays on alone.",
                self.server,
                limit.as_secs()
            ),
            Event::Joined(player) => println!("Joined {} as player {}.", self.server, player.get()),
            Event::Server(key) => println!(
                "This server's key is {key}. Its join code, which joins it and no other, is its \
                 address, a # and the key."
            ),
            Event::WrongRom(found) => eprintln!("{}", session::describe_wrong_rom(*found)),
            Event::Hit(target, kind) => println!("You hit {} ({kind:?}).", self.name_of(*target)),
            Event::HitBy(attacker, kind) => {
                println!("{} hit you ({kind:?}).", self.name_of(*attacker));
            }
            Event::Link(report) if self.reports => println!("Network: {report}"),
            // A change of the rules the server says in the chat, with whom by, as it comes, and
            // the roster that follows an outfit lists it. The player's settings are the command
            // line's here, which the next session has again.
            Event::Link(_)
            | Event::Rules(_)
            | Event::GameSettings(_)
            | Event::OwnOutfit(_)
            | Event::Personal { .. } => {}
            // Empty while the server is being joined again, when there is nobody to name.
            Event::Roster(roster) if roster.is_empty() => {}
            Event::Roster(roster) => {
                if *roster != self.roster {
                    let names: Vec<String> = roster.iter().map(listed).collect();
                    println!("In the session: {}.", names.join(", "));
                }
                roster.clone_into(&mut self.roster);
            }
            Event::Said {
                from: Some(_),
                name,
                text,
            } => println!("<{name}> {text}"),
            Event::Said {
                from: None, text, ..
            } => println!("* {text}"),
            Event::Bot(notice) => println!("{}", notice.describe()),
            Event::LookingForGame => println!("{}.", session::LOOKING_FOR_GAME),
            Event::GameFound => println!("{}.", session::GAME_FOUND),
            // The game shows the player where they are: this is for whoever reads the log.
            Event::Place { level, area } => println!("In level {level}, area {area}."),
        }
    }
}

/// A player as the roster line names them, with their role.
fn listed(entry: &RosterEntry) -> String {
    format!("{}{}", entry.name.as_str(), entry.role.after_name())
}
