//! What a player's bridge sends, taken in: its states, the events of its streams (hits,
//! coins, interactions, stars), its progress and its objects, each checked against what the
//! server itself knows before it counts.

use super::player::{Player, shared_allowances};
use super::{INTERACTION_REACH, Introduced, Session, place_of};
use crate::limits::holder_of;
use crate::mode::{Collected, Judged, Said};
use crate::movement::Verdict;
use crate::objects::Report;
use crate::progress::Outcome;
use crate::race;
use crate::{Event, HitRejection};

use b3313_protocol::world::is_usable_world;
use b3313_protocol::{
    Coin, Features, Hit, Hurt, Interaction, Packet, PlayerState, Progress, Rule, Sighting,
    StarNews, Stream, UNCOUNTED_COIN, Whereabouts, WorldInputs, is_newer_sequence,
};
use std::net::SocketAddr;
use std::time::Instant;

impl Session {
    /// Handles one packet, already opened and let through by the gate, and returns the reply, if
    /// any. A `Hello` from a stranger admits it: the gate passes one on only after the handshake
    /// checks out.
    pub fn receive(&mut self, from: SocketAddr, packet: Packet, now: Instant) -> Option<Packet> {
        let known = self.find(from);
        if let Some(player) = known.and_then(|index| self.players.get_mut(index)?.as_mut()) {
            player.last_heard = now;
        }
        // A message of a feature its sender did not list, which a program sends only to one
        // that did, is no message of theirs to take; nor is one sent them in answer.
        if !self.may_be_sent(from, &packet) {
            return None;
        }
        let reply = self.answer(from, packet, known, now);
        reply.filter(|reply| self.may_be_sent(from, reply))
    }

    /// Takes one packet from `from`, whose player is at `known` if they are in, and returns the
    /// answer to it, if any.
    fn answer(
        &mut self,
        from: SocketAddr,
        packet: Packet,
        known: Option<usize>,
        now: Instant,
    ) -> Option<Packet> {
        match (packet, known) {
            // A repeat means the Welcome was lost, so it is sent again.
            (Packet::Hello { .. }, Some(index)) => {
                let player = Self::id(index)?;
                let token = self.people.token_of(player)?;
                Some(Packet::Welcome {
                    player,
                    token,
                    features: Features::OURS,
                })
            }
            (Packet::Hello { game, .. }, None) => self.admit(from, game, now),
            (Packet::State { sequence, state }, Some(index)) => {
                self.take_state(index, sequence, state, now);
                None
            }
            // It counts toward the player's loss report, and keeps the last state shown: that
            // of a game that is only paused, whose Mario the others see stand where he was.
            (Packet::Alive { sequence, away }, Some(index)) => {
                let player = self.players.get_mut(index)?.as_mut()?;
                // Out of the level: its coins are back in this player's game when they return.
                // Not for one that comes late, after a state sent since: the break it marks
                // is over, and the coins would be named a second time.
                if player.meter.arrived(sequence, now) {
                    player.coins_told_of = None;
                    // A game with no Mario to show, at a menu or stopped for good, is
                    // nowhere: nobody is shown its player, and it holds no area open.
                    if away {
                        player.latest = None;
                    }
                }
                None
            }
            // Answered at once, so the time measured is the network's, not the tick's.
            (Packet::Ping { id }, Some(_)) => Some(Packet::Pong { id }),
            (
                packet @ (Packet::Introduce { .. }
                | Packet::Wear(_)
                | Packet::Reached { .. }
                | Packet::Bye { .. }),
                Some(index),
            ) => {
                self.receive_about_player(index, packet, now);
                None
            }
            (
                packet @ (Packet::Say { .. }
                | Packet::Hits(_)
                | Packet::Coins(_)
                | Packet::Interactions(_)
                | Packet::Stars(_)
                | Packet::Acks(_)),
                Some(index),
            ) => self.receive_events(index, packet, now),
            (Packet::Progress(report), Some(index)) => {
                self.take_progress(index, &report, now);
                None
            }
            (Packet::Mods(message), Some(index)) => self.receive_mods(index, message, now),
            (
                Packet::Objects {
                    level,
                    area,
                    sequence,
                    gone,
                    gone_children,
                    states,
                },
                Some(index),
            ) => {
                // Only about where the player is now, as their latest state says.
                let player = self.players.get_mut(index)?.as_mut()?;
                let (_, state) = player.latest?;
                if place_of(&state) == (level, area) {
                    // A report the network delivered after a later one: what it says is gone
                    // is still gone, but its states are older than those already taken, and
                    // would bring back an enemy removed since.
                    let is_newest = is_newer_sequence(sequence, player.objects_reported);
                    if is_newest {
                        player.objects_reported = Some(sequence);
                    }
                    let report = Report {
                        sequence,
                        gone: &gone,
                        gone_children: &gone_children,
                        states: if is_newest { &states } else { &[] },
                    };
                    let from = Self::id(index)?;
                    self.objects.receive(from, (level, area), &report, now);
                }
                None
            }
            (Packet::OfferWorld(world), Some(index)) => {
                self.take_world(index, world);
                None
            }
            // Server-to-client packets, or state from a stranger.
            _ => None,
        }
    }

