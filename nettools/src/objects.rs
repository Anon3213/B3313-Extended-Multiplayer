//! Simulated synced objects for the load test, and how often each player is told of others'.
//!
//! Each simulated player runs in a lane of its own (`LANE_WIDTH` apart) with its objects beside
//! it, moving with it, so the server, which gives an object to the player nearest it, gives each
//! player its own; and as they move in every send slot, each object's state is news every time.
//! The players learn what they own and send it as a bridge does: the server first gives every
//! object to the player there longest, whose game reports where they are, and then hands each to
//! the player nearest it, and every game sends only the states of those it is told it owns,
//! chosen by the bridge's own `ObjectSender`.
//!
//! Each player measures, for each of the others' objects, how often a fresh state of it came:
//! one its owner read in a later send slot than the last it was told of. Gaps are counted on
//! the owner's timeline, in its send slots, as the bridge draws a copy by them
//! (`b3313_bridge::object_motion`), so the observer's own scheduling does not blur them.

use crate::motion::{LANE_WIDTH, SPEED};
use b3313_bridge::client::Connection;
use b3313_bridge::mailbox::{ObjectsOut, Place};
use b3313_bridge::objects::{ObjectNews, ObjectSender};
use b3313_bridge::pacing::SEND_INTERVAL;
use b3313_protocol::objects::object_id;
use b3313_protocol::{OBJECT_STATE_SIZE, ObjectSet, ObjectState, ObjectUpdate, PlayerId};
use std::collections::HashMap;
use std::fmt;
use std::io;
use std::time::{Duration, Instant};

/// How far apart along x one player's objects are.
const OBJECT_SPACING: f32 = 100.0;
/// Fresh states told before this much time has passed are not measured, while the server learns
/// where the objects are and hands each to its player.
const SETTLE: Duration = Duration::from_secs(2);

/// The number of object `index` of the player in `lane`, each player having `per_player`.
#[must_use]
pub fn object_number(lane: u8, index: u8, per_player: u8) -> u16 {
    u16::from(lane) * u16::from(per_player) + u16::from(index) + 1
}

/// Object `index` of the player in `lane`, `seconds` into the run: beside that player, moving
/// with them.
#[must_use]
pub fn moving_object(lane: u8, index: u8, per_player: u8, seconds: f32) -> ObjectState {
    let mut state = [0; OBJECT_STATE_SIZE];
    let id = object_number(lane, index, per_player).to_be_bytes();
    let x = (SPEED * seconds + f32::from(index) * OBJECT_SPACING).to_be_bytes();
    let z = (f32::from(lane) * LANE_WIDTH).to_be_bytes();
    // `id`, two bytes, then `pos`.
    let fields = id.iter().chain(&[0; 2]).chain(&x).chain(&[0; 4]).chain(&z);
    for (slot, byte) in state.iter_mut().zip(fields) {
        *slot = *byte;
    }
    state
}

/// One simulated player's objects: those of every player in its area, of which it sends the
/// ones the server says it owns, and its measure of how often it is told of the others'.
#[derive(Debug)]
pub struct ObjectPlay {
    place: Place,
    /// The lanes of every player in this area, this one's among them.
    lanes: Vec<u8>,
    lane: u8,
    per_player: u8,
    owned: ObjectSet,
    sender: ObjectSender,
    meter: ObjectMeter,
}

impl ObjectPlay {
    /// The objects of the player in `lane` of `place`, where the players of `lanes` are, each
    /// with `per_player` objects; measured from `start` on, once they have settled.
    #[must_use]
    pub fn new(place: Place, lanes: Vec<u8>, lane: u8, per_player: u8, start: Instant) -> Self {
        Self {
            place,
            lanes,
            lane,
            per_player,
            owned: ObjectSet::default(),
            sender: ObjectSender::default(),
            meter: ObjectMeter::new(start),
        }
    }

    /// Reports the objects this player's game owns, as they are `seconds` into the run, as a
    /// bridge does in each send slot after its player's state.
    ///
    /// # Errors
    /// Fails if the socket fails.
    pub fn send(
        &mut self,
        connection: &mut Connection,
        seconds: f32,
        now: Instant,
    ) -> io::Result<()> {
        let per_player = self.per_player;
        let states = self
            .lanes
            .iter()
            .flat_map(|&lane| {
                (0..per_player).map(move |index| moving_object(lane, index, per_player, seconds))
            })
            .filter(|state| self.owned.contains(object_id(state)))
            .collect();
        let out = ObjectsOut {
            place: self.place,
            gone: ObjectSet::default(),
            states,
        };
        let picked = self.sender.pick(&out, now);
        connection.send_objects(&out, picked, Vec::new())
    }

