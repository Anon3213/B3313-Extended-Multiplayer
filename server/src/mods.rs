//! The recompiled game's mods as a session shares them (`b3313_protocol::mods`): which mods each
//! player's game runs, a number for each mod some game runs, and each one's tables (`shared`).
//! The server runs no mod: it keeps what games write in one order and tells each game what
//! changed since it last said where it is, so every game running a mod holds the same tables.
//!
//! Games share a mod only if they run it by the same name and hash. A game in a mod is in it for
//! a round, another each time it joins, and what it sent or was sent in an earlier round is never
//! taken in this one.

pub mod offered;
mod shared;

use b3313_protocol::PlayerId;
use b3313_protocol::mods::{ModId, ModMessage, Out, Share};
use shared::SharedMod;
pub use shared::TABLE_BYTES_MOST;
use std::collections::BTreeMap;
use std::time::Instant;

/// The most mods a session shares at once. A mod past them is not shared, and each game that
/// runs it plays it alone.
pub const SHARED_MOST: usize = 64;
/// Each game is told its shares again every this many ticks, once a second, so that one told
/// a change it lost, as a game far behind is, learns it soon.
const SHARES_RESEND_TICKS: u32 = 30;
/// The most mods one game may be alone in, so that no player's game can take every number by
/// mods nobody else runs.
const ALONE_MOST: usize = 16;
/// The most messages of the mods a game is sent in a tick, all its mods together: a mod's
/// news never crowds out the rest of what it is sent.
const PLAYER_SENT_PER_TICK: usize = 8;

/// A game's list of the mods it runs, as it said it.
#[derive(Debug, Default)]
struct Listing {
    /// The number of the whole list taken last, and the mods on it.
    list: Option<u16>,
    mods: Vec<ModId>,
    /// A list being said in parts: its number, and the mods of each place said so far.
    parts: Option<(u16, Vec<Option<ModId>>)>,
    /// The round given to this game's last membership of any mod.
    rounds: u8,
}

#[derive(Debug, Default)]
pub struct Mods {
    /// Each shared mod, at its number.
    shared: Vec<Option<SharedMod>>,
    listings: BTreeMap<PlayerId, Listing>,
    /// Whether the session's rules forbid sharing mods.
    forbidden: bool,
    /// What goes out at the next tick.
    outgoing: Vec<(PlayerId, ModMessage)>,
    ticks: u32,
}

impl Mods {
    /// Takes part of `player`'s list of mods. Once the list is whole, and newer than the last,
    /// the game joins the mods it added and leaves those it dropped, and is told its shares;
    /// told them again if it says the last list again.
    pub fn run(
        &mut self,
        player: PlayerId,
        list: u16,
        (first, total): (u8, u8),
        mods: Vec<ModId>,
        now: Instant,
    ) {
        let listing = self.listings.entry(player).or_default();
        if let Some(taken) = listing.list {
            if list == taken {
                self.tell_shares(player);
                return;
            }
            if !is_newer(list, taken) {
                return;
            }
        }
        let total = usize::from(total);
        let parts = match &mut listing.parts {
            Some((number, parts)) if *number == list && parts.len() == total => parts,
            _ => &mut listing.parts.insert((list, vec![None; total])).1,
        };
        for (place, id) in (usize::from(first)..).zip(mods) {
            if let Some(slot) = parts.get_mut(place) {
                *slot = Some(id);
            }
        }
        if parts.iter().any(Option::is_none) {
            return;
        }
        // A mod listed twice is run once.
        let mut whole: Vec<ModId> = Vec::new();
        for id in parts.drain(..).flatten() {
            if !whole.contains(&id) {
                whole.push(id);
            }
        }
        listing.parts = None;
        listing.list = Some(list);
        listing.mods = whole;
        self.follow(player, now);
        self.tell_shares(player);
    }

    /// The mods `player`'s game is to be in: those on its list, unless the rules forbid them.
    fn wanted(&self, player: PlayerId) -> &[ModId] {
        match self.listings.get(&player) {
            Some(listing) if !self.forbidden => &listing.mods,
            _ => &[],
        }
    }

