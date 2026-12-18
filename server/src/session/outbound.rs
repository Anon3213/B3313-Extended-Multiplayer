//! What goes to each player on a tick: the others' states, their own news (hurts, coins,
//! rules, the game played, the timer, pings), who runs which object and the session's
//! progress; and the reports on links and ticks that are due.

use super::player::Player;
use super::{
    FAR_UPDATE_TICKS, NOWHERE, OBJECT_REFRESH_TICKS, QUIET_RESEND_TICKS, SETTLING_RESENDS, Session,
    WORLD_RESEND_TICKS, place_of, take_resend,
};
use crate::Event;
use crate::objects::Present;

use b3313_protocol::metrics::REPORT_INTERVAL;
use b3313_protocol::{
    Feature, MAX_COINS_PER_PACKET, MAX_HITS_PER_PACKET, Packet, PlayerUpdate, Whereabouts,
};
use std::net::SocketAddr;
use std::time::Instant;

impl Session {
    /// Queues the reports that are due as events.
    pub(super) fn report(&mut self, now: Instant) {
        let since = *self.ticks_since.get_or_insert(now);
        if now.saturating_duration_since(since) >= REPORT_INTERVAL {
            let ticks = std::mem::take(&mut self.ticks);
            self.last_ticks = Some(ticks);
            self.events.push(Event::Ticks(ticks));
            self.ticks_since = Some(now);
        }
        for (index, slot) in self.players.iter_mut().enumerate() {
            if let (Some(player), Some(id)) = (slot.as_mut(), Self::id(index))
                && let Some(report) = player.meter.report_if_due(now)
            {
                let report = Box::new(report);
                player.last_link = Some(report.clone());
                self.events.push(Event::Link(id, report));
                let movement = player.movement.take_report();
                self.events.push(Event::Movement(id, movement));
            }
        }
    }

