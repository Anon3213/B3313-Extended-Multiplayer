//! Object sync: which player runs each synced object, and which object states each player needs.
//!
//! Each synced object is run by one player's game, its owner, and every other game in the area
//! follows that owner's states. The owner is the player nearest the object, because an object only
//! updates near the Mario in the game that runs it, and reacts only to that Mario. To stop
//! ownership flipping back and forth, it moves only to a player nearer by `HANDOVER_MARGIN`.
//! A player whose Mario attacks an object or picks it up becomes its owner at once, whoever is
//! nearer, so the touch needs no round trip and lands as that player made it.
//! Objects whose position the server has not heard yet belong to the area's longest-present
//! player, whose game reports them.
//!
//! Only an object's owner may send its state or report it gone. Where a player is, is their own
//! game's word, held only to the server's limit on jumps, so a tampered client can come to own,
//! and so move or remove, objects anywhere in its own area, but none in another.
//!
//! An enemy a numbered object spawned is run by whoever runs its spawner, under a name every game
//! gives it alike. Which of them are alive is state, as the gone set is: the server sends each
//! player the whole list for its area, and a game removes its copy of another game's enemy that
//! is not in it, or makes one that is and that its own spawner has not spawned. An enemy is alive
//! while its owner keeps sending its state, and not once the owner says it has gone.

use b3313_protocol::objects::{
    is_child_name, is_within_reach, object_id, object_position, owning_number,
};
use b3313_protocol::{
    MAX_LIVE_CHILDREN, MAX_OBJECT_ID, MAX_OBJECTS_PER_PACKET, ObjectSet, ObjectState, ObjectUpdate,
    Packet, PlayerId, SESSION_SIZE, Whereabouts,
};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How much nearer than the owner another player must be to take an object over, in world units:
/// the width of a room, so two players moving about together do not keep handing objects back and
/// forth. In play, 300 was too little: within about 1000 units of each other, ownership flipped
/// every few seconds.
pub const HANDOVER_MARGIN: f32 = 600.0;

/// How long an object a player attacked or picked up stays theirs though another player is
/// nearer: long enough to finish a fight with it, after which the nearest player has it again.
pub const CLAIM_HOLD: Duration = Duration::from_secs(3);

/// A level and area.
pub type Place = (i16, u8);

use b3313_protocol::objects::CHILD_STATE_LIFETIME;
/// A player is refreshed every time one is asked for until its owned and gone sets have gone this
/// many refreshes without changing, three seconds' worth, and after that every
/// `QUIET_REFRESH_EVERY`th time: a lost packet matters while who runs what is changing, and a
/// refresh is 100 bytes that say nothing new once it has settled.
const SETTLING_REFRESHES: u32 = 9;
const QUIET_REFRESH_EVERY: u32 = 3;

/// A player who has had no state of a copy for this many ticks, while its owner has a newer
/// one, is sent it in a packet beyond the tick's first: 100 ms, which a game draws others in
/// the past, so that a copy blended between its states has a fresh one to blend toward. Within
/// it one packet a tick does: the first holds the states longest unsent, so up to three packets'
/// worth of moving copies go with no more than before.
const OVERDUE_TICKS: u64 = 3;
/// The most overdue states sent in a tick beyond the first packet, in packets of their own:
/// with the first packet, 32 states a tick keep 96 copies that move all the time at 10 a
/// second, and with more, every copy still has its turn. That is 960 a second, under the
/// about 1,260 a game takes from its bridge (21 a draw, `MOST_GIVEN` in the bridge's
/// `object_motion.rs`), so what is sent reaches the game; four packets a tick are at most
/// about 67 KB/s to one player.
const MOST_OVERDUE_STATES: usize = 3 * MAX_OBJECTS_PER_PACKET;