    /// Takes `player`'s game out of each mod it is no longer to be in, and forgets a mod no
    /// game is left in.
    fn leave_unwanted(&mut self, player: PlayerId) {
        let unwanted: Vec<usize> = self
            .shared
            .iter()
            .enumerate()
            .filter_map(|(place, slot)| {
                let shared = slot.as_ref()?;
                let leaves =
                    shared.round_of(player).is_some() && !self.wanted(player).contains(&shared.id);
                leaves.then_some(place)
            })
            .collect();
        for place in unwanted {
            if let Some(slot) = self.shared.get_mut(place)
                && let Some(shared) = slot
            {
                shared.leave(player);
                if shared.is_empty() {
                    *slot = None;
                }
            }
        }
    }

    /// Brings `player`'s memberships in line with their list and the rules.
    fn follow(&mut self, player: PlayerId, now: Instant) {
        self.leave_unwanted(player);
        let wanted = self.wanted(player).to_vec();
        for id in wanted {
            let number = self.number_of(&id).or_else(|| {
                let alone_in = self
                    .shared
                    .iter()
                    .flatten()
                    .filter(|shared| shared.players() == [player])
                    .count();
                (alone_in < ALONE_MOST).then(|| self.open(id)).flatten()
            });
            if let Some(number) = number
                && self
                    .shared_mod(number)
                    .is_some_and(|m| m.round_of(player).is_none())
            {
                let round = self.next_round(player);
                if let Some(shared) = self.shared_mod_mut(number) {
                    shared.join(player, round, now);
                }
            }
        }
    }

