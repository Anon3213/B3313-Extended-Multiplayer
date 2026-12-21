//! One mod as a session shares it: its tables, the games in it and the one order of what
//! happens to them, which every game is told from where it has applied to.
//!
//! Each change takes the mod's next number. A field keeps only its newest value, with that
//! value's number, so a game behind is told each field once, and a joiner, at 0, the tables
//! whole. A field set to nil is kept as nil until every game has applied past it, and a field
//! written replaces whatever was under it, here as in each game.

use crate::limits::Bucket;
use b3313_protocol::PlayerId;
use b3313_protocol::mods::{Field, In, Key, ModId, ModMessage, Out, Table, Value, ins_that_fit};
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

/// The most bytes a mod's tables hold, as `entry_size` counts them: far more than a mod for
/// sm64coopdx keeps, and little enough that a session's sixty-four mods stay small.
pub const TABLE_BYTES_MOST: usize = 128 * 1024;
/// The most bytes of messages waiting for one game. A game this far behind joins the mod again
/// and is sent its tables whole, as a joiner is; the messages are lost to it alone.
pub const WAITING_BYTES_MOST: usize = 32 * 1024;
/// The most bytes of one game's messages waiting for another. Past it, the sender's messages
/// wait in its lane until that game has applied more: the flow control that keeps one game
/// sending at its allowance from putting another, halted a moment as by a level loading, far
/// enough behind to join again and lose them; several sending at once still may.
const WAITING_FROM_ONE_MOST: usize = WAITING_BYTES_MOST / 4;
/// The most `ModIn`s sent a game for one mod and not yet answered by its `ModApplied`.
const IN_FLIGHT_MOST: usize = 16;
/// How long the server waits for a game to say it has applied more before it sends again from
/// what the game last said: a lost datagram is resent after this.
const RESEND_AFTER: Duration = Duration::from_millis(300);
/// What an entry costs beyond its keys and value.
const ENTRY_OVERHEAD: usize = 16;
/// How long a game may have news of the mod waiting and apply none of it before it joins the
/// mod anew: a game that never says where it is would otherwise keep every nil for good.
pub const STUCK_AFTER: Duration = Duration::from_secs(10);
/// How long the authority has, once another game is in, to give the global table it was asked
/// for before the server gives an empty one, so that no game can keep everyone's global
/// writes refused.
pub(super) const SEED_WITHIN: Duration = Duration::from_secs(5);
/// What a game's messages may cost the others, in bytes each receiver is queued, a second and
/// at once: past it, its messages wait in its lane, where its mod is refused more.
const MESSAGE_BYTES_PER_SECOND: f64 = 32.0 * 1024.0;

/// A field's newest value and the number it was given.
#[derive(Debug)]
struct Entry {
    number: u32,
    value: Value,
}

/// A game in the mod.
#[derive(Debug)]
struct Member {
    round: u8,
    /// The number of its `Joined`, which also orders who is longest in.
    joined: u32,
    /// How far it said it has applied the mod.
    applied: u32,
    /// How far it has been sent.
    sent: u32,
    /// Whether it was sent anything in this round.
    told_any: bool,
    /// The `to` of each `ModIn` sent past `applied`.
    in_flight: Vec<u32>,
    /// When `applied` last moved on, or the first of `in_flight` went.
    waiting_since: Instant,
    /// When `applied` last moved on, or the game last had nothing to apply, as `stuck` sees
    /// each tick: since when news has waited for it unapplied, at most.
    progressed: Instant,
    /// What its messages may still cost the others.
    allowance: Bucket,
    /// The last item of its lane taken.
    taken: u32,
    /// The number of the `Seed` it is asked for, until it gives it.
    seed_asked: Option<u32>,
    /// Messages for it, by number, sender and payload.
    waiting: VecDeque<(u32, PlayerId, Vec<u8>)>,
    waiting_bytes: usize,
    /// The bytes of `waiting` from each sender.
    waiting_from: BTreeMap<PlayerId, usize>,
}