    /// Takes the world the player at `index` offers, if the session has none and theirs is the
    /// one it waits for (`owner`). One no game would take is not kept, as every game would then
    /// generate its own: the session waits for the next player's from then on.
    fn take_world(&mut self, index: usize, world: Box<WorldInputs>) {
        if self.world.is_some() || self.owner() != Some(index) {
            return;
        }
        let Some(id) = Self::id(index) else {
            return;
        };
        if is_usable_world(&world) {
            self.world = Some(world);
            self.events.push(Event::WorldSet(id));
        } else if let Some(Some(player)) = self.players.get_mut(index)
            && !player.world_refused
        {
            player.world_refused = true;
            self.events.push(Event::WorldRefused(id));
        }
    }

    /// Takes what the bridge of the player at `index` says of them: who they are, what they
    /// wear, where a warp took them, or that they go.
    fn receive_about_player(&mut self, index: usize, packet: Packet, now: Instant) {
        let Some(player) = Self::id(index) else {
            return;
        };
        match packet {
            Packet::Introduce {
                name,
                outfit,
                host_password,
                returning,
            } => {
                let introduced = Introduced {
                    name: name.as_ref(),
                    outfit,
                    host_password: &host_password,
                    returning,
                };
                self.introduce(player, &introduced);
            }
            // Sent again until the roster shows it, so most of these change nothing.
            Packet::Wear(outfit) => self.people.wear_asked(player, outfit, now),
            // Recorded only once their own state has them there (`confirm_arrivals`).
            Packet::Reached { level, area } => self.arrivals.claim(player, (level, area), now),
            // Gone for good, or only this connection, as before a bridge joins again: their
            // name and role are then kept for them.
            Packet::Bye { returning: true } => {
                self.hold_seat(index, now);
                self.remove(index, Event::TimedOut, "lost their connection");
            }
            Packet::Bye { returning: false } => self.remove(index, Event::Left, "left"),
            _ => {}
        }
    }

    /// Takes a packet of one of the event streams from the player at `index`, and answers with
    /// how far that stream's events have been taken, so their bridge stops sending those again;
    /// or takes their bridge's word on the same for the events sent to it.
    fn receive_events(&mut self, index: usize, packet: Packet, now: Instant) -> Option<Packet> {
        let id = Self::id(index)?;
        let stream = match packet {
            Packet::Say { id: number, text } => {
                self.hear(id, number, &text, now);
                return self.people.ack(id).map(|ack| Packet::Acks(vec![ack]));
            }
            Packet::Hits(hits) => {
                for hit in hits {
                    self.take_hit(index, hit, now);
                }
                Stream::Attacks
            }
            Packet::Coins(coins) => {
                self.take_coins(index, coins, now);
                Stream::Coins
            }
            Packet::Interactions(list) => {
                for interaction in list {
                    self.take_interaction(index, interaction, now);
                }
                Stream::Interactions
            }
            Packet::Stars(list) => {
                for news in &list {
                    self.take_star(index, news, now);
                }
                Stream::Stars
            }
            Packet::Acks(acks) => {
                let player = self.players.get_mut(index)?.as_mut()?;
                for ack in acks {
                    player.acknowledged(ack);
                    if ack.stream == Stream::Chat {
                        self.people.acknowledged(id, ack.id);
                    }
                }
                return None;
            }
            _ => return None,
        };
        self.players.get(index)?.as_ref()?.ack(stream)
    }

