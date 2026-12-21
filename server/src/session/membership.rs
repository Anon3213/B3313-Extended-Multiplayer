//! Who is in the session: a newcomer let in, a bridge's word on who its player is, a player
//! lost to the session coming back to the seat kept for them, and a player removed.

use super::player::Player;
use super::{Introduced, SETTLING_RESENDS, Session};
use crate::Event;
use crate::coins::CollectedCoins;
use crate::limits::LogLimit;
use crate::mode::Back;
use crate::movement::Movement;
use crate::people::Claimed;
use crate::progress::SessionProgress;
use crate::rules::{self, Told};
use crate::stars::StarRecord;
use crate::where_am_i::Arrivals;

use b3313_protocol::metrics::LinkMeter;
use b3313_protocol::secure::Token;
use b3313_protocol::{
    Features, Inbox, Outbox, Packet, PlayerId, REJOIN_WINDOW, RejectReason, RemoveReason, Role,
    SESSION_SIZE,
};
use std::net::{IpAddr, SocketAddr};
use std::time::Instant;

impl Session {
    /// Lets the newcomer at `address` in, or says why not; or nothing, if no token can be
    /// made for them, as when the system gives no random numbers.
    pub(super) fn admit(&mut self, address: SocketAddr, game: u8, now: Instant) -> Option<Packet> {
        // Before a place is looked for: of a full session playing another game, the game is
        // what the newcomer can do something about. A game that is not known is let in, as
        // nothing says it is another.
        if let Some(session) = self.game().filter(|&session| game != 0 && session != game) {
            self.events.push(Event::WrongGame {
                address,
                game,
                session,
            });
            return Some(Packet::Rejected(RejectReason::WrongGame(session)));
        }
        let limit = usize::from(self.config.max_players);
        let free = self.players.iter().take(limit).position(Option::is_none);
        let Some((index, player)) = free.and_then(|index| Some((index, Self::id(index)?))) else {
            return Some(Packet::Rejected(RejectReason::Full));
        };
        let token = Token::generate().ok()?;
        if game != 0 {
            // A session everyone has left keeps its world and what its players got, for
            // those who come back. Not for another version of the game: its stars are other
            // stars, which this would write into the newcomers' saves.
            if self.kept_for_game.is_some_and(|kept| kept != game) {
                self.world = None;
                self.progress = SessionProgress::default();
                self.collected = CollectedCoins::default();
                self.stars = StarRecord::default();
                self.arrivals = Arrivals::default();
            }
            self.kept_for_game = Some(game);
        }
        self.timer.joined(!self.has_players(), now);
        if let Some(slot) = self.players.get_mut(index) {
            *slot = Some(Player {
                address,
                game,
                // Until the gate says what the handshake listed (`Session::announced`).
                features: Features::NONE,
                joined: self.joins,
                world_refused: false,
                joined_at: now,
                last_heard: now,
                latest: None,
                state_at: now,
                meter: LinkMeter::new(now),
                last_link: None,
                hits: Inbox::default(),
                last_hit_on: [None; SESSION_SIZE],
                hurts: Outbox::default(),
                movement: Movement::default(),
                interactions: Inbox::default(),
                objects_reported: None,
                progress_refusals: LogLimit::default(),
                hit_rejections: LogLimit::default(),
                progress_sent: 0,
                world_resends: SETTLING_RESENDS,
                progress_resends: 0,
                coins_taken: Inbox::default(),
                coins: Outbox::default(),
                coins_told_of: None,
                rules_told: Told::default(),
                settings_told: Told::default(),
                pinged_at: None,
                pings: Vec::new(),
                mode_told: Told::default(),
                timer_told: Told::default(),
                stars_taken: Inbox::default(),
                star_refusals: LogLimit::default(),
                mario: None,
            });
            self.joins += 1;
        }
        self.people.join(player, token, address.ip(), now);
        self.events.push(Event::Joined(player, address));
        Some(Packet::Welcome {
            player,
            token,
            features: Features::OURS,
        })
    }