/// One player in the session, as object sync sees them.
#[derive(Clone, Copy, Debug)]
pub struct Present {
    pub player: PlayerId,
    pub whereabouts: Whereabouts,
    /// Order of joining; the lowest in an area owns the objects nobody has reported yet.
    pub joined: u64,
    /// Whether the player's game is running its objects: not while it is paused or at a
    /// menu, when its bridge sends no state. Only a running game is given objects to run.
    pub running: bool,
}

impl Present {
    const fn place(&self) -> Place {
        (self.whereabouts.level, self.whereabouts.area)
    }

    /// How far this player is from `position`; a malformed position is never nearest.
    fn distance_to(&self, position: [f32; 3]) -> f32 {
        let squares: f32 = self
            .whereabouts
            .position
            .iter()
            .zip(position)
            .map(|(a, b)| (a - b) * (a - b))
            .sum();
        let distance = squares.sqrt();
        if distance.is_nan() {
            f32::INFINITY
        } else {
            distance
        }
    }
}

/// An object's newest state as its owner sent it, with the version it was stored under and when.
#[derive(Clone, Copy, Debug)]
struct Stored {
    update: ObjectUpdate,
    version: u64,
    at: Instant,
}

#[derive(Debug, Default)]
struct Area {
    /// Each object's newest state.
    states: HashMap<u16, Stored>,
    /// Owners of numbered objects; a spawned enemy's is its spawner's.
    owners: HashMap<u16, PlayerId>,
    gone: ObjectSet,
    /// Numbered objects a player claimed by attacking or picking up, and until when the claim
    /// holds against a nearer player.
    claims: HashMap<u16, Instant>,
}

impl Area {
    /// Whether a claim on numbered object `id` still holds at `now`.
    fn is_claimed(&self, id: u16, now: Instant) -> bool {
        self.claims.get(&id).is_some_and(|&until| now < until)
    }

    /// Who runs object `id`: its owner, or its spawner's.
    fn owner_of(&self, id: u16) -> Option<PlayerId> {
        self.owners.get(&owning_number(id)).copied()
    }

    /// The spawned enemies alive here, in order of name: those whose owners still send their
    /// states. None if there are more than a packet lists, so that no game removes one for
    /// being left out.
    fn live_children(&self) -> Option<Vec<u16>> {
        let mut names: Vec<u16> = self
            .states
            .keys()
            .copied()
            .filter(|&id| is_child_name(id))
            .collect();
        names.sort_unstable();
        (names.len() <= MAX_LIVE_CHILDREN).then_some(names)
    }
}

/// What one player has been sent: about which place, the version of each object's state, and
/// the owned and gone sets and the list of spawned enemies alive last sent.
#[derive(Debug, Default)]
struct Sent {
    place: Option<Place>,
    versions: HashMap<u16, u64>,
    /// When each object's state last went to this player.
    last_went: HashMap<u16, LastSent>,
    /// Ticks this player has been asked about here: `updates_for` is asked once a tick.
    ticks: u64,
    /// States sent to this player here, counting on across ticks.
    sends: u64,
    owned: ObjectSet,
    gone: ObjectSet,
    children: Option<Vec<u16>>,
    /// Refreshes asked for since the sets or the list last changed.
    unchanged_refreshes: u32,
    /// The news `updates_for` found this tick beyond its packet, in turn, for `overdue_for`:
    /// so the area's states are looked through once a tick, not twice.
    left_over: Vec<(u64, ObjectUpdate)>,
}

/// When an object's state last went to a player: in which of its ticks, and how many states
/// had gone to it by then, which orders the states of one tick too.
#[derive(Clone, Copy, Debug)]
struct LastSent {
    tick: u64,
    order: u64,
}

impl Sent {
    /// Notes that `update`, of the version `version`, goes to the player in this tick.
    fn sending(&mut self, update: &ObjectUpdate, version: u64) {
        let id = object_id(&update.state);
        self.versions.insert(id, version);
        self.sends += 1;
        let last = LastSent {
            tick: self.ticks,
            order: self.sends,
        };
        self.last_went.insert(id, last);
    }