    /// Takes a player's newest state, unless it is late or moves them further than play allows.
    fn take_state(&mut self, index: usize, sequence: u32, state: PlayerState, now: Instant) {
        let Some(player) = self.players.get_mut(index).and_then(Option::as_mut) else {
            return;
        };
        if !player.meter.arrived(sequence, now) {
            return;
        }
        let here = Whereabouts::of(&state);
        let verdict = player.movement.check(sequence, here, now, &self.config);
        // Whatever is made of where it says the player is, the state says their game runs.
        player.state_at = now;
        if !verdict.is_refused() {
            player.latest = Some((sequence, state));
            // On coming to another place, the coins collected there before: worth nothing, so
            // the player's game takes each away uncounted.
            let (level, area) = (here.level, here.area);
            if player.coins_told_of != Some((level, area)) {
                player.coins_told_of = Some((level, area));
                for &name in self.collected.in_area((level, area)) {
                    player.coins.push(|id| Coin {
                        level,
                        area,
                        name,
                        value: 0,
                        id,
                    });
                }
            }
        }
        if verdict != Verdict::Normal
            && player.movement.may_flag(now)
            && let Some(id) = Self::id(index)
        {
            self.events.push(Event::Flagged(id, verdict));
        }
    }

    /// Takes a star the bridge of the player at `index` reported, unless it repeats one
    /// already taken: into what the session knows, and, one their Mario collected, to the game
    /// being played. Taken only from a player whose game runs and whom the server's own latest
    /// state has in the star's level and area, and for one collected, within reach of where
    /// their bridge says it was: a bridge's word on a star elsewhere counts for nothing.
    fn take_star(&mut self, index: usize, news: &StarNews, now: Instant) {
        let (Some(player), Some(id)) = (
            self.players.get_mut(index).and_then(Option::as_mut),
            Self::id(index),
        ) else {
            return;
        };
        if !player.stars_taken.take(news.id) {
            return;
        }
        let star = &news.star;
        let at = (player.latest)
            .filter(|_| player.is_running(now))
            .map(|(_, state)| Whereabouts::of(&state));
        let is_there = at.is_some_and(|at| {
            let in_reach = race::is_within_reach(star.position.get(), &at);
            (at.level, at.area) == (star.level, star.area)
                && (news.sighting == Sighting::Seen || in_reach)
        });
        let (Some(at), true) = (at, is_there) else {
            if news.sighting == Sighting::Collected && player.star_refusals.allow(now) {
                self.events.push(Event::StarRefused(id));
            }
            return;
        };
        if news.sighting == Sighting::Seen {
            self.stars.take(news.sighting, star);
            return;
        }
        let collected = Collected {
            player: id,
            name: self.people.name_of(id),
            star,
            at,
        };
        let mut said = Said::default();
        let judged = self.mode.star_collected(&collected, now, &mut said);
        // A collection the game refused, as away from where the star is, is not where the
        // record keeps it from then on.
        if judged == Judged::Refused {
            if let Some(player) = self.players.get_mut(index).and_then(Option::as_mut)
                && player.star_refusals.allow(now)
            {
                self.events.push(Event::StarRefused(id));
            }
        } else {
            self.stars.take(news.sighting, star);
            // Only a star the record holds counts on the timer: the record is bounded, so a
            // bridge reporting stars that are not there counts no more than it keeps.
            if self.stars.known(star).is_some() {
                self.count_star(id, star, at);
            }
        }
        self.say(said);
        if judged == Judged::Won {
            self.follow_mode();
        }
    }

    fn take_coins(&mut self, from: usize, coins: Vec<Coin>, now: Instant) {
        for coin in coins {
            self.take_coin(from, coin, now);
        }
    }

