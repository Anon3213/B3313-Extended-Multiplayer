//! The games a session plays (hide-and-seek, the race, the hunt, "Where am I?" and tag):
//! starting one, its turn on each tick, what it says and wears, and ending it; the places
//! warps reached, which "Where am I?" plays in; and the session's timer.

use super::Session;
use crate::Event;
use crate::hide_and_seek::{HideAndSeek, Start};
use crate::hunt::{self, Hunt};
use crate::mode::{Game, Present as InGame, Said};
use crate::race::{self, Race};
use crate::tag::{self, Tag};
use crate::timer;
use crate::where_am_i::{self, WhereAmI};

use b3313_protocol::{Outfit, PlayerId, REJOIN_WINDOW, Vitals, Whereabouts};
use std::hash::{BuildHasher as _, RandomState};
use std::time::Instant;

impl Session {
    /// Everyone listed, as a game is told of them: with their tokens, and where they are by
    /// the server's own latest state of them.
    fn roll(&self) -> Vec<InGame> {
        let listed = self.players.iter().enumerate().filter_map(|(index, slot)| {
            let player = slot.as_ref()?;
            let id = Self::id(index).filter(|&id| self.people.is_listed(id))?;
            Some(InGame {
                player: id,
                name: self.people.name_of(id),
                token: self.people.token_of(id)?,
                whereabouts: player.latest.map(|(_, state)| Whereabouts::of(&state)),
                vitals: player.latest.map(|(_, state)| Vitals::of(&state)),
            })
        });
        listed.collect()
    }

    /// Starts a game of hide-and-seek as `start` asks, by the host or, with no player `by`,
    /// the server's owner; everyone is told, and every bridge sent the game.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, while a game is played, if the seeker named is
    /// not here, or while fewer than two players have a Mario in a level.
    pub fn start_hide_and_seek(
        &mut self,
        start: &Start,
        by: Option<PlayerId>,
        now: Instant,
    ) -> Result<(), String> {
        self.start_game(by, "hide-and-seek", |session, random, said| {
            let seeker = (start.seeker.as_ref())
                .map(|target| session.people.find(target))
                .transpose()?;
            let game = HideAndSeek::new(start, &session.roll(), seeker, (random, now), said)?;
            Ok(Box::new(game))
        })
    }

    /// Starts the game `make` makes, given the session and a random number, as the host or,
    /// with no player `by`, the server's owner asked, unless a game is played already; `what`
    /// names it in the report, as "a hunt". Everyone is told what it says, and every bridge
    /// sent the game.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, while a game is played, or as `make` fails.
    fn start_game(
        &mut self,
        by: Option<PlayerId>,
        what: &str,
        make: impl FnOnce(&Self, u64, &mut Said) -> Result<Box<dyn Game>, String>,
    ) -> Result<(), String> {
        self.mode.may_start()?;
        // The system's randomness, which the standard library seeds its hash maps' keys from:
        // enough to choose who plays which part, with no crate for it.
        let random = RandomState::new().hash_one(self.tick);
        let mut said = Said::default();
        let game = make(self, random, &mut said)?;
        self.mode.start(game)?;
        let who = self.who(by);
        self.events
            .push(Event::Game(format!("{who} started {what}.")));
        self.say(said);
        self.follow_mode();
        Ok(())
    }

    /// Starts a race to one star as `start` asks, by the host or, with no player `by`, the
    /// server's owner; everyone is told, and every bridge sent the game.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, while a game is played, while nobody is listed,
    /// or if the session knows no star of the kind asked for.
    pub fn start_race(
        &mut self,
        start: &race::Start,
        by: Option<PlayerId>,
        now: Instant,
    ) -> Result<(), String> {
        let race = if start.series {
            "a race to one star after another"
        } else {
            "a race to one star"
        };
        self.start_game(by, race, |session, random, said| {
            let pool = session.stars.pool(start.pool);
            let game = Race::new(start, &pool, &session.roll(), (random, now), said)?;
            Ok(Box::new(game))
        })
    }