    /// Where object `id` comes in the turn of the states due, earliest first: the one whose
    /// state went to the player longest ago, and one never sent before any.
    ///
    /// Not by the version the player last had of each: the states sent in one tick have
    /// versions in the order their owner's report listed them, so the first of every report
    /// always went first, and with twelve moving objects four went every tick and eight every
    /// other.
    fn turn(&self, id: u16) -> u64 {
        self.last_went.get(&id).map_or(0, |last| last.order)
    }

    /// Ticks since object `id`'s state last went to the player; endless if it never did.
    fn waited(&self, id: u16) -> u64 {
        self.last_went
            .get(&id)
            .map_or(u64::MAX, |last| self.ticks.saturating_sub(last.tick))
    }
}

/// The newest states from other owners in `area` that `player` has not had, each with its
/// version.
fn news_for(area: &Area, sent: &Sent, player: PlayerId) -> Vec<(u64, ObjectUpdate)> {
    area.states
        .iter()
        .filter(|&(&id, _)| area.owner_of(id) != Some(player))
        // Nor its own last state of one it has handed over to another: its game would follow
        // that until the new owner's first. One who took the number of a player who left
        // waits so for the new owner's first state too, which replaces the old one.
        .filter(|&(_, stored)| stored.update.owner != player)
        .filter_map(|(&id, stored)| {
            let seen = sent.versions.get(&id).copied().unwrap_or(0);
            (seen < stored.version).then_some((stored.version, stored.update))
        })
        .collect()
}

/// Puts `due` in the turn `sent` gives its objects, and in order of version within it.
fn in_turn(due: &mut [(u64, ObjectUpdate)], sent: &Sent) {
    due.sort_unstable_by_key(|&(version, update)| (sent.turn(object_id(&update.state)), version));
}

#[derive(Debug, Default)]
pub struct Objects {
    areas: HashMap<Place, Area>,
    /// Raised for every state stored, so newer states have higher versions.
    version: u64,
    sent: [Sent; SESSION_SIZE],
}

impl Objects {
    /// Takes a player's report on the objects of `place`, where that player is now. States and
    /// gone reports count only for objects the player owns, and a state only if a game can hold
    /// the object as it says (`is_within_reach`): a changed program may say anything.
    pub fn receive(&mut self, from: PlayerId, place: Place, report: &Report, now: Instant) {
        let Some(area) = self.areas.get_mut(&place) else {
            return;
        };
        for state in report.states.iter().filter(|state| is_within_reach(state)) {
            let id = object_id(state);
            if area.owner_of(id) == Some(from) && !area.gone.contains(id) {
                self.version += 1;
                let update = ObjectUpdate {
                    owner: from,
                    sequence: report.sequence,
                    state: *state,
                };
                let stored = Stored {
                    update,
                    version: self.version,
                    at: now,
                };
                area.states.insert(id, stored);
            }
        }
        for id in report.gone.ids() {
            if area.owner_of(id) == Some(from) {
                area.gone.insert(id);
                area.states.remove(&id);
            }
        }
        for &name in report.gone_children {
            // Gone from the list of those alive at once, rather than when its state lapses.
            if is_child_name(name) && area.owner_of(name) == Some(from) {
                area.states.remove(&name);
            }
        }
    }

    /// Decides who owns each object, for the players now in each place, and forgets places nobody
    /// is in: everything there starts afresh when a player arrives, as it does in the game. Drops
    /// spawned enemies' states that have not been refreshed lately.
    pub fn assign(&mut self, present: &[Present], now: Instant) {
        self.areas
            .retain(|place, _| present.iter().any(|p| p.place() == *place));
        for player in present {
            self.areas.entry(player.place()).or_default();
        }
        for (place, area) in &mut self.areas {
            area.states.retain(|&id, stored| {
                !is_child_name(id)
                    || now.saturating_duration_since(stored.at) < CHILD_STATE_LIFETIME
            });
            let here: Vec<Present> = present
                .iter()
                .filter(|p| p.place() == *place)
                .copied()
                .collect();
            area.assign(&here, now);
        }
    }