    /// Takes note of what the program of the player at `address`, just let in, said in the
    /// handshake that it can do: of those, what this server can do too.
    pub fn announced(&mut self, address: SocketAddr, features: Features) {
        let index = self.find(address);
        if let Some(player) = index.and_then(|index| self.players.get_mut(index)?.as_mut()) {
            player.features = features.shared(Features::OURS);
        }
    }

    /// Keeps the name and role of the player at `index`, who is being lost to the session,
    /// for as long as their bridge may be trying to join again. Its trying begins once it has
    /// heard nothing for its own timeout, which may be as long after this as the server's.
    pub(super) fn hold_seat(&mut self, index: usize, now: Instant) {
        if let Some(player) = Self::id(index) {
            let until = now + REJOIN_WINDOW + self.config.player_timeout;
            self.people.hold_seat(player, until);
            // As long, whether a seat was kept or not: a game's part is the player's by their
            // token, which a player with no name of their own comes back with all the same.
            self.mode.awaits(player, until);
        }
    }

    /// Takes a bridge's word on who its player is. With the token of a player lost to the
    /// session, or still here under another number, they are that player come back; otherwise
    /// they have the name they asked for, made unlike the others' (a name kept for a player
    /// lost from their IP address is theirs to take), and the host's role if their bridge
    /// knows the host password and nobody has the role or may come back to it.
    pub(super) fn introduce(&mut self, player: PlayerId, introduced: &Introduced<'_>) {
        // A bridge says who its player is once. Checked before anything is done for it: a
        // player could otherwise have another removed, by showing a token again.
        if self.people.is_introduced(player) {
            return;
        }
        let host_password = introduced.host_password;
        let knows =
            !self.config.host_password.is_empty() && host_password == self.config.host_password;
        // A token that is nobody's, as a guess, one of another session, or one given up, is as
        // none: whoever showed it is told nothing they would not be told without it.
        let claimed = (introduced.returning)
            .and_then(|token| Some((token, self.people.claim(token, player)?)));
        if let Some((token, claimed)) = claimed {
            self.come_back(player, (claimed, token), introduced, knows);
            self.tell_rules_turned_off(player);
            return;
        }
        // No seat is kept for a player with no name of their own and no role, and a game and
        // the timer keep their part for them all the same.
        let given = self.people.token_of(player);
        if let (Some(shown), Some(given)) = (introduced.returning, given) {
            let back = Back {
                player,
                shown,
                given,
                seated: false,
            };
            self.mode.came_back(back);
            self.timer.came_back(back);
        }
        // A bridge started anew knows no token. Asking for its player's name from where they
        // were lost, it has that back, and a role only as anyone else would have it; a game
        // and the timer know them by the token the seat kept.
        let back_from =
            (introduced.name).and_then(|name| self.people.give_up_seat_named(name, player));
        if let (Some((_, shown)), Some(given)) = (back_from, given) {
            let back = Back {
                player,
                shown,
                given,
                seated: true,
            };
            self.mode.came_back(back);
            self.timer.came_back(back);
        }
        let back_from = back_from.map(|(role, _)| role);
        let holder = self.people.host().filter(|&holder| holder != player);
        let is_host = knows && holder.is_none() && !self.people.host_seat_held();
        let said = (is_host, knows);
        let Some(name) = self.people.introduce(player, introduced.name, said) else {
            return;
        };
        // Only with a first introduction, like the name: later ones are repeats.
        if let Some(outfit) = introduced.outfit {
            self.people.wear(player, outfit);
        }
        self.events.push(Event::Named(player, name));
        if is_host {
            self.report_host(player, holder);
        } else if let (true, Some(holder)) = (knows, holder) {
            let line = format!(
                "{} is the host, so you are a player.",
                self.people.name_of(holder)
            );
            self.people.tell(player, &line);
            self.events.push(Event::HostRefused(player, holder));
        } else if let (true, Some(away)) = (knows, self.people.host_seat_name()) {
            let line = format!(
                "{} is the host, and may be back in a moment, so you are a player for now.",
                away.as_str()
            );
            self.people.tell(player, &line);
        } else if !host_password.is_empty() {
            self.events.push(Event::HostPasswordWrong(player));
        }
        if back_from == Some(Role::Moderator) {
            let line = "Your game joined anew, so you are not a moderator now; the host can make you one again.";
            self.people.tell(player, line);
        }
        self.tell_rules_turned_off(player);
    }

