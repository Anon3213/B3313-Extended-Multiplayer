//! How the other players in a session reach the game: their states written into its remote
//! slots, the order it puts their names in, and the round trip its list of players shows.

use crate::client::slot_for;
use crate::mailbox::{
    Mailbox, NAME_ORDER_BYTES, NameOrder, PING_BYTES, PingText, REMOTE_SLOT_COUNT, REMOTE_SLOTS,
    RemoteSlot,
};
use crate::ram::ProcessMemory;
use crate::text;
use b3313_protocol::{PlayerId, PlayerState, Whereabouts};
use std::io;
use std::time::{Duration, Instant};

/// The farthest from the origin along any axis a player shown in the game may be. Super Mario
/// 64's levels end at 8192 units, and B3313's scaled ones not many times farther, so this is
/// far beyond any level. The game turns a player's place on its screen into whole numbers for
/// their name tag, and on its processor a float too large for that conversion stops the game:
/// a state from another player's bridge, which may send anything, is shown only within this.
const FARTHEST_SHOWN: f32 = 1.0e6;

/// Whether `state` is one the game may be given to show: its place is a number, and within
/// `FARTHEST_SHOWN` on every axis.
fn may_show(state: &PlayerState) -> bool {
    Whereabouts::of(state)
        .position
        .iter()
        .all(|value| value.abs() <= FARTHEST_SHOWN)
}

/// A player is written again after this many draws even if nothing about them changed: a
/// game whose slots were cleared under the bridge, as when its lease ran out while the PC
/// slept, has everyone back within a second.
const REFRESH_DRAWS: u8 = 60;

/// What a remote slot was last given, and how many draws ago.
#[derive(Clone, Copy, Debug)]
struct Shown {
    state: PlayerState,
    draws_since: u8,
}

/// What each remote slot shows, so departures can be cleared, and a player who has not
/// changed since the last draw is not written into the game again: each write is four calls
/// into the emulator's process, sixty times a second for every player.
#[derive(Debug, Default)]
pub struct ShownPlayers([Option<Shown>; REMOTE_SLOT_COUNT]);

impl ShownPlayers {
    fn slots(&self) -> impl Iterator<Item = RemoteSlot> + '_ {
        (0..REMOTE_SLOTS)
            .zip(self.0)
            .filter_map(|(index, shown)| shown.and(RemoteSlot::new(index)))
    }
}

/// Writes every player in a snapshot into the game, and clears slots of players who left. A
/// player whose state the game may not be given (`may_show`) is shown as one who left.
///
/// # Errors
/// Fails if the game's memory cannot be written.
pub fn apply_snapshot<M: ProcessMemory>(
    mailbox: &Mailbox<M>,
    me: PlayerId,
    players: &[(PlayerId, PlayerState)],
    shown: &mut ShownPlayers,
) -> io::Result<()> {
    let mut present = ShownPlayers::default();
    for (other, state) in players.iter().filter(|(_, state)| may_show(state)) {
        let Some(slot) = slot_for(me, *other) else {
            continue;
        };
        let index = usize::from(slot.index());
        let now_shown = match shown.0.get(index).copied().flatten() {
            Some(last) if last.state == *state && last.draws_since < REFRESH_DRAWS => Shown {
                draws_since: last.draws_since + 1,
                ..last
            },
            _ => {
                mailbox.write_remote_player(slot, state)?;
                Shown {
                    state: *state,
                    draws_since: 0,
                }
            }
        };
        if let Some(entry) = present.0.get_mut(index) {
            *entry = Some(now_shown);
        }
    }
    for slot in shown.slots() {
        let is_present = present.0.get(usize::from(slot.index()));
        if is_present.is_none_or(Option::is_none) {
            mailbox.clear_remote_player(slot)?;
        }
    }
    *shown = present;
    Ok(())
}

/// Removes every player this bridge put into the game.
///
/// # Errors
/// Fails if the game's memory cannot be written.
pub fn clear_all<M: ProcessMemory>(
    mailbox: &Mailbox<M>,
    shown: &mut ShownPlayers,
) -> io::Result<()> {
    for slot in shown.slots() {
        mailbox.clear_remote_player(slot)?;
    }
    *shown = ShownPlayers::default();
    Ok(())
}