impl Member {
    /// Spends `cost` of the allowance, if that much is left after what accrued since it was
    /// last reckoned.
    fn spend(&mut self, cost: usize, now: Instant) -> bool {
        // A message costs far less than `u32::MAX` bytes; one that did would never be let by.
        let cost = f64::from(u32::try_from(cost).unwrap_or(u32::MAX));
        let rate = MESSAGE_BYTES_PER_SECOND;
        self.allowance.take(cost, rate, rate, now)
    }
}

/// What came of taking items of a game's lane.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Taken {
    /// The last item taken.
    pub out: u32,
    /// The mod's number after it.
    pub at: u32,
    /// Games that fell too far behind on their messages, to join anew.
    pub behind: Vec<PlayerId>,
}

#[derive(Debug)]
pub struct SharedMod {
    pub id: ModId,
    /// The number given last.
    counter: u32,
    fields: BTreeMap<(Table, Vec<Key>), Entry>,
    bytes: usize,
    members: BTreeMap<PlayerId, Member>,
    /// Who left, by the number of their `Left`, until every game has applied past it.
    departed: Vec<(u32, PlayerId)>,
    /// The game that is the mod's authority, and the number it was named at.
    authority: Option<(PlayerId, u32)>,
    /// Whether the global table was given by an authority's seed.
    seeded: bool,
    /// When the authority was first seen not to have given the seed it was asked for.
    seed_awaited: Option<Instant>,
}