    /// Takes a coin the player at `from` collected, unless it repeats one already taken, and
    /// passes it to every other player in that level, within the allowance of the collector's
    /// address.
    fn take_coin(&mut self, from: usize, coin: Coin, now: Instant) {
        let address_of = |player: &Player| holder_of(player.address.ip());
        let collector = self.players.get(from).and_then(Option::as_ref);
        let Some(address) = collector.map(address_of) else {
            return;
        };
        // Those who share the allowance now, as two at one PC do, or a player's bot games.
        let sharing = self.players.iter().flatten().map(address_of);
        let sharing = sharing.filter(|&other| other == address).count();
        let Some(collector) = self.players.get_mut(from).and_then(Option::as_mut) else {
            return;
        };
        // Not taken before the player's first state, which says where they are: left
        // unacknowledged, it comes again, as coins carried over from a connection lost do at once.
        let Some((_, state)) = collector.latest else {
            return;
        };
        if !collector.coins_taken.take(coin.id) {
            return;
        }
        if place_of(&state).0 != coin.level {
            return;
        }
        let allowance =
            &mut shared_allowances(&mut self.allowances, collector.address.ip(), now).coins;
        // One that counts for nobody else still takes a coin from every game, so it costs as
        // much as the least coin: otherwise a changed bridge could empty the level for free.
        let cost = if coin.value == UNCOUNTED_COIN {
            1
        } else {
            coin.value
        };
        if !allowance.take(cost, sharing, now) {
            if allowance.may_log_refusal(now)
                && let Some(id) = Self::id(from)
            {
                self.events.push(Event::CoinsRefused(id));
            }
            return;
        }
        // Kept for whoever comes to the area later, who still has it.
        if coin.name != 0 {
            self.collected.collect((coin.level, coin.area), coin.name);
        }
        for (index, slot) in self.players.iter_mut().enumerate() {
            let Some(player) = slot.as_mut() else {
                continue;
            };
            let in_level = player
                .latest
                .is_some_and(|(_, state)| place_of(&state).0 == coin.level);
            if index != from && in_level {
                player.coins.push(|id| Coin { id, ..coin });
            }
        }
    }

    /// Forgets the coins collected in levels nobody is in: they are back in the game of
    /// whoever goes there next.
    pub(super) fn forget_coins_of_empty_levels(&mut self) {
        let levels: Vec<i16> = self
            .players
            .iter()
            .filter_map(|slot| Some(place_of(&slot.as_ref()?.latest?.1).0))
            .collect();
        self.collected
            .forget_empty_levels(|level| levels.contains(&level));
    }

    /// Takes the player at `index`'s report of what their game got during the session, within
    /// their allowance, and logs what came of it.
    fn take_progress(&mut self, index: usize, report: &Progress, now: Instant) {
        let (Some(player), Some(id)) = (
            self.players.get_mut(index).and_then(Option::as_mut),
            Self::id(index),
        ) else {
            return;
        };
        let allowances = shared_allowances(&mut self.allowances, player.address.ip(), now);
        match self.progress.receive(report, &mut allowances.progress, now) {
            Outcome::Added(count) => self.events.push(Event::ProgressAdded(id, count)),
            // Reported again every second until it is taken; said only now and then.
            Outcome::Refused(count) if player.progress_refusals.allow(now) => {
                self.events.push(Event::ProgressRefused(id, count));
            }
            Outcome::Known | Outcome::Refused(_) => {}
        }
    }

    /// Takes one hit from the player at `attacker`, unless it repeats one already taken. If it
    /// passes the checks, it is queued for its target.
    fn take_hit(&mut self, attacker: usize, hit: Hit, now: Instant) {
        let Some(player) = self.players.get_mut(attacker).and_then(Option::as_mut) else {
            return;
        };
        if !player.hits.take(hit.id) {
            return;
        }
        let Some(attacker_id) = Self::id(attacker) else {
            return;
        };
        let target = usize::from(hit.target.get());
        let outcome = self.judge_hit(attacker, target, now);
        if let Err(reason) = outcome {
            let may_log = reason != HitRejection::TurnedOff
                && self
                    .players
                    .get_mut(attacker)
                    .and_then(Option::as_mut)
                    .is_some_and(|player| player.hit_rejections.allow(now));
            if may_log {
                self.events.push(Event::HitRejected {
                    attacker: attacker_id,
                    target: hit.target,
                    reason,
                });
            }
            return;
        }
        if let Some(player) = self.players.get_mut(attacker).and_then(Option::as_mut)
            && let Some(last) = player.last_hit_on.get_mut(target)
        {
            *last = Some(now);
        }
        if let Some(victim) = self.players.get_mut(target).and_then(Option::as_mut) {
            victim.hurts.push(|id| Hurt {
                attacker: attacker_id,
                kind: hit.kind,
                id,
            });
        }
        self.events.push(Event::Hit {
            attacker: attacker_id,
            target: hit.target,
            kind: hit.kind,
        });
        self.tell_game_of_hit(attacker_id, hit.target, now);
    }