/// The remote slots in the order the game is to put names over their Marios, nearest first, as
/// the mailbox's `nameOrder` has them: the players in the local Mario's level and area, at
/// `here`, by how near, then everyone else and the empty slots in the slots' order. Each slot
/// is its number plus one. With no state of the local Mario, the slots' own order.
#[must_use]
pub fn name_order(
    me: PlayerId,
    here: Option<&PlayerState>,
    players: &[(PlayerId, PlayerState)],
) -> NameOrder {
    let mut distances = [f32::INFINITY; REMOTE_SLOT_COUNT];
    if let Some(here) = here.map(Whereabouts::of) {
        for (other, state) in players {
            let distance = here.distance_to(&Whereabouts::of(state));
            let slot = slot_for(me, *other).map(|slot| usize::from(slot.index()));
            if let (Some(distance), Some(entry)) =
                (distance, slot.and_then(|at| distances.get_mut(at)))
            {
                // A place that is no number is nowhere near.
                *entry = if distance.is_nan() {
                    f32::INFINITY
                } else {
                    distance
                };
            }
        }
    }
    let mut slots: Vec<(f32, u8)> = distances.into_iter().zip(0..REMOTE_SLOTS).collect();
    // Stable, so that slots as near, as those far off, keep their own order.
    slots.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut order = [0; NAME_ORDER_BYTES];
    for (entry, (_, slot)) in order.iter_mut().zip(slots) {
        *entry = slot + 1;
    }
    order
}

/// How seldom the game is given the order of names again while it changes: players at about
/// the same distance would otherwise swap names in the game at every frame.
const NAME_ORDER_EVERY: Duration = Duration::from_millis(250);
/// How often it is given again though nothing changed, for a game that was reset.
const NAME_ORDER_REFRESH: Duration = Duration::from_secs(5);

/// The order of names the game was last given, and when.
#[derive(Debug, Default)]
pub struct NamesTold(Option<(NameOrder, Instant)>);

impl NamesTold {
    /// Gives the game the order of names for the players as they are now, if it changed and
    /// was not given a moment ago, or was given long ago.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn tell<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        order: NameOrder,
        now: Instant,
    ) -> io::Result<()> {
        let is_due = self.0.is_none_or(|(told, at)| {
            let since = now.saturating_duration_since(at);
            since >= NAME_ORDER_REFRESH || (told != order && since >= NAME_ORDER_EVERY)
        });
        if is_due {
            mailbox.write_name_order(&order)?;
            self.0 = Some((order, now));
        }
        Ok(())
    }
}

/// The most milliseconds the game's list shows for a round trip, which fills its field.
const PING_MOST: u128 = 999;

/// The player's round trip as the game's list of players shows it: whole milliseconds, at
/// most `PING_MOST`, or nothing before one is known.
#[must_use]
pub fn ping_text(round_trip: Option<Duration>) -> PingText {
    let shown = round_trip.map(|took| took.as_millis().min(PING_MOST).to_string());
    text::field::<PING_BYTES>(shown.as_deref().unwrap_or_default())
}

/// The round trip the game was last given to show, as text.
#[derive(Debug, Default)]
pub struct PingTold(Option<PingText>);