impl SharedMod {
    pub const fn new(id: ModId) -> Self {
        Self {
            id,
            counter: 0,
            fields: BTreeMap::new(),
            bytes: 0,
            members: BTreeMap::new(),
            departed: Vec::new(),
            authority: None,
            seeded: false,
            seed_awaited: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    /// The players whose games are in the mod.
    pub fn players(&self) -> Vec<PlayerId> {
        self.members.keys().copied().collect()
    }

    /// The tables as a game holds them: each field and table there is, by its table and path,
    /// with no nils.
    #[cfg(test)]
    pub fn view(&self) -> BTreeMap<(Table, Vec<Key>), Value> {
        self.fields
            .iter()
            .filter(|(_, entry)| entry.value != Value::Nil)
            .map(|(key, entry)| (key.clone(), entry.value.clone()))
            .collect()
    }

    /// How many fields are kept, nils among them.
    #[cfg(test)]
    pub fn kept(&self) -> usize {
        self.fields.len()
    }

    /// The bytes the tables are taken to hold, and those their fields add up to.
    #[cfg(test)]
    pub fn bytes_held(&self) -> (usize, usize) {
        let sizes = (self.fields.iter()).map(|((_, path), entry)| entry_size(path, &entry.value));
        (self.bytes, sizes.sum())
    }

    /// The round of `player`'s game in the mod, if it is in.
    pub fn round_of(&self, player: PlayerId) -> Option<u8> {
        self.members.get(&player).map(|member| member.round)
    }

    fn next(&mut self) -> u32 {
        self.counter = self.counter.saturating_add(1);
        self.counter
    }

    /// Takes `player`'s game in, in `round`. The first is the authority and asked for a seed.
    pub fn join(&mut self, player: PlayerId, round: u8, now: Instant) {
        let joined = self.next();
        self.members.insert(
            player,
            Member {
                round,
                joined,
                applied: 0,
                sent: 0,
                told_any: false,
                in_flight: Vec::new(),
                waiting_since: now,
                progressed: now,
                allowance: Bucket::full(MESSAGE_BYTES_PER_SECOND, now),
                taken: 0,
                seed_asked: None,
                waiting: VecDeque::new(),
                waiting_bytes: 0,
                waiting_from: BTreeMap::new(),
            },
        );
        if self.authority.is_none() {
            self.name_authority();
        }
    }

    /// Takes `player`'s game out, with their table. The authority passes on, to the game
    /// longest in.
    pub fn leave(&mut self, player: PlayerId) {
        if self.members.remove(&player).is_none() {
            return;
        }
        let left = self.next();
        self.departed.push((left, player));
        self.remove_under(Table::Player(player), &[]);
        if self
            .authority
            .is_some_and(|(authority, _)| authority == player)
        {
            self.authority = None;
            self.name_authority();
        }
    }

    /// Names the game longest in the authority, and asks it for the global table if none was
    /// given.
    fn name_authority(&mut self) {
        let longest_in = self
            .members
            .iter()
            .min_by_key(|(_, member)| member.joined)
            .map(|(&player, _)| player);
        let Some(player) = longest_in else {
            return;
        };
        let named = self.next();
        self.authority = Some((player, named));
        self.seed_awaited = None;
        if !self.seeded {
            let asked = self.next();
            if let Some(member) = self.members.get_mut(&player) {
                member.seed_asked = Some(asked);
            }
        }
    }

    /// Gives the global table empty if the authority was asked for it and gave none within
    /// `SEED_WITHIN` of another game being in: one game cannot keep everyone's global writes
    /// refused. Its seed, if it comes later, is refused as any after the first is.
    pub fn see_to_seed(&mut self, now: Instant) {
        let Some((authority, _)) = self
            .authority
            .filter(|_| !self.seeded && self.members.len() >= 2)
        else {
            self.seed_awaited = None;
            return;
        };
        let since = *self.seed_awaited.get_or_insert(now);
        if now.saturating_duration_since(since) < SEED_WITHIN {
            return;
        }
        if let Some(member) = self.members.get_mut(&authority) {
            member.seed_asked = None;
        }
        self.give_global();
    }

    /// The global table is given, empty until written: games may write it from now on.
    fn give_global(&mut self) {
        self.set(Table::Global, Vec::new(), Value::Table);
        self.seeded = true;
        self.seed_awaited = None;
    }

    fn is_authority(&self, player: PlayerId) -> bool {
        self.authority
            .is_some_and(|(authority, _)| authority == player)
    }

    /// Takes the items of `player`'s lane in `round` that follow the last taken, in order, and
    /// says how far it took them; none if the game is not in that round. A message past the
    /// game's allowance is not taken, nor anything after it, until the allowance has grown.
    pub fn take(
        &mut self,
        player: PlayerId,
        round: u8,
        items: Vec<(u32, Out)>,
        strict: bool,
        now: Instant,
    ) -> Option<Taken> {
        let member = self.members.get(&player)?;
        if member.round != round {
            return None;
        }
        let mut taken = member.taken;
        let mut behind = Vec::new();
        for (id, item) in items {
            if id <= taken {
                continue;
            }
            if Some(id) != taken.checked_add(1) {
                break;
            }
            if let Out::Message { to, payload } = &item {
                let each = payload.len() + ENTRY_OVERHEAD;
                let receivers = self.receivers(player, *to);
                if !self.has_room_from(player, &receivers, each) {
                    break;
                }
                let cost = each.saturating_mul(receivers.len());
                let afforded = self
                    .members
                    .get_mut(&player)
                    .is_some_and(|member| member.spend(cost, now));
                if !afforded {
                    break;
                }
            }
            taken = id;
            match item {
                Out::Seed { table, fields } => self.seed(player, table, fields),
                Out::Writes(fields) => {
                    for field in fields {
                        if self.may_write(player, &field, strict) {
                            self.write(field);
                        }
                    }
                }
                Out::Message { to, payload } => {
                    behind.extend(self.message(player, to, &payload));
                }
            }
        }
        if let Some(member) = self.members.get_mut(&player) {
            member.taken = taken;
        }
        behind.sort_unstable();
        behind.dedup();
        Some(Taken {
            out: taken,
            at: self.counter,
            behind,
        })
    }

    /// A table whole from `player`'s game: its own player's, which it gives as it joins, or the
    /// global table, which only the authority asked for it gives, in place of what that held.
    /// Its player's table holds only what other games wrote into it since it joined, and that
    /// stands: a seed's field is written only where nothing lies at or under it, as a mod sets
    /// a newcomer's fields when it connects.
    fn seed(&mut self, player: PlayerId, table: Table, fields: Vec<Field>) {
        let given = match table {
            Table::Player(owner) => owner == player,
            Table::Global => {
                let asked = self
                    .members
                    .get(&player)
                    .is_some_and(|member| member.seed_asked.is_some());
                asked && self.is_authority(player) && !self.seeded
            }
        };
        if !given {
            return;
        }
        if table == Table::Global {
            self.give_global();
            if let Some(member) = self.members.get_mut(&player) {
                member.seed_asked = None;
            }
        }
        for field in fields {
            let others_wrote = table != Table::Global && self.holds_under(table, &field.path);
            if field.table == table && !field.path.is_empty() && !others_wrote {
                self.write(field);
            }
        }
    }

    /// Whether anything lies at `path` of `table`, or under it, a nil among it.
    fn holds_under(&self, table: Table, path: &[Key]) -> bool {
        self.under(table, path).next().is_some()
    }

    /// The entries at `path` of `table` and under it: those whose path begins with it, which
    /// follow it in the fields' order.
    fn under<'a>(
        &'a self,
        table: Table,
        path: &'a [Key],
    ) -> impl Iterator<Item = (&'a (Table, Vec<Key>), &'a Entry)> {
        self.fields
            .range((table, path.to_vec())..)
            .take_while(move |((other, keys), _)| *other == table && keys.starts_with(path))
    }

    /// Whether `player`'s game may write `field`: a field, not a table itself, of the global
    /// table once it was given, or of a player's in the mod; under `strict`, only of its own
    /// player's, and of the global table if it is the authority.
    fn may_write(&self, player: PlayerId, field: &Field, strict: bool) -> bool {
        if field.path.is_empty() {
            return false;
        }
        match field.table {
            Table::Global => self.seeded && (!strict || self.is_authority(player)),
            Table::Player(owner) => {
                self.members.contains_key(&owner) && (!strict || owner == player)
            }
        }
    }

    /// Writes a field whose table lies where its path says, if the tables have room.
    fn write(&mut self, field: Field) {
        let Some((_, parent)) = field.path.split_last() else {
            return;
        };
        let parent_is_table = parent.is_empty()
            || self
                .fields
                .get(&(field.table, parent.to_vec()))
                .is_some_and(|entry| entry.value == Value::Table);
        // A nil takes the place of what it removes, whose room it has: one that removes nothing
        // changes nothing, and would only be kept. Any other write is charged what it adds less
        // what it replaces, as the recompiled game charges it before sending, so a value replaced
        // by one no larger always fits.
        let room = if field.value == Value::Nil {
            self.under(field.table, &field.path)
                .any(|(_, entry)| entry.value != Value::Nil)
        } else {
            let replaced: usize = self
                .under(field.table, &field.path)
                .map(|((_, path), entry)| entry_size(path, &entry.value))
                .sum();
            (self.bytes + entry_size(&field.path, &field.value)).saturating_sub(replaced)
                <= TABLE_BYTES_MOST
        };
        if parent_is_table && room {
            self.set(field.table, field.path, field.value);
        }
    }

    /// Sets a field, or with no path a table itself, in place of all that was under it.
    fn set(&mut self, table: Table, path: Vec<Key>, value: Value) {
        self.remove_under(table, &path);
        let number = self.next();
        self.bytes += entry_size(&path, &value);
        self.fields.insert((table, path), Entry { number, value });
    }

    /// Removes the field at `path` and every field under it.
    fn remove_under(&mut self, table: Table, path: &[Key]) {
        let under: Vec<_> = self
            .under(table, path)
            .map(|(key, _)| key.clone())
            .collect();
        for key in under {
            if let Some(entry) = self.fields.remove(&key) {
                self.bytes = self.bytes.saturating_sub(entry_size(&key.1, &entry.value));
            }
        }
    }

    /// Whether each of `receivers` has room for `each` more bytes of `from`'s messages.
    fn has_room_from(&self, from: PlayerId, receivers: &[PlayerId], each: usize) -> bool {
        receivers.iter().all(|player| {
            self.members.get(player).is_none_or(|member| {
                let waiting = member.waiting_from.get(&from).copied().unwrap_or(0);
                waiting + each <= WAITING_FROM_ONE_MOST
            })
        })
    }

    /// Sends a message to every other game in the mod, or to `to`'s, and returns the games
    /// it put too far behind. One nobody is to have takes no number, which would send every
    /// game news of nothing.
    fn message(&mut self, from: PlayerId, to: Option<PlayerId>, payload: &[u8]) -> Vec<PlayerId> {
        let receivers = self.receivers(from, to);
        if receivers.is_empty() {
            return Vec::new();
        }
        let number = self.next();
        let cost = payload.len() + ENTRY_OVERHEAD;
        let mut behind = Vec::new();
        for player in receivers {
            let Some(member) = self.members.get_mut(&player) else {
                continue;
            };
            member.waiting.push_back((number, from, payload.to_vec()));
            member.waiting_bytes += cost;
            *member.waiting_from.entry(from).or_insert(0) += cost;
            if member.waiting_bytes > WAITING_BYTES_MOST {
                behind.push(player);
            }
        }
        behind
    }

    /// The games a message from `from`'s goes to: every other game in the mod, or `to`'s.
    fn receivers(&self, from: PlayerId, to: Option<PlayerId>) -> Vec<PlayerId> {
        self.members
            .keys()
            .copied()
            .filter(|&player| player != from && to.is_none_or(|to| to == player))
            .collect()
    }

    /// The games a message of `size` bytes sent once by `from`'s game goes to; none if it is
    /// not in the mod, or the message is past its allowance, which it is charged as a reliable
    /// message is.
    pub fn cast_to(
        &mut self,
        from: PlayerId,
        to: Option<PlayerId>,
        size: usize,
        now: Instant,
    ) -> Vec<PlayerId> {
        let receivers = self.receivers(from, to);
        let cost = (size + ENTRY_OVERHEAD).saturating_mul(receivers.len());
        let Some(member) = self.members.get_mut(&from) else {
            return Vec::new();
        };
        if member.spend(cost, now) {
            receivers
        } else {
            Vec::new()
        }
    }

    /// `player`'s game in `round` has applied the mod as far as `applied`.
    pub fn applied(&mut self, player: PlayerId, round: u8, applied: u32, now: Instant) {
        let counter = self.counter;
        let Some(member) = self.members.get_mut(&player) else {
            return;
        };
        if member.round != round || applied <= member.applied || applied > counter {
            return;
        }
        member.applied = applied;
        member.sent = member.sent.max(applied);
        member.in_flight.retain(|&to| to > applied);
        member.waiting_since = now;
        member.progressed = now;
        while member
            .waiting
            .front()
            .is_some_and(|&(number, _, _)| number <= applied)
        {
            if let Some((_, from, payload)) = member.waiting.pop_front() {
                let cost = payload.len() + ENTRY_OVERHEAD;
                member.waiting_bytes = member.waiting_bytes.saturating_sub(cost);
                if let Some(bytes) = member.waiting_from.get_mut(&from) {
                    *bytes = bytes.saturating_sub(cost);
                    if *bytes == 0 {
                        member.waiting_from.remove(&from);
                    }
                }
            }
        }
    }

    /// What `player`'s game is sent now, at most `most` messages: what changed past where it
    /// was sent, as many as fit and its window allows, or from where it applied to if what was
    /// sent seems lost.
    pub fn sends_for(
        &mut self,
        player: PlayerId,
        number: u8,
        most: usize,
        now: Instant,
    ) -> Vec<ModMessage> {
        let counter = self.counter;
        let Some(member) = self.members.get_mut(&player) else {
            return Vec::new();
        };
        if member.sent > member.applied
            && now.saturating_duration_since(member.waiting_since) > RESEND_AFTER
        {
            member.sent = member.applied;
            member.in_flight.clear();
            member.waiting_since = now;
        }
        if most == 0 || member.sent >= counter || member.in_flight.len() >= IN_FLIGHT_MOST {
            return Vec::new();
        }
        let (round, from) = (member.round, member.sent);
        let mut items = self.items_after(player, from);
        let mut sends = Vec::new();
        let mut start = from;
        while sends.len() < most && start < counter {
            let fitting = ins_that_fit(&items);
            let rest = items.split_off(fitting);
            let to = if rest.is_empty() {
                counter
            } else {
                items.last().map_or(counter, |&(id, _)| id)
            };
            sends.push(ModMessage::ModIn {
                number,
                round,
                from: start,
                to,
                items,
            });
            items = rest;
            start = to;
        }
        if let Some(member) = self.members.get_mut(&player) {
            if member.in_flight.is_empty() {
                member.waiting_since = now;
            }
            member.told_any |= !sends.is_empty();
            member.sent = start;
            member
                .in_flight
                .extend(sends.iter().filter_map(|send| match send {
                    ModMessage::ModIn { to, .. } => Some(*to),
                    _ => None,
                }));
        }
        sends
    }

    /// Every item `player`'s game is told past number `from`, in order.
    fn items_after(&self, player: PlayerId, from: u32) -> Vec<(u32, In)> {
        let mut items: Vec<(u32, In)> = self
            .fields
            .iter()
            .filter(|(_, entry)| entry.number > from)
            .map(|((table, path), entry)| {
                let field = Field {
                    table: *table,
                    path: path.clone(),
                    value: entry.value.clone(),
                };
                (entry.number, In::Field(field))
            })
            .collect();
        for (&other, member) in &self.members {
            if member.joined > from {
                items.push((member.joined, In::Joined(other)));
            }
        }
        for &(left, other) in &self.departed {
            if left > from {
                items.push((left, In::Left(other)));
            }
        }
        if let Some((authority, named)) = self.authority
            && named > from
        {
            items.push((named, In::Authority(authority)));
        }
        if let Some(member) = self.members.get(&player) {
            if let Some(asked) = member.seed_asked
                && asked > from
            {
                items.push((asked, In::Seed));
            }
            for (number, sender, payload) in &member.waiting {
                if *number > from {
                    let message = In::Message {
                        from: *sender,
                        payload: payload.clone(),
                    };
                    items.push((*number, message));
                }
            }
        }
        items.sort_by_key(|&(number, _)| number);
        items
    }

    /// Forgets the nils and departures no game needs: those numbered before where a game has
    /// applied to. A game starts each round empty, and is only ever told the newest of each
    /// field, so it needs none numbered before its round began, and none at all before it was
    /// told anything.
    pub fn prune(&mut self) {
        let least = self
            .members
            .values()
            .filter(|member| member.told_any)
            .map(|member| member.applied.max(member.joined))
            .min()
            .unwrap_or(self.counter);
        let mut forgotten = 0;
        self.fields.retain(|(_, path), entry| {
            let is_kept = entry.value != Value::Nil || entry.number > least;
            if !is_kept {
                forgotten += entry_size(path, &entry.value);
            }
            is_kept
        });
        self.bytes = self.bytes.saturating_sub(forgotten);
        self.departed.retain(|&(left, _)| left > least);
    }

    /// The games that had news of the mod waiting and applied none of it for `STUCK_AFTER`,
    /// as one that never says where it is: each is to join anew, so that it holds up nothing.
    /// Called each tick, it notes the games with nothing waiting, whose wait begins only with
    /// the next news: a mod long quiet has no game stuck at its next change.
    pub fn stuck(&mut self, now: Instant) -> Vec<PlayerId> {
        let counter = self.counter;
        let mut stuck = Vec::new();
        for (&player, member) in &mut self.members {
            if member.applied >= counter {
                member.progressed = now;
            } else if now.saturating_duration_since(member.progressed) >= STUCK_AFTER {
                stuck.push(player);
            }
        }
        stuck
    }
}

/// What a field costs the mod's room: its keys, its value and `ENTRY_OVERHEAD`.
fn entry_size(path: &[Key], value: &Value) -> usize {
    let keys: usize = path
        .iter()
        .map(|key| match key {
            Key::Integer(_) => 8,
            Key::Text(text) => text.len(),
        })
        .sum();
    let value = match value {
        Value::Text(text) => text.len(),
        _ => 8,
    };
    keys + value + ENTRY_OVERHEAD
}