    /// Takes what the server said about the objects here: what this player owns, and others'
    /// states.
    pub fn take(&mut self, news: &ObjectNews, now: Instant) {
        if news.place != self.place {
            return;
        }
        self.owned = news.owned;
        self.meter.told(now, &news.states);
    }

    /// How often this player was told of each of the others' objects, up to `now`.
    #[must_use]
    pub fn report(&self, now: Instant) -> ObjectReport {
        let others = self.lanes.iter().filter(|&&lane| lane != self.lane);
        let numbers = others.flat_map(|&lane| {
            (0..self.per_player).map(move |index| object_number(lane, index, self.per_player))
        });
        self.meter.report(numbers, now)
    }
}

/// Whether send slot `later` comes after `earlier`, allowing for the count wrapping.
fn is_later(later: u32, earlier: u32) -> bool {
    (1..u32::MAX / 2).contains(&later.wrapping_sub(earlier))
}

/// How often fresh states of others' objects came to one player.
#[derive(Debug)]
pub struct ObjectMeter {
    /// When measuring begins.
    from: Instant,
    /// Each object's newest state told: its owner, and the send slot that owner read it in.
    newest: HashMap<u16, (PlayerId, u32)>,
    /// Fresh states told of each object since `from`.
    fresh: HashMap<u16, u32>,
    /// Send slots between consecutive fresh states of one object from one owner, since `from`.
    gaps: Vec<u32>,
}

impl ObjectMeter {
    /// A meter for a run that began at `start`, which measures once the run has settled.
    #[must_use]
    pub fn new(start: Instant) -> Self {
        Self {
            from: start + SETTLE,
            newest: HashMap::new(),
            fresh: HashMap::new(),
            gaps: Vec::new(),
        }
    }

    /// Records the states told at `now`. One of a send slot no later than the newest told of
    /// its object by the same owner is not fresh; one from a new owner is, but no gap is
    /// counted across the change, as two owners' slots do not count alike.
    pub fn told(&mut self, now: Instant, updates: &[ObjectUpdate]) {
        for update in updates {
            let id = object_id(&update.state);
            let previous = self.newest.get(&id).copied();
            let same_owner = previous.filter(|&(owner, _)| owner == update.owner);
            if same_owner.is_some_and(|(_, slot)| !is_later(update.sequence, slot)) {
                continue;
            }
            self.newest.insert(id, (update.owner, update.sequence));
            if now < self.from {
                continue;
            }
            *self.fresh.entry(id).or_default() += 1;
            if let Some((_, slot)) = same_owner {
                self.gaps.push(update.sequence.wrapping_sub(slot));
            }
        }
    }

    /// The rate of fresh states of each of `objects`, which this player should have been told
    /// of, up to `now`; one never told of counts as zero.
    #[must_use]
    pub fn report(&self, objects: impl IntoIterator<Item = u16>, now: Instant) -> ObjectReport {
        let seconds = now.saturating_duration_since(self.from).as_secs_f64();
        let rates = objects
            .into_iter()
            .map(|id| {
                let fresh = self.fresh.get(&id).copied().unwrap_or(0);
                f64::from(fresh) / seconds.max(f64::EPSILON)
            })
            .collect();
        ObjectReport {
            rates,
            gaps: self.gaps.clone(),
        }
    }
}

/// How often players were told of others' objects, over a run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ObjectReport {
    /// Fresh states a second, for each object a player should have been told of, for every
    /// player measured: each player's copy of an object counts once.
    pub rates: Vec<f64>,
    /// Send slots between consecutive fresh states of one copy.
    pub gaps: Vec<u32>,
}

impl ObjectReport {
    /// Adds another player's measures to these.
    pub fn merge(&mut self, other: Self) {
        self.rates.extend(other.rates);
        self.gaps.extend(other.gaps);
    }
}

/// The value `percent` of the way up `sorted`, rounding down: 50 is the median.
fn percentile<T: Copy>(sorted: &[T], percent: usize) -> Option<T> {
    let index = sorted.len().checked_sub(1)? * percent / 100;
    sorted.get(index).copied()
}

fn gap_millis(slots: u32) -> f64 {
    (SEND_INTERVAL * slots).as_secs_f64() * 1000.0
}