    /// Starts a hunt as `start` asks, by the host or, with no player `by`, the server's owner;
    /// everyone is told, and every bridge sent the game.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, while a game is played, if a runner named is not
    /// here, while fewer than two players have a Mario in a level, or if nobody would hunt.
    pub fn start_hunt(
        &mut self,
        start: &hunt::Start,
        by: Option<PlayerId>,
        now: Instant,
    ) -> Result<(), String> {
        self.start_game(by, "a hunt", |session, random, said| {
            let named = (start.runners.iter())
                .map(|target| session.people.find(target))
                .collect::<Result<Vec<_>, _>>()?;
            let known = session.stars.stars();
            let game = Hunt::new(start, &session.roll(), &named, known, (random, now), said)?;
            Ok(Box::new(game))
        })
    }

    /// Starts a game of "Where am I?" as `start` asks, by the host or, with no player `by`, the
    /// server's owner, from where the host stands, or the first player listed in a level for
    /// the server's owner; everyone is told, and every bridge sent the game.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, while a game is played, while whoever it would
    /// start from is in no level or where no warp has reached, or if no place is known that
    /// nobody stands in.
    pub fn start_where_am_i(
        &mut self,
        start: &where_am_i::Start,
        by: Option<PlayerId>,
        now: Instant,
    ) -> Result<(), String> {
        self.start_game(by, "\"Where am I?\"", |session, random, said| {
            let roll = session.roll();
            let places: Vec<(i16, u8)> = session.stars.places().collect();
            let in_level = |present: &InGame| {
                (present.whereabouts)
                    .map(|at| (at.level, at.area))
                    .filter(|&(level, _)| level > 1)
            };
            // Everyone is taken back there by a warp, as a `/warp` takes a player: only to a
            // place a warp reached, as the bridge refuses some areas and has no node for others.
            let home = if let Some(by) = by {
                let home = (roll.iter().find(|present| present.player == by))
                    .and_then(in_level)
                    .ok_or("\"Where am I?\" starts where the host stands: in a level first.")?;
                if !places.contains(&home) {
                    return Err("\"Where am I?\" starts where you stand, which no warp has \
                                reached yet: /warp there first."
                        .to_owned());
                }
                home
            } else {
                let mut in_levels = roll.iter().filter_map(in_level).peekable();
                if in_levels.peek().is_none() {
                    return Err(
                        "\"Where am I?\" starts where a player stands: nobody is in a \
                                level."
                            .to_owned(),
                    );
                }
                in_levels.find(|home| places.contains(home)).ok_or(
                    "\"Where am I?\" starts where a player stands: none is where a warp has \
                     reached.",
                )?
            };
            let game = WhereAmI::new(start, &roll, (home, places), (random, now), said)?;
            Ok(Box::new(game))
        })
    }

    /// Starts a game of tag as `start` asks, by the host or, with no player `by`, the server's
    /// owner; everyone is told, and every bridge sent the game.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, while a game is played, if the player named is
    /// not here, or while fewer than two players have a Mario in a level.
    pub fn start_tag(
        &mut self,
        start: &tag::Start,
        by: Option<PlayerId>,
        now: Instant,
    ) -> Result<(), String> {
        self.start_game(by, "a game of tag", |session, random, said| {
            let it = (start.it.as_ref())
                .map(|target| session.people.find(target))
                .transpose()?;
            let game = Tag::new(start, &session.roll(), it, (random, now), said)?;
            Ok(Box::new(game))
        })
    }

    /// Counts a star the session took from `player` for them on the timer, if it runs.
    pub(super) fn count_star(
        &mut self,
        player: PlayerId,
        star: &b3313_protocol::Star,
        at: Whereabouts,
    ) {
        let Some(token) = self.people.token_of(player) else {
            return;
        };
        let collector = InGame {
            player,
            name: self.people.name_of(player),
            token,
            whereabouts: Some(at),
            vitals: None,
        };
        self.timer.star_collected(&collector, star);
    }

    /// Tells the game being played of a hit that landed, and follows what came of it.
    pub(super) fn tell_game_of_hit(&mut self, attacker: PlayerId, target: PlayerId, now: Instant) {
        if !self.mode.is_playing() {
            return;
        }
        let mut said = Said::default();
        self.mode.hit_landed(attacker, target, now, &mut said);
        self.say(said);
        self.follow_mode();
    }

    /// Ends the game being played, as the host or, with no player `by`, the server's owner
    /// asked; everyone is told how it stood.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, if no game is being played.
    pub fn end_game(&mut self, by: Option<PlayerId>, now: Instant) -> Result<(), String> {
        let mut said = Said::default();
        let who = self.who(by);
        self.mode.stop(&who, now, &mut said)?;
        self.say(said);
        self.follow_mode();
        Ok(())
    }

