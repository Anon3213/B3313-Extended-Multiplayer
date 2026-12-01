//! The server owner's console: each line typed, or written into the console's pipe when a
//! service manager runs the server, carried out.

use crate::{Shared, lock, restart};
use b3313_protocol::PlayerId;
use b3313_server::console::{self, HELP};
use b3313_server::{Command, Event, Kind, Order, Report};
use std::io::{BufRead as _, IsTerminal as _};

/// The names players are listed under, each with the game of their session and their number
/// in it, for naming them in commands. Kept from what the sessions report, as the panel keeps
/// its players' table.
#[derive(Default)]
pub struct Names(Vec<(u8, PlayerId, String)>);

impl Names {
    pub fn follow(&mut self, report: &Report) {
        let Some(game) = report.game else {
            return;
        };
        let mut forget = |player: &PlayerId| {
            self.0
                .retain(|(in_game, other, _)| (*in_game, other) != (game, player));
        };
        match &report.event {
            Event::Named(player, name) => {
                forget(player);
                self.0.push((game, *player, name.as_str().to_owned()));
            }
            Event::Joined(player, _)
            | Event::Left(player)
            | Event::TimedOut(player)
            | Event::Kicked(player) => forget(player),
            // Of a game's session: everyone in it is out.
            Event::Ended => self.0.retain(|(in_game, ..)| *in_game != game),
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
                .map(|(game, player, name)| (Some(*game), *player, name.as_str()));
            console::with_numbers(line, players)
        };
        let order = match numbered.and_then(|line| Order::parse(&line)) {
            Ok(order) => order,
            Err(message) if message == HELP => {
                let help = format!("{HELP}\n{}", crate::signals::HOW_TO_STOP);
                lock(&shared.out).note(Kind::Report, &help);
                continue;
            }
            Err(message) => {
                lock(&shared.out).note(Kind::Problem, &message);
                continue;
            }
        };
        // The two this program carries out itself are the whole server's, whatever game the
        // line began with.
        match order.command {
            Command::Invite => {
                let text = lock(&shared.reaching).describe();
                lock(&shared.out).note(Kind::Report, &text);
            }
            Command::Restart => restart(shared),
            _ => {
                if shared.commands.send(order).is_err() {
                    return;
                }
            }
        }
    }
}