    /// This tick's snapshot for each player: everyone else's latest state, of those in their
    /// level and area every tick and of the others now and then. A player whose place the game
    /// being played keeps from the receiver is sent as nowhere, and only now and then, as one
    /// elsewhere is, so that how often it comes says nothing of where they are either.
    pub(super) fn snapshots(&self) -> Vec<(SocketAddr, Packet)> {
        let states: Vec<PlayerUpdate> = self
            .players
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| {
                let (sequence, state) = slot.as_ref()?.latest?;
                Some(PlayerUpdate {
                    player: Self::id(index)?,
                    sequence,
                    state,
                })
            })
            .collect();
        let present: u16 = states_present(&self.players);
        let tick = self.tick;
        self.players
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| {
                let me = Self::id(index)?;
                let player = slot.as_ref()?;
                let here = player.latest.map(|(_, state)| place_of(&state));
                let players = (states.iter())
                    .filter(|update| update.player != me)
                    .filter_map(|update| {
                        let same_place = here == Some(place_of(&update.state));
                        let shown = self.mode.shows(me, update.player, same_place);
                        let due = (same_place && shown) || is_far_update_due(update, tick);
                        let state = if shown { update.state } else { NOWHERE };
                        due.then_some(PlayerUpdate { state, ..*update })
                    })
                    .collect();
                let snapshot = Packet::Snapshot {
                    tick,
                    present: present & !me.bit(),
                    players,
                };
                Some((player.address, snapshot))
            })
            .collect()
    }

    /// What each player is due this tick of their own: hurts and coins not yet acknowledged,
    /// the rules and the game played when they are due them (`resend` as for the roster), and
    /// others' pings still to send.
    pub(super) fn news_for_each(
        &mut self,
        (resend, quiet_resend): (bool, bool),
        now: Instant,
    ) -> Vec<(SocketAddr, Packet)> {
        let mut outgoing = Vec::new();
        for player in self.players.iter_mut().flatten() {
            if let Some(hurts) = Self::next_hurts(player) {
                outgoing.push((player.address, hurts));
            }
            if let Some(coins) = Self::next_coins(player) {
                outgoing.push((player.address, coins));
            }
            // Before the roster, so a bridge knows them once it is listed.
            if self
                .rules
                .is_due(&mut player.rules_told, resend, quiet_resend)
            {
                outgoing.push((player.address, Packet::Rules(self.rules.get())));
            }
            // Only to a program that listed it; one that lists it later is sent them then, as
            // nothing is marked told until it is.
            if player.features.has(Feature::Settings)
                && self
                    .game_settings
                    .is_due(&mut player.settings_told, resend, quiet_resend)
            {
                outgoing.push((player.address, Packet::Settings(self.game_settings.get())));
            }
            let resends = (resend, quiet_resend);
            if let Some(mode) = self.mode.packet_due(&mut player.mode_told, resends, now) {
                outgoing.push((player.address, mode));
            }
            if let Some(timer) = self.timer.packet_due(&mut player.timer_told, resends, now) {
                outgoing.push((player.address, timer));
            }
            for (ping, sends) in &mut player.pings {
                outgoing.push((player.address, Packet::Pinged(*ping)));
                *sends = sends.saturating_sub(1);
            }
            player.pings.retain(|&(_, sends)| sends > 0);
        }
        outgoing
    }

    /// The coins to send `player` this tick: those their bridge has not acknowledged.
    fn next_coins(player: &Player) -> Option<Packet> {
        let batch = player.coins.batch(MAX_COINS_PER_PACKET);
        (!batch.is_empty()).then_some(Packet::CoinsCollected(batch))
    }

    /// The session's progress, to each player who has not had its newest, and to everyone now and
    /// then, as UDP may have lost it. Nothing until there is some.
    pub(super) fn progress_updates(&mut self) -> Vec<(SocketAddr, Packet)> {
        let version = self.progress.version();
        if version == 0 {
            return Vec::new();
        }
        let resend = self.tick.is_multiple_of(WORLD_RESEND_TICKS);
        let quiet_resend = self.tick.is_multiple_of(QUIET_RESEND_TICKS);
        let progress = *self.progress.progress();
        self.players
            .iter_mut()
            .flatten()
            .filter_map(|player| {
                if player.progress_sent < version {
                    player.progress_sent = version;
                    player.progress_resends = SETTLING_RESENDS;
                } else if !(resend && (take_resend(&mut player.progress_resends) || quiet_resend)) {
                    return None;
                }
                Some((player.address, Packet::SessionProgress(Box::new(progress))))
            })
            .collect()
    }

    /// Decides who runs each synced object, and tells every player in a level what it runs and
    /// what other owners have sent it has not had yet.
    pub(super) fn object_updates(&mut self, now: Instant) -> Vec<(SocketAddr, Packet)> {
        let present: Vec<(SocketAddr, Present)> = self
            .players
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| {
                let player = slot.as_ref()?;
                let (_, state) = player.latest?;
                let present = Present {
                    player: Self::id(index)?,
                    whereabouts: Whereabouts::of(&state),
                    joined: player.joined,
                    running: player.is_running(now),
                };
                Some((player.address, present))
            })
            .collect();
        let players: Vec<Present> = present.iter().map(|&(_, present)| present).collect();
        self.objects.assign(&players, now);
        let tick = self.tick;
        let mut outgoing = Vec::new();
        for (address, present) in &present {
            let place = (present.whereabouts.level, present.whereabouts.area);
            // Staggered by player, like far updates, so refreshes spread over the ticks.
            let refresh = tick
                .wrapping_add(u32::from(present.player.get()))
                .is_multiple_of(OBJECT_REFRESH_TICKS);
            let first = self.objects.updates_for(present.player, place, refresh);
            let overdue = self.objects.overdue_for(present.player, place);
            outgoing.extend(
                first
                    .into_iter()
                    .chain(overdue)
                    .map(|packet| (*address, packet)),
            );
        }
        outgoing
    }

    /// The hurts to send `player` this tick: those their bridge has not acknowledged.
    fn next_hurts(player: &Player) -> Option<Packet> {
        let batch = player.hurts.batch(MAX_HITS_PER_PACKET);
        (!batch.is_empty()).then_some(Packet::Hurts(batch))
    }
}

/// The bit of every player in the session who is somewhere: whose game has said where its
/// Mario is, and not since that it has none to show. A bridge stops showing a player whose
/// bit is not set, and who else is in the session it knows from the roster.
fn states_present(players: &[Option<Player>]) -> u16 {
    players
        .iter()
        .enumerate()
        .filter(|(_, slot)| slot.as_ref().is_some_and(|player| player.latest.is_some()))
        .filter_map(|(index, _)| Session::id(index))
        .fold(0, |mask, id| mask | id.bit())
}

/// Whether a player elsewhere is due an update this tick. Each player's turn is staggered by their
/// number, so far updates spread over the ticks instead of all landing on one.
fn is_far_update_due(update: &PlayerUpdate, tick: u32) -> bool {
    tick.wrapping_add(u32::from(update.player.get()))
        .is_multiple_of(FAR_UPDATE_TICKS)
}