    /// Tells a player who has just joined, or joined again, which rules are turned off, if
    /// any is: they may have missed the line that said so. Nothing while all are allowed.
    fn tell_rules_turned_off(&mut self, player: PlayerId) {
        if let Some(line) = rules::for_joiner(self.rules.get()) {
            self.people.tell(player, &line);
        }
    }

    /// Gives `player`, whose bridge showed `token`, the name and role `claimed` kept for them,
    /// in place of the connection they had, if it is still here.
    fn come_back(
        &mut self,
        player: PlayerId,
        (claimed, token): (Claimed, Token),
        introduced: &Introduced<'_>,
        knows: bool,
    ) {
        // Before the connection they had goes: the game knows them as this one from now on,
        // and not as one who left.
        if let Some(given) = self.people.token_of(player) {
            let back = Back {
                player,
                shown: token,
                given,
                seated: true,
            };
            self.mode.came_back(back);
            self.timer.came_back(back);
        }
        if let Some(from) = claimed.from {
            let how = "lost their connection";
            self.remove(usize::from(from.get()), Event::TimedOut, how);
        }
        let role = claimed.seat.role();
        let back = (claimed.seat, token);
        let asked = (introduced.name, introduced.outfit);
        let Some(name) = self.people.come_back(player, back, asked, knows) else {
            return;
        };
        self.events.push(Event::Named(player, name));
        if role != Role::Player {
            self.events.push(Event::RoleChanged(player, role));
        }
    }

    /// Reports that `player` has the host's role, and that `former` has it no longer.
    pub(super) fn report_host(&mut self, player: PlayerId, former: Option<PlayerId>) {
        if let Some(former) = former {
            self.events.push(Event::RoleChanged(former, Role::Player));
        }
        self.events.push(Event::RoleChanged(player, Role::Host));
    }

    /// Keeps nothing more for the players lost from `ip`, which is banned: their names are
    /// free, and a role they held is given as one nobody holds.
    pub fn give_up_seats_at(&mut self, ip: IpAddr) {
        self.people.give_up_seats_at(ip);
    }

    /// Whether a seat is kept for a player lost from `ip`, who may come back to it.
    #[must_use]
    pub fn has_seat_at(&self, ip: IpAddr) -> bool {
        self.people.has_seat_at(ip)
    }

    /// Removes a player, as someone who may asked, returning the address they played from.
    pub fn kick(&mut self, player: PlayerId, reason: RemoveReason) -> Option<SocketAddr> {
        let index = usize::from(player.get());
        let address = self.players.get(index)?.as_ref()?.address;
        let how = match reason {
            // A session that ends or starts again removes nobody by name; whoever is, was.
            RemoveReason::Kicked | RemoveReason::Ended | RemoveReason::Restarting => "was removed",
            RemoveReason::Banned => "was banned",
        };
        self.remove(index, Event::Kicked, how);
        Some(address)
    }

    /// Removes a player, and tells the others `how` they went, as "left".
    pub(super) fn remove(&mut self, index: usize, event: fn(PlayerId) -> Event, how: &str) {
        if let (Some(slot), Some(id)) = (self.players.get_mut(index), Self::id(index))
            && slot.take().is_some()
        {
            // What the others hold of them, which whoever takes the number would inherit: a
            // hurt not yet delivered would name the newcomer as its attacker.
            for other in self.players.iter_mut().flatten() {
                other.hurts.retain(|hurt| hurt.attacker != id);
                if let Some(last) = other.last_hit_on.get_mut(index) {
                    *last = None;
                }
            }
            self.objects.forget(id);
            self.mods.lost(id);
            self.mode.lost(id);
            self.timer.lost(id);
            self.people.leave(id, how);
            self.events.push(event(id));
        }
    }
}