    fn number_of(&self, id: &ModId) -> Option<u8> {
        let place = self
            .shared
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|shared| &shared.id == id))?;
        u8::try_from(place).ok()
    }

    /// Gives `id` the first free number, if any is.
    fn open(&mut self, id: ModId) -> Option<u8> {
        let place = match self.shared.iter().position(Option::is_none) {
            Some(place) => place,
            None if self.shared.len() < SHARED_MOST => {
                self.shared.push(None);
                self.shared.len() - 1
            }
            None => return None,
        };
        let number = u8::try_from(place).ok()?;
        if let Some(slot) = self.shared.get_mut(place) {
            *slot = Some(SharedMod::new(id));
        }
        Some(number)
    }

    /// Whether `player`'s game is in any mod shared now: only such a game sends its Mario's
    /// motion and is sent the others'.
    #[must_use]
    pub fn shares_any(&self, player: PlayerId) -> bool {
        !self.forbidden
            && self
                .shared
                .iter()
                .flatten()
                .any(|shared| shared.round_of(player).is_some())
    }

    fn shared_mod(&self, number: u8) -> Option<&SharedMod> {
        self.shared.get(usize::from(number))?.as_ref()
    }

    fn shared_mod_mut(&mut self, number: u8) -> Option<&mut SharedMod> {
        self.shared.get_mut(usize::from(number))?.as_mut()
    }

    fn next_round(&mut self, player: PlayerId) -> u8 {
        let listing = self.listings.entry(player).or_default();
        listing.rounds = listing.rounds.wrapping_add(1);
        listing.rounds
    }

    /// Queues `player`'s shares in each mod of their list.
    fn tell_shares(&mut self, player: PlayerId) {
        let Some(listing) = self.listings.get(&player) else {
            return;
        };
        let Some(list) = listing.list else {
            return;
        };
        let shares = listing
            .mods
            .iter()
            .map(|id| {
                let number = self.number_of(id)?;
                let round = self.shared_mod(number)?.round_of(player)?;
                Some(Share { number, round })
            })
            .collect();
        self.outgoing
            .push((player, ModMessage::ModsShared { list, shares }));
    }

    /// Takes items of `player`'s lane for the mod at `number`, and returns the answer that says
    /// how far it took them. Under `strict`, a game writes only its own player's table, and the
    /// global table only as the mod's authority.
    pub fn take(
        &mut self,
        player: PlayerId,
        (number, round): (u8, u8),
        items: Vec<(u32, Out)>,
        strict: bool,
        now: Instant,
    ) -> Option<ModMessage> {
        let taken = self
            .shared_mod_mut(number)?
            .take(player, round, items, strict, now)?;
        for behind in taken.behind {
            self.join_again(behind, number, now);
        }
        Some(ModMessage::ModTaken {
            number,
            round,
            out: taken.out,
            at: taken.at,
        })
    }

    /// `player`'s game, too far behind in the mod at `number`, leaves it and joins it anew, to be
    /// sent its tables whole.
    fn join_again(&mut self, player: PlayerId, number: u8, now: Instant) {
        let round = self.next_round(player);
        if let Some(shared) = self.shared_mod_mut(number) {
            shared.leave(player);
            shared.join(player, round, now);
        }
        self.tell_shares(player);
    }

    /// `player`'s game in the round has applied the mod at `number` as far as `applied`.
    pub fn applied(
        &mut self,
        player: PlayerId,
        (number, round): (u8, u8),
        applied: u32,
        now: Instant,
    ) {
        if let Some(shared) = self.shared_mod_mut(number) {
            shared.applied(player, round, applied, now);
        }
    }

    /// Passes on a message sent once by `player`'s game to the others in the mod, or to one.
    pub fn cast(
        &mut self,
        player: PlayerId,
        number: u8,
        peer: Option<PlayerId>,
        payload: &[u8],
        now: Instant,
    ) {
        let Some(shared) = self.shared_mod_mut(number) else {
            return;
        };
        for to in shared.cast_to(player, peer, payload.len(), now) {
            let message = ModMessage::ModCast {
                number,
                peer: Some(player),
                payload: payload.to_vec(),
            };
            self.outgoing.push((to, message));
        }
    }

    /// `player` is no longer in the session: their game leaves every mod.
    pub fn lost(&mut self, player: PlayerId) {
        if self.listings.remove(&player).is_some() {
            self.leave_unwanted(player);
        }
    }

    /// Whether the session's rules forbid sharing mods. Forbidden, every game leaves every mod,
    /// and is told it shares none; allowed again, each joins those it runs.
    pub fn forbid(&mut self, forbidden: bool, now: Instant) {
        if forbidden == self.forbidden {
            return;
        }
        self.forbidden = forbidden;
        let players: Vec<PlayerId> = self.listings.keys().copied().collect();
        for player in players {
            self.follow(player, now);
            self.tell_shares(player);
        }
    }

    /// What goes to each game now: what was queued since the last tick, and each game's news of
    /// each mod it is in.
    pub fn tick(&mut self, now: Instant) -> Vec<(PlayerId, ModMessage)> {
        self.ticks = self.ticks.wrapping_add(1);
        if self.ticks.is_multiple_of(SHARES_RESEND_TICKS) {
            // Each game also joins what it could not before: a mod another game opened since,
            // or a number freed in a session that had none.
            let players: Vec<PlayerId> = self.listings.keys().copied().collect();
            for player in players {
                self.follow(player, now);
                self.tell_shares(player);
            }
        }
        let mut stuck = Vec::new();
        for (place, slot) in self.shared.iter_mut().enumerate() {
            let (Some(shared), Ok(number)) = (slot, u8::try_from(place)) else {
                continue;
            };
            shared.see_to_seed(now);
            shared.prune();
            stuck.extend(shared.stuck(now).into_iter().map(|player| (player, number)));
        }
        for (player, number) in stuck {
            self.join_again(player, number, now);
        }
        let mut outgoing = std::mem::take(&mut self.outgoing);
        // Each game's budget goes to its mods in turn, a different one first each tick.
        let mut budgets: BTreeMap<PlayerId, usize> = BTreeMap::new();
        let count = self.shared.len();
        let first = usize::try_from(self.ticks).unwrap_or(0);
        for step in 0..count {
            let place = first.wrapping_add(step) % count;
            let (Some(Some(shared)), Ok(number)) =
                (self.shared.get_mut(place), u8::try_from(place))
            else {
                continue;
            };
            for player in shared.players() {
                let budget = budgets.entry(player).or_insert(PLAYER_SENT_PER_TICK);
                let sends = shared.sends_for(player, number, *budget, now);
                *budget = budget.saturating_sub(sends.len());
                outgoing.extend(sends.into_iter().map(|send| (player, send)));
            }
        }
        outgoing
    }
}

/// Whether list number `list` came after `taken`, the numbers going round past 65535.
const fn is_newer(list: u16, taken: u16) -> bool {
    let ahead = list.wrapping_sub(taken);
    ahead != 0 && ahead < 0x8000
}

#[cfg(test)]
mod tests;