    /// Makes `player` the owner of object `id` of `place`, which their Mario attacked or picked
    /// up, so that their own game runs it and the touch lands at once, as they made it. The
    /// claim holds for `CLAIM_HOLD` against players who are merely nearer; another player's
    /// touch takes it over. A spawned enemy goes with its spawner, and so do its siblings.
    ///
    /// The caller checks that the player is where the object is.
    pub fn claim(&mut self, place: Place, id: u16, player: PlayerId, now: Instant) {
        if let Some(area) = self.areas.get_mut(&place) {
            let number = owning_number(id);
            area.owners.insert(number, player);
            area.claims.insert(number, now + CLAIM_HOLD);
        }
    }

    /// What `player`, now in `place`, needs to hear: what it owns, what is gone, and the newest
    /// states from other owners it has not been sent, oldest first, up to a packet's worth.
    ///
    /// Nothing, unless there are states to send, either set has changed since the last packet, or
    /// `refresh` asks for one anyway, so a lost packet is made good.
    pub fn updates_for(&mut self, player: PlayerId, place: Place, refresh: bool) -> Option<Packet> {
        let area = self.areas.get(&place)?;
        let sent = self.sent.get_mut(usize::from(player.get()))?;
        if sent.place != Some(place) {
            *sent = Sent {
                place: Some(place),
                ..Sent::default()
            };
        }
        sent.ticks += 1;
        sent.left_over.clear();
        let mut owned = ObjectSet::default();
        for (&id, _) in area.owners.iter().filter(|&(_, &owner)| owner == player) {
            owned.insert(id);
        }
        let mut due = news_for(area, sent, player);
        let children = area.live_children();
        let is_changed = sent.owned != owned || sent.gone != area.gone || sent.children != children;
        if is_changed {
            sent.unchanged_refreshes = 0;
        } else if refresh {
            sent.unchanged_refreshes = sent.unchanged_refreshes.saturating_add(1);
        }
        let refresh = refresh
            && (sent.unchanged_refreshes <= SETTLING_REFRESHES
                || sent.unchanged_refreshes.is_multiple_of(QUIET_REFRESH_EVERY));
        if due.is_empty() && !refresh && !is_changed {
            return None;
        }
        // The copies this player was sent a state of longest ago go first. By each state's own
        // age alone, an area with more news than a packet holds would send the same objects
        // every time, those whose owner's packets come first, and the rest would never move.
        in_turn(&mut due, sent);
        if due.len() > MAX_OBJECTS_PER_PACKET {
            sent.left_over = due.split_off(MAX_OBJECTS_PER_PACKET);
        }
        for (version, update) in &due {
            sent.sending(update, *version);
        }
        sent.owned = owned;
        sent.gone = area.gone;
        sent.children.clone_from(&children);
        Some(Packet::ObjectUpdates {
            level: place.0,
            area: place.1,
            owned,
            gone: area.gone,
            children,
            states: due.into_iter().map(|(_, update)| update).collect(),
        })
    }