    /// Says in the chat what a game said: each line to everyone reported too.
    pub(super) fn say(&mut self, said: Said) {
        for line in said.everyone {
            self.people.announce(&line);
            self.events.push(Event::Game(line));
        }
        for (player, line) in said.to {
            self.people.tell(player, &line);
        }
    }

    /// Records each place a player's bridge said a warp took them to, once the server's own
    /// state of that player, from a game that runs, has them there: a bridge's word alone adds
    /// no place.
    fn confirm_arrivals(&mut self, now: Instant) {
        if self.arrivals.is_empty() {
            return;
        }
        let players = &self.players;
        let place_of = |id: PlayerId| {
            let player = players.get(usize::from(id.get()))?.as_ref()?;
            let (_, state) = player.latest.filter(|_| player.is_running(now))?;
            let at = Whereabouts::of(&state);
            Some((at.level, at.area))
        };
        for place in self.arrivals.confirmed(place_of, now) {
            self.stars.reached(place);
        }
    }

    /// One tick of the game being played, if one is, and what it asks of the session after;
    /// and the places warps reached are recorded, for a game of "Where am I?" later.
    pub(super) fn mode_turn(&mut self, now: Instant) {
        self.confirm_arrivals(now);
        if !self.mode.is_playing() {
            return;
        }
        let roll = self.roll();
        let mut said = Said::default();
        let people = &self.people;
        let may_come_back = |token| people.has_seat_for(token);
        self.mode.tick(&roll, &may_come_back, now, &mut said);
        self.say(said);
        let versions = (self.mode.version(), self.people.roster_version());
        if self.mode_followed != Some(versions) {
            self.follow_mode();
            // Dressing raises the roster's version, which is then as followed.
            self.mode_followed = Some((self.mode.version(), self.people.roster_version()));
        }
    }

    /// Notes that the session is empty, if it is, for the timer, which forgets the stars of
    /// those who can no longer come back.
    pub(super) fn timer_turn(&mut self, now: Instant) {
        if !self.has_players() {
            self.timer.emptied(now);
        }
        // As long as a seat is held for a player lost to the session (`hold_seat`).
        let kept_for = REJOIN_WINDOW + self.config.player_timeout;
        let people = &self.people;
        self.timer
            .turn(now, kept_for, &|token| people.has_seat_for(token));
    }

    /// Carries out `/timer`, or the console's `timer`, as `by` asked, or with none the
    /// server's owner: a change is said to everyone and reported, and what is returned is for
    /// whoever asked alone, which is what the timer reads when that is what they asked.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, if the timer already is as asked.
    pub fn order_timer(
        &mut self,
        order: timer::Order,
        by: Option<PlayerId>,
        now: Instant,
    ) -> Result<Vec<String>, String> {
        let at = b3313_protocol::clock(self.timer.reads(now));
        let who = self.who(by);
        let line = match order {
            timer::Order::Tell => {
                let people = &self.people;
                return Ok(self.timer.reading(now, |player| people.name_of(player)));
            }
            timer::Order::Start => {
                self.timer.start(now)?;
                format!("{who} started the timer at {at}.")
            }
            timer::Order::Stop => {
                self.timer.stop(now)?;
                format!("{who} stopped the timer at {at}.")
            }
            timer::Order::Reset => {
                self.timer.reset(now);
                format!("{who} reset the timer: it runs from 0:00, and stars count from now.")
            }
        };
        self.people.announce(&line);
        self.events.push(Event::Timer(line));
        Ok(Vec::new())
    }

    /// Holds the rules off that the game being played holds off, and dresses each player as
    /// it asks: or, with none played, lets the rules be as chosen and everyone wear their own.
    pub(super) fn follow_mode(&mut self) {
        self.rules.hold_off(self.mode.holds_off());
        let owns: Vec<(PlayerId, Outfit)> = (0..self.players.len())
            .filter_map(Self::id)
            .filter(|&id| self.people.is_listed(id))
            .map(|id| (id, self.people.own_outfit(id)))
            .collect();
        for &(player, own) in &owns {
            let others: Vec<Outfit> = (owns.iter())
                .filter(|&&(other, _)| other != player)
                .map(|&(_, outfit)| outfit)
                .collect();
            let dressed = self.mode.dress(player, own, &others);
            self.people.dress(player, dressed);
        }
    }
}
