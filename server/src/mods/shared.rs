//! One mod as a session shares it: its tables, the games in it and the one order of what
//! happens to them, which every game is told from where it has applied to.
//!
//! Each change takes the mod's next number. A field keeps only its newest value, with that
//! value's number, so a game behind is told each field once, and a joiner, at 0, the tables
//! whole. A field set to nil is kept as nil until every game has applied past it, and a field
//! written replaces whatever was under it, here as in each game.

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
/// The most `ModIn`s sent a game for one mod and not yet answered by its `ModApplied`.
const IN_FLIGHT_MOST: usize = 16;
/// The most `ModIn`s sent a game for one mod in a tick.
const SENT_PER_TICK: usize = 4;
/// How long the server waits for a game to say it has applied more before it sends again from
/// what the game last said: a lost datagram is resent after this.
const RESEND_AFTER: Duration = Duration::from_millis(300);
/// What an entry costs beyond its keys and value.
const ENTRY_OVERHEAD: usize = 16;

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
    /// The `to` of each `ModIn` sent past `applied`.
    in_flight: Vec<u32>,
    /// When `applied` last moved on, or the first of `in_flight` went.
    waiting_since: Instant,
    /// The last item of its lane taken.
    taken: u32,
    /// The number of the `Seed` it is asked for, until it gives it.
    seed_asked: Option<u32>,
    /// Messages for it, by number, sender and payload.
    waiting: VecDeque<(u32, PlayerId, Vec<u8>)>,
    waiting_bytes: usize,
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
                in_flight: Vec::new(),
                waiting_since: now,
                taken: 0,
                seed_asked: None,
                waiting: VecDeque::new(),
                waiting_bytes: 0,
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

    fn name_authority(&mut self) {
        let Some(player) = self
            .members
            .iter()
            .min_by_key(|(_, member)| member.joined)
            .map(|(&player, _)| player)
        else {
            return;
        };
        let named = self.next();
        self.authority = Some((player, named));
        if !self.seeded {
            let asked = self.next();
            if let Some(member) = self.members.get_mut(&player) {
                member.seed_asked = Some(asked);
            }
        }
    }

    fn is_authority(&self, player: PlayerId) -> bool {
        self.authority
            .is_some_and(|(authority, _)| authority == player)
    }

    /// Takes the items of `player`'s lane in `round` that follow the last taken, in order, and
    /// says how far it took them; none if the game is not in that round.
    pub fn take(
        &mut self,
        player: PlayerId,
        round: u8,
        items: Vec<(u32, Out)>,
        strict: bool,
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

    /// A table whole from `player`'s game, in place of what it held: its own player's, which it
    /// gives as it joins, or the global table, which only the authority asked for it gives.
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
        self.set(table, Vec::new(), Value::Table);
        if table == Table::Global {
            self.seeded = true;
            if let Some(member) = self.members.get_mut(&player) {
                member.seed_asked = None;
            }
        }
        for field in fields {
            if field.table == table && !field.path.is_empty() {
                self.write(field);
            }
        }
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
        let size = entry_size(&field.path, &field.value);
        let room = field.value == Value::Nil || self.bytes + size <= TABLE_BYTES_MOST;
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
            .fields
            .range((table, path.to_vec())..)
            .take_while(|((other, keys), _)| *other == table && keys.starts_with(path))
            .map(|(key, _)| key.clone())
            .collect();
        for key in under {
            if let Some(entry) = self.fields.remove(&key) {
                self.bytes = self.bytes.saturating_sub(entry_size(&key.1, &entry.value));
            }
        }
    }

    /// Sends a message to every other game in the mod, or to `to`'s, and returns the games
    /// it put too far behind.
    fn message(&mut self, from: PlayerId, to: Option<PlayerId>, payload: &[u8]) -> Vec<PlayerId> {
        let number = self.next();
        let cost = payload.len() + ENTRY_OVERHEAD;
        let mut behind = Vec::new();
        for (&player, member) in &mut self.members {
            if player == from || to.is_some_and(|to| to != player) {
                continue;
            }
            member.waiting.push_back((number, from, payload.to_vec()));
            member.waiting_bytes += cost;
            if member.waiting_bytes > WAITING_BYTES_MOST {
                behind.push(player);
            }
        }
        behind
    }

    /// The games a message sent once goes to: every other game in the mod, or `to`'s.
    pub fn cast_to(&self, from: PlayerId, to: Option<PlayerId>) -> Vec<PlayerId> {
        if !self.members.contains_key(&from) {
            return Vec::new();
        }
        self.members
            .keys()
            .copied()
            .filter(|&player| player != from && to.is_none_or(|to| to == player))
            .collect()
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
        while member
            .waiting
            .front()
            .is_some_and(|&(number, _, _)| number <= applied)
        {
            if let Some((_, _, payload)) = member.waiting.pop_front() {
                member.waiting_bytes = member
                    .waiting_bytes
                    .saturating_sub(payload.len() + ENTRY_OVERHEAD);
            }
        }
    }

    /// What `player`'s game is sent now: what changed past where it was sent, in as many
    /// messages as fit and its window allows, or from where it applied to if what was sent
    /// seems lost.
    pub fn sends_for(&mut self, player: PlayerId, number: u8, now: Instant) -> Vec<ModMessage> {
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
        if member.sent >= counter || member.in_flight.len() >= IN_FLIGHT_MOST {
            return Vec::new();
        }
        let (round, from) = (member.round, member.sent);
        let mut items = self.items_after(player, from);
        let mut sends = Vec::new();
        let mut start = from;
        while sends.len() < SENT_PER_TICK && start < counter {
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

    /// Forgets the nils and departures every game has applied past.
    pub fn prune(&mut self) {
        let Some(least) = self.members.values().map(|member| member.applied).min() else {
            return;
        };
        self.fields
            .retain(|_, entry| entry.value != Value::Nil || entry.number > least);
        self.departed.retain(|&(left, _)| left > least);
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