impl PingTold {
    /// Gives the game the player's round trip, if it is not what the game shows already.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn tell<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        round_trip: Option<Duration>,
    ) -> io::Result<()> {
        let text = ping_text(round_trip);
        if self.0 != Some(text) {
            mailbox.write_ping(&text)?;
            self.0 = Some(text);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{ShownPlayers, apply_snapshot, clear_all};
    use crate::layout::len;
    use crate::mailbox::Mailbox;
    use crate::mailbox::testing::{game, raw};
    use crate::ram::N64Ram;
    use b3313_protocol::{PLAYER_STATE_SIZE, PlayerId};
    use std::io;
    use std::time::{Duration, Instant};

    fn id(value: u8) -> PlayerId {
        PlayerId::new(value).unwrap_or_else(|| unreachable!())
    }

    /// A player's state as the game lays it out, in `level` and area 1 at `x` along the X axis.
    fn standing(level: u8, x: f32) -> b3313_protocol::PlayerState {
        let mut state = [0; PLAYER_STATE_SIZE];
        state[..8].copy_from_slice(&[1, 1, 0, level, 0, 0, 0, 0]);
        state[4..8].copy_from_slice(&x.to_be_bytes());
        state
    }

    #[test]
    fn names_go_to_the_nearest_players_in_the_same_area_first() {
        // Player 2's game: player 3, in slot 2, is nearest; player 0, in slot 0, farther;
        // player 1 is in another level and player 4's place is no number, so both come after
        // with the empty slots, in the slots' order. Each slot is its number plus one, and the
        // last byte, for no slot, is 0.
        let players = [
            (id(0), standing(9, 500.0)),
            (id(1), standing(6, 10.0)),
            (id(3), standing(9, -100.0)),
            (id(4), standing(9, f32::NAN)),
        ];
        let order = super::name_order(id(2), Some(&standing(9, 0.0)), &players);
        let mut expected = [3, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 0];
        assert_eq!(order, expected);
        // With no Mario of its own the game goes by the slots.
        expected = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 0];
        assert_eq!(super::name_order(id(2), None, &players), expected);
    }

    #[test]
    fn the_order_of_names_is_given_again_only_when_it_changed_and_not_at_once() -> io::Result<()> {
        use crate::mailbox::testing::written;
        let process = game();
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut told = super::NamesTold::default();
        let start = Instant::now();
        let first = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 0];
        let mut second = first;
        second.swap(0, 1);
        // struct MpPeople at 0x5170 has the order at 0x154.
        let order_at = 0x5170 + 0x154;
        told.tell(&mailbox, first, start)?;
        assert!(written(&process).contains(&order_at));
        assert_eq!(raw(&process, order_at, 16)?, first);
        // A change a moment later waits; one a quarter second on is given.
        told.tell(&mailbox, second, start + Duration::from_millis(100))?;
        assert_eq!(written(&process), Vec::<usize>::new());
        told.tell(&mailbox, second, start + Duration::from_millis(250))?;
        assert_eq!(raw(&process, order_at, 16)?, second);
        // No change is given again only after five seconds.
        written(&process);
        told.tell(&mailbox, second, start + Duration::from_secs(4))?;
        assert_eq!(written(&process), Vec::<usize>::new());
        told.tell(&mailbox, second, start + Duration::from_secs(6))?;
        assert!(written(&process).contains(&order_at));
        Ok(())
    }

    #[test]
    fn the_round_trip_is_given_the_game_as_whole_milliseconds_when_it_changes() -> io::Result<()> {
        use crate::mailbox::testing::written;
        let process = game();
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut told = super::PingTold::default();
        // struct MpPeople at 0x5170 has the round trip at 0x164: up to three characters and
        // the end, as the game draws text.
        let ping_at = 0x5170 + 0x164;
        told.tell(&mailbox, Some(Duration::from_micros(85_700)))?;
        assert_eq!(raw(&process, ping_at, 4)?, b"85\0\0");
        written(&process);
        told.tell(&mailbox, Some(Duration::from_micros(85_200)))?;
        assert_eq!(written(&process), Vec::<usize>::new());
        // A round trip of more than the field holds is the most it does.
        told.tell(&mailbox, Some(Duration::from_secs(3)))?;
        assert_eq!(raw(&process, ping_at, 4)?, b"999\0");
        // None known, as after joining again: none shown.
        told.tell(&mailbox, None)?;
        assert_eq!(raw(&process, ping_at, 4)?, [0; 4]);
        Ok(())
    }

    fn slot_contents(process: &crate::ram::testing::FakeProcess, slot: usize) -> io::Result<u8> {
        let at = len::MAILBOX_PLAYERS_OFFSET + slot * len::PLAYER_SLOT_SIZE;
        Ok(raw(process, at, 4)?.first().copied().unwrap_or_default())
    }

    #[test]
    fn snapshots_fill_slots_and_departures_are_cleared() -> io::Result<()> {
        let process = game();
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut shown = ShownPlayers::default();
        let me = id(2);

        apply_snapshot(
            &mailbox,
            me,
            &[
                (id(0), [10; PLAYER_STATE_SIZE]),
                (id(5), [15; PLAYER_STATE_SIZE]),
            ],
            &mut shown,
        )?;
        assert_eq!(slot_contents(&process, 0)?, 10);
        assert_eq!(slot_contents(&process, 4)?, 15);

        apply_snapshot(
            &mailbox,
            me,
            &[(id(5), [15; PLAYER_STATE_SIZE])],
            &mut shown,
        )?;
        assert_eq!(slot_contents(&process, 0)?, 0);
        assert_eq!(slot_contents(&process, 4)?, 15);

        clear_all(&mailbox, &mut shown)?;
        assert_eq!(slot_contents(&process, 4)?, 0);
        Ok(())
    }

    #[test]
    fn a_player_who_has_not_changed_is_written_again_only_now_and_then() -> io::Result<()> {
        let process = game();
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut shown = ShownPlayers::default();
        // How many times slot 0 was written: each write moves its sequence on by two.
        let writes = || -> io::Result<u32> {
            let at = len::MAILBOX_PLAYERS_OFFSET + len::PLAYER_SLOT_SEQUENCE_OFFSET;
            let sequence = raw(&process, at, 4)?;
            Ok(sequence.first_chunk().map_or(0, |b| u32::from_be_bytes(*b)) / 2)
        };
        let draw = |state: u8, shown: &mut ShownPlayers| {
            let players = [(id(0), [state; PLAYER_STATE_SIZE])];
            apply_snapshot(&mailbox, id(1), &players, shown)
        };

        for _ in 0..super::REFRESH_DRAWS {
            draw(10, &mut shown)?;
        }
        assert_eq!(writes()?, 1, "standing still");
        draw(11, &mut shown)?;
        assert_eq!(writes()?, 2, "a change is written at once");
        // Wiped under the bridge, as a lease that ran out wipes the players.
        let players = crate::layout::MAILBOX_ADDR + crate::layout::MAILBOX_PLAYERS_OFFSET;
        N64Ram::new(&process, 0).write(players, &[0; 4])?;
        for _ in 0..=super::REFRESH_DRAWS {
            draw(11, &mut shown)?;
        }
        assert_eq!(slot_contents(&process, 0)?, 11, "back within the refresh");
        Ok(())
    }

    #[test]
    fn a_snapshot_listing_the_local_player_does_not_overwrite_another_slot() -> io::Result<()> {
        let process = game();
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut shown = ShownPlayers::default();

        apply_snapshot(
            &mailbox,
            id(0),
            &[(id(0), [9; PLAYER_STATE_SIZE])],
            &mut shown,
        )?;

        for slot in 0..15 {
            assert_eq!(slot_contents(&process, slot)?, 0);
        }
        Ok(())
    }

    #[test]
    fn a_player_said_to_be_beyond_any_level_is_not_given_to_the_game() -> io::Result<()> {
        let process = game();
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut shown = ShownPlayers::default();
        let at = |x: f32| {
            let mut state = [1; PLAYER_STATE_SIZE];
            if let Some(position) = state.get_mut(4..8) {
                position.copy_from_slice(&x.to_be_bytes());
            }
            state
        };
        // Far, but in a level as large as any; then a number too large for the game to turn
        // into a place on its screen, which a bridge may send though no game would.
        apply_snapshot(&mailbox, id(5), &[(id(0), at(-9000.0))], &mut shown)?;
        assert_eq!(slot_contents(&process, 0)?, 1);
        for beyond in [1.0e30, -2.0e6, f32::INFINITY, f32::NAN] {
            apply_snapshot(&mailbox, id(5), &[(id(0), at(beyond))], &mut shown)?;
            assert_eq!(slot_contents(&process, 0)?, 0, "{beyond}");
            apply_snapshot(&mailbox, id(5), &[(id(0), at(0.0))], &mut shown)?;
        }
        Ok(())
    }
}
