//! The server owner's console: each line typed, or written into the console's pipe when a
//! service manager runs the server, carried out.

use crate::{Shared, lock, restart};
use b3313_protocol::PlayerId;
use b3313_server::console::{self, HELP};
use b3313_server::{Command, Event, Kind};
use std::io::{BufRead as _, IsTerminal as _};

/// What the server says of itself beyond the commands, after `help`.
const MORE_HELP: &str = "Ctrl+C, or a service manager's stop, ends the session for everyone \
                         and stops the server; SIGHUP restarts it as restart does.";

/// The names players are listed under, for naming them in commands. Kept from what the session
/// reports, as the panel keeps its players' table.
#[derive(Default)]
pub struct Names(Vec<(PlayerId, String)>);

impl Names {
    pub fn follow(&mut self, event: &Event) {
        match event {
            Event::Named(player, name) => {
                self.0.retain(|(other, _)| other != player);
                self.0.push((*player, name.as_str().to_owned()));
            }
            Event::Joined(player, _)
            | Event::Left(player)
            | Event::TimedOut(player)
            | Event::Kicked(player) => self.0.retain(|(other, _)| other != player),
            _ => {}
        }
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// Carries out the console's lines until it closes or the server stops.
pub fn read(shared: &Shared) {
    // Lines written into a pipe are not seen as they are typed, so the log says what came.
    let echo = !std::io::stdin().is_terminal();
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if echo {
            lock(&shared.out).note(Kind::Session, &format!("Console: {line}"));
        }
        let numbered = {
            let names = lock(&shared.names);
            let players = names
                .0
                .iter()
                .map(|(player, name)| (*player, name.as_str()));
            console::with_numbers(line, players)
        };
        let command = match numbered.and_then(|line| Command::parse(&line)) {
            Ok(command) => command,
            Err(message) if message == HELP => {
                lock(&shared.out).note(Kind::Report, &format!("{HELP}\n{MORE_HELP}"));
                continue;
            }
            Err(message) => {
                lock(&shared.out).note(Kind::Problem, &message);
                continue;
            }
        };
        match command {
            Command::Invite => {
                let text = lock(&shared.reaching).describe();
                lock(&shared.out).note(Kind::Report, &text);
            }
            Command::Restart => restart(shared),
            command => {
                if shared.commands.send(command).is_err() {
                    return;
                }
            }
        }
    }
}