impl fmt::Display for ObjectReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut rates = self.rates.clone();
        rates.sort_by(f64::total_cmp);
        let (Some(median), Some(slowest_tenth)) = (percentile(&rates, 50), percentile(&rates, 10))
        else {
            return f.write_str("no other player's objects to be told of");
        };
        let never = rates.iter().filter(|&&rate| rate <= 0.0).count();
        write!(
            f,
            "{} copies told of {median:.1} times a second (median), the slowest tenth \
             {slowest_tenth:.1} or less, {never} never",
            rates.len(),
        )?;
        let mut gaps = self.gaps.clone();
        gaps.sort_unstable();
        if let (Some(most), Some(worst)) = (percentile(&gaps, 90), gaps.last()) {
            write!(
                f,
                "; a fresh state within {:.0} ms nine times in ten, {:.0} ms at worst",
                gap_millis(most),
                gap_millis(*worst),
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{ObjectMeter, ObjectReport, SETTLE, moving_object};
    use crate::motion::moving_state;
    use b3313_protocol::objects::{MAX_OBJECT_ID, object_id, object_position};
    use b3313_protocol::{MAX_PLAYERS, ObjectState, ObjectUpdate, PlayerId, Whereabouts};
    use b3313_server::objects::HANDOVER_MARGIN;
    use std::collections::HashSet;
    use std::time::{Duration, Instant};

    fn player(id: u8) -> PlayerId {
        PlayerId::new(id).unwrap_or_else(|| unreachable!())
    }

    fn update(owner: u8, sequence: u32, state: ObjectState) -> ObjectUpdate {
        ObjectUpdate {
            owner: player(owner),
            sequence,
            state,
        }
    }

    /// The server hands each object to its own player only if that player is nearer it than
    /// any other by more than the handover margin, and the game's numbers must all be valid.
    #[test]
    fn each_object_is_numbered_apart_and_clearly_nearest_its_own_player() {
        let per_player = u8::try_from(MAX_OBJECT_ID / u16::from(MAX_PLAYERS)).unwrap_or(0);
        let seconds = 3.5;
        let mut numbers = HashSet::new();
        for lane in 0..MAX_PLAYERS {
            for index in 0..per_player {
                let state = moving_object(lane, index, per_player, seconds);
                let id = object_id(&state);
                assert!((1..=MAX_OBJECT_ID).contains(&id), "{id}");
                assert!(numbers.insert(id), "{id} twice");
                let distance = |other: u8| {
                    let at = Whereabouts::of(&moving_state(1, other, seconds)).position;
                    let object = object_position(&state);
                    let squares: f32 = at.iter().zip(object).map(|(a, b)| (a - b) * (a - b)).sum();
                    squares.sqrt()
                };
                let own = distance(lane);
                for other in (0..MAX_PLAYERS).filter(|&other| other != lane) {
                    assert!(
                        own + HANDOVER_MARGIN < distance(other),
                        "{id} by lane {other}"
                    );
                }
            }
        }
    }

    #[test]
    fn only_fresh_states_after_settling_count_and_gaps_are_in_the_owners_slots() {
        let start = Instant::now();
        let mut meter = ObjectMeter::new(start);
        let later = start + SETTLE;
        let (a, b, c) = (
            moving_object(0, 0, 3, 0.0),
            moving_object(0, 1, 3, 0.0),
            moving_object(0, 2, 3, 0.0),
        );
        // Before settling: remembered, not counted.
        meter.told(start, &[update(1, 10, a)]);
        // Object a every slot, with a repeat and an older state that are not fresh.
        meter.told(
            later,
            &[update(1, 11, a), update(1, 11, a), update(1, 9, a)],
        );
        meter.told(later, &[update(1, 12, a)]);
        // Object b every fourth slot, then from another owner, whose slot counts no gap.
        meter.told(
            later,
            &[update(1, 20, b), update(1, 24, b), update(2, 3, b)],
        );
        let seconds = 2.0;
        let report = meter.report(
            [a, b, c].map(|state| object_id(&state)),
            later + Duration::from_secs_f64(seconds),
        );
        assert_eq!(report.rates, [2.0 / seconds, 3.0 / seconds, 0.0]);
        assert_eq!(report.gaps, [1, 1, 4]);
    }

    #[test]
    fn a_report_gives_the_median_the_slowest_tenth_and_the_copies_never_told_of() {
        let mut report = ObjectReport {
            rates: (1..=9).map(f64::from).collect(),
            gaps: (1..=10).collect(),
        };
        report.merge(ObjectReport {
            rates: vec![0.0],
            gaps: vec![30],
        });
        // Ten copies, 0 to 9 a second; gaps of 1 to 10 slots of 33 ms, and one of 30.
        assert_eq!(
            report.to_string(),
            "10 copies told of 4.0 times a second (median), the slowest tenth 0.0 or less, \
             1 never; a fresh state within 330 ms nine times in ten, 990 ms at worst"
        );
        assert_eq!(
            ObjectReport::default().to_string(),
            "no other player's objects to be told of"
        );
    }
}