    /// Packets of the states `player`, now in `place`, has had none of for `OVERDUE_TICKS` or
    /// never had, beyond the packet `updates_for` gave it this tick, longest waiting first, up
    /// to `MOST_OVERDUE_STATES`. Call it after that, once a tick. Each packet repeats what that
    /// one said of who runs what and what is gone, which a packet cannot leave out.
    ///
    /// With more moving objects than a packet holds, one packet a tick told each copy of its
    /// object only every few ticks: at 8 owners with four each, about 8 times a second, and at
    /// 16 with eight each, twice, so a copy was blended toward a state long gone.
    pub fn overdue_for(&mut self, player: PlayerId, place: Place) -> Vec<Packet> {
        let Some(sent) = self.sent.get_mut(usize::from(player.get())) else {
            return Vec::new();
        };
        // Not asked about this place this tick: there is no first packet to go beyond.
        if sent.place != Some(place) || !self.areas.contains_key(&place) {
            return Vec::new();
        }
        // What `updates_for` left this tick, still in turn: sending its packet moved none of
        // these, and nothing came in since.
        let mut due = std::mem::take(&mut sent.left_over);
        due.retain(|(_, update)| sent.waited(object_id(&update.state)) >= OVERDUE_TICKS);
        due.truncate(MOST_OVERDUE_STATES);
        for (version, update) in &due {
            sent.sending(update, *version);
        }
        due.chunks(MAX_OBJECTS_PER_PACKET)
            .map(|chunk| Packet::ObjectUpdates {
                level: place.0,
                area: place.1,
                owned: sent.owned,
                gone: sent.gone,
                children: sent.children.clone(),
                states: chunk.iter().map(|&(_, update)| update).collect(),
            })
            .collect()
    }

    /// Who runs object `id` of `place`, and where it last was, if the server has heard.
    #[must_use]
    pub fn owner_and_position(&self, place: Place, id: u16) -> Option<(PlayerId, [f32; 3])> {
        let area = self.areas.get(&place)?;
        let owner = area.owner_of(id)?;
        let stored = area.states.get(&id)?;
        Some((owner, object_position(&stored.update.state)))
    }

    /// Forgets what a departed player was sent, so whoever takes their number starts afresh.
    pub fn forget(&mut self, player: PlayerId) {
        if let Some(sent) = self.sent.get_mut(usize::from(player.get())) {
            *sent = Sent::default();
        }
    }
}

/// One player's report on the objects where they are, as an `Objects` packet carries it.
#[derive(Clone, Copy, Debug)]
pub struct Report<'a> {
    /// The send slot the player's bridge read the states in.
    pub sequence: u32,
    pub gone: &'a ObjectSet,
    pub gone_children: &'a [u16],
    pub states: &'a [ObjectState],
}

impl Area {
    /// Gives each object an owner among those of `here`, the players in this area, whose
    /// games are running. One a player has claimed stays theirs while the claim holds and
    /// they are here and running. With nobody running, everything stays whose it was: there
    /// is nobody to run it, nor to see it stand still.
    fn assign(&mut self, here: &[Present], now: Instant) {
        let here: Vec<Present> = here.iter().filter(|p| p.running).copied().collect();
        let here = here.as_slice();
        let Some(anchor) = here.iter().min_by_key(|p| p.joined) else {
            return;
        };
        self.claims.retain(|_, until| now < *until);
        for id in 1..=MAX_OBJECT_ID {
            let current = self
                .owners
                .get(&id)
                .and_then(|owner| here.iter().find(|p| p.player == *owner));
            if current.is_some() && self.is_claimed(id, now) {
                continue;
            }
            let position = self
                .states
                .get(&id)
                .map(|stored| object_position(&stored.update.state))
                .filter(|position| position.iter().all(|value| value.is_finite()));
            let owner = match position {
                Some(position) => nearest_keeping(here, anchor, position, current),
                None => current.unwrap_or(anchor),
            };
            self.owners.insert(id, owner.player);
        }
    }
}

/// The player in `here` nearest `position`, unless `current` is within `HANDOVER_MARGIN` of being
/// as near. `fallback` is one of `here`, so there is always an answer.
fn nearest_keeping<'a>(
    here: &'a [Present],
    fallback: &'a Present,
    position: [f32; 3],
    current: Option<&'a Present>,
) -> &'a Present {
    let nearest = here
        .iter()
        .min_by(|a, b| a.distance_to(position).total_cmp(&b.distance_to(position)))
        .unwrap_or(fallback);
    match current {
        Some(owner)
            if owner.distance_to(position) <= nearest.distance_to(position) + HANDOVER_MARGIN =>
        {
            owner
        }
        _ => nearest,
    }
}

#[cfg(test)]
mod tests;