    /// Checks a hit against the session's rules and what the server knows: hits allowed, or
    /// this one counted by the game being played; both players present and playing, in the
    /// same area and near each other; and not hitting faster than any attack can.
    fn judge_hit(&self, attacker: usize, target: usize, now: Instant) -> Result<(), HitRejection> {
        let player = |index: usize| self.players.get(index).and_then(Option::as_ref);
        let (Some(from), Some(to)) = (player(attacker), player(target)) else {
            return Err(HitRejection::NoSuchTarget);
        };
        let (Some(attacker_id), Some(target_id)) = (Self::id(attacker), Self::id(target)) else {
            return Err(HitRejection::NoSuchTarget);
        };
        if attacker == target {
            return Err(HitRejection::NoSuchTarget);
        }
        // First, so that no other reason is logged for a hit that could never land.
        if !self.rules.get().allows(Rule::Hits) && !self.mode.counts_hit(attacker_id, target_id) {
            return Err(HitRejection::TurnedOff);
        }
        let (Some((_, from_state)), Some((_, to_state))) = (from.latest, to.latest) else {
            return Err(HitRejection::NotPlaying);
        };
        // A paused game takes no hit until it goes on, when one made long before would land
        // on a player who never saw it coming. Their Mario still stands there to be touched.
        if !to.is_running(now) {
            return Err(HitRejection::Paused);
        }
        let distance = Whereabouts::of(&from_state).distance_to(&Whereabouts::of(&to_state));
        // NaN, from a malformed position, fails this too.
        if !distance.is_some_and(|distance| distance <= self.config.max_hit_distance) {
            return Err(HitRejection::OutOfReach);
        }
        let last = from.last_hit_on.get(target).copied().flatten();
        let interval = self.config.min_hit_interval;
        if last.is_some_and(|last| now.saturating_duration_since(last) < interval) {
            return Err(HitRejection::TooSoon);
        }
        if !self.mode.allows_hit(attacker_id, target_id) {
            return Err(HitRejection::Game);
        }
        Ok(())
    }

    /// Takes one interaction from the player at `from`, unless it repeats one already taken: their
    /// Mario attacked or picked up a copy of an object another game runs, so their game has
    /// claimed it. The claim is granted if the sender is in that area and near the object as its
    /// owner last reported it. Where its player is, is its own word, which the server holds
    /// only to the limit on jumps: so a tampered client can take objects anywhere in its area,
    /// a jump's worth at a time, but none in another.
    fn take_interaction(&mut self, from: usize, interaction: Interaction, now: Instant) {
        let Some(sender) = self.players.get_mut(from).and_then(Option::as_mut) else {
            return;
        };
        if !sender.interactions.take(interaction.id) {
            return;
        }
        let Some((_, state)) = sender.latest else {
            return;
        };
        let here = Whereabouts::of(&state);
        let place = (interaction.level, interaction.area);
        if (here.level, here.area) != place {
            return;
        }
        let Some((owner, position)) = self.objects.owner_and_position(place, interaction.object)
        else {
            return;
        };
        let object = Whereabouts { position, ..here };
        let near = here
            .distance_to(&object)
            .is_some_and(|distance| distance <= INTERACTION_REACH);
        if let (true, Some(claimer)) = (near, Self::id(from))
            && claimer != owner
        {
            self.objects.claim(place, interaction.object, claimer, now);
        }
    }
}
