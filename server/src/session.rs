//! The session's rules: who is in it, what each player's game last said, and what goes to
//! whom on every tick. It does no I/O, so tests drive it directly.
//!
//! This file holds the session itself, what it is asked of from outside and its tick; the
//! rest is in its child modules, by what it is about:
//! - `player`: a player as the session keeps them, and the allowances an address shares;
//! - `inbound`: what a player's bridge sends, taken in;
//! - `outbound`: what goes to each player on a tick, and the reports;
//! - `membership`: joining, saying who one is, coming back, and leaving;
//! - `chat`: what players type, the chat's commands, roles and the server owner's lines;
//! - `games`: the games a session plays, and its timer;
//! - `mods`: the recompiled game's mods, shared between the games that run them.

mod chat;
mod games;
mod inbound;
mod membership;
mod mods;
mod outbound;
mod player;

use crate::coins::CollectedCoins;
use crate::game_settings::SessionSettings;
use crate::mode::SessionMode;
use crate::objects::Objects;
use crate::people::People;
use crate::progress::SessionProgress;
use crate::rules::SessionRules;
use crate::stars::StarRecord;
use crate::timer::SessionTimer;
use crate::where_am_i::Arrivals;
use crate::{Command, Config, Event, Listed, Status, TickReport};
use player::{Allowances, Player};

use b3313_protocol::metrics::LinkReport;
use b3313_protocol::secure::Token;
use b3313_protocol::{
    GameSettings, Name, Outfit, PLAYER_STATE_SIZE, Packet, PlayerId, PlayerState, Progress, Role,
    Rules, SESSION_SIZE, Whereabouts, WorldInputs,
};
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

/// Real time, not game ticks: the game's rate varies.
pub use b3313_protocol::TICK_INTERVAL;
/// A player whose last state is older than this has a game that is not running its objects,
/// and is given none to run. A second: thirty states' worth, so no loss on the way looks
/// like a pause.
const RUNNING_WITHIN: Duration = Duration::from_secs(1);
/// Players in another level or area than the receiver get an update every this many ticks, once
/// a second: enough to know where they are. A game hides them, so it uses only their place, and
/// one who comes into the receiver's area is sent every tick from then on. At three a second
/// these were half of what a player alone in an area received.
pub const FAR_UPDATE_TICKS: u32 = 30;
/// The world and the session's progress go to a player again every this many ticks, once a
/// second, so a lost packet costs little: `SETTLING_RESENDS` times, and then every
/// `QUIET_RESEND_TICKS`.
pub const WORLD_RESEND_TICKS: u32 = 30;
/// How many times something new to a player is sent again a second apart. One of the six sends
/// arrives unless the connection is all but gone.
pub const SETTLING_RESENDS: u8 = 5;
/// How often a player is sent again what it has had `SETTLING_RESENDS` times and has not changed:
/// every five seconds, which also puts it back in a game that was reset.
pub const QUIET_RESEND_TICKS: u32 = 5 * WORLD_RESEND_TICKS;
/// Object news goes to a player when there is some, and otherwise every this many ticks, so a lost
/// packet about who runs what is made good within a third of a second; `Objects::updates_for`
/// takes fewer of these once who runs what has stayed the same for a while.
pub const OBJECT_REFRESH_TICKS: u32 = 10;
/// How near an object a player must be for their Mario's touch on it to make it theirs, in world
/// units. A copy trails its owner by up to a round trip, so this is looser than
/// `max_hit_distance`.
pub const INTERACTION_REACH: f32 = 1000.0;

/// How many addresses' allowances are kept, with their players or after they leave.
const ALLOWANCES_KEPT: usize = 64;
/// A ping goes to each player it is for in this many ticks running, so that a lost packet
/// does not lose it; their bridges mark it once, by its id.
const PING_SENDS: u8 = 3;
/// What a player is sent of another whose place a game keeps from them (`Game::shows`): a
/// state with no Mario, in no level, which the receiver's game shows as nobody there.
const NOWHERE: PlayerState = [0; PLAYER_STATE_SIZE];

/// What a bridge says of its player in an `Introduce`.
struct Introduced<'a> {
    name: Option<&'a Name>,
    outfit: Option<Outfit>,
    host_password: &'a str,
    /// The token of the player it says it is, joining again.
    returning: Option<Token>,
}

/// What a line in the chat from the server's owner is marked as, typed at the console or in
/// the panel. Not "Host": that is the player in the session who holds the host's role, who
/// may be someone else, or nobody.
pub const SERVER_NAME: &str = "Server";

#[derive(Debug, Default)]
pub struct Session {
    players: [Option<Player>; SESSION_SIZE],
    joins: u64,
    /// Kept once set, even when the world owner leaves, until a player of another version of
    /// the game joins a session everyone has left (`admit`).
    world: Option<Box<WorldInputs>>,
    /// The version of B3313 the world and the progress are of: the last a player came with.
    kept_for_game: Option<u8>,
    tick: u32,
    events: Vec<Event>,
    ticks: TickReport,
    ticks_since: Option<Instant>,
    /// The latest tick report, for `status` between reports.
    last_ticks: Option<TickReport>,
    config: Config,
    objects: Objects,
    /// The named coins collected where players are, for games that come there later.
    collected: CollectedCoins,
    progress: SessionProgress,
    /// The progress and coin allowances of each address players play from, shared by all of
    /// them and kept after they leave, the one used last last: leaving and joining again, or
    /// joining twice, is no way to full ones, and what is shared can never be taken back. By
    /// who holds the address (`holder_of`), or another address of one machine's IPv6 network
    /// would be fresh ones.
    allowances: Vec<(IpAddr, Allowances)>,
    people: People,
    /// Removals the host or a moderator asked for in the chat, for `serve` to carry out: it
    /// holds the socket and the bans. A removal is with the place in the order of joining
    /// of the player it is of, as a number is another player's once its own has left, and
    /// with who asked for it, to be told if it comes to nothing.
    orders: Vec<(Command, Option<(u64, PlayerId)>)>,
    /// What the session allows its players, which each one's bridge is sent.
    rules: SessionRules,
    /// How the game plays in the session, which each bridge that can take it is sent.
    game_settings: SessionSettings,
    /// The pings made in the session, which number the next.
    pings_made: u16,
    /// The game the session plays, if any, which each player's bridge is sent.
    mode: SessionMode,
    /// The versions of the game played and of the roster as the last tick's `follow_mode` left
    /// them: what each player wears follows from those alone, so a tick that finds them the same
    /// has nothing to dress anew.
    mode_followed: Option<(u64, u64)>,
    /// The stars of its game the server knows of, which a race may be for.
    stars: StarRecord,
    /// The places its players' bridges said a warp took them to, waiting for their own states
    /// to have them there: then the star record keeps them, for "Where am I?"'s rounds.
    arrivals: Arrivals,
    /// The session's timer and each player's stars since it was reset.
    timer: SessionTimer,
    /// The mods its players' games run, and what they share.
    mods: crate::mods::Mods,
}

impl Session {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether anyone is in the session.
    #[must_use]
    pub fn has_players(&self) -> bool {
        self.players.iter().any(Option::is_some)
    }

    /// Whether the player at `address` is in the session.
    #[must_use]
    pub fn is_player(&self, address: SocketAddr) -> bool {
        self.find(address).is_some()
    }

    /// Counts packets the gate dropped by its rate limits, for the tick report.
    pub fn record_rate_limited(&mut self, count: u64) {
        self.ticks.rate_limited += count;
    }

    #[must_use]
    pub fn with_config(config: Config) -> Self {
        Self {
            rules: SessionRules::new(config.rules),
            game_settings: SessionSettings::new(config.game_settings),
            config,
            ..Self::default()
        }
    }

    /// A session that begins with `progress`, which the players of an earlier one got: a
    /// server's kept save.
    #[must_use]
    pub fn with_progress(config: Config, progress: Progress) -> Self {
        Self {
            progress: SessionProgress::kept(progress),
            ..Self::with_config(config)
        }
    }

    /// This session, knowing the stars of `stars`: those an earlier session's players found,
    /// kept by the server.
    #[must_use]
    pub fn knowing_stars(self, stars: StarRecord) -> Self {
        Self { stars, ..self }
    }

    /// The stars the session knows of, which its players' bridges reported.
    #[must_use]
    pub const fn stars(&self) -> &StarRecord {
        &self.stars
    }

    /// Takes the stars the session knows of, for a session of the same game begun later.
    pub fn take_stars(&mut self) -> StarRecord {
        std::mem::take(&mut self.stars)
    }

    /// Forgets the stars and places the session knows of, as the server's owner asked, and
    /// says whether there were any. Their file, if kept, is written empty at the next save.
    pub fn forget_stars(&mut self) -> bool {
        self.stars.clear()
    }

    /// What the session allows its players now: as chosen, less what a game holds off while
    /// it runs.
    #[must_use]
    pub fn rules(&self) -> Rules {
        self.rules.get()
    }

    /// How the game plays in the session now.
    #[must_use]
    pub const fn game_settings(&self) -> GameSettings {
        self.game_settings.get()
    }

    /// Who did something, as the chat says it: a player by name, or the server's owner.
    fn who(&self, by: Option<PlayerId>) -> String {
        by.map_or_else(
            || "The server's owner".to_owned(),
            |player| self.people.name_of(player),
        )
    }

    /// What the session's players got so far, and a number that is another whenever that
    /// grows, for whoever keeps it in a file.
    #[must_use]
    pub const fn progress(&self) -> (&Progress, u64) {
        (self.progress.progress(), self.progress.version())
    }

    /// Returns what happened since the last call.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    fn find(&self, address: SocketAddr) -> Option<usize> {
        self.players.iter().position(|slot| {
            slot.as_ref()
                .is_some_and(|player| player.address == address)
        })
    }

    fn id(index: usize) -> Option<PlayerId> {
        PlayerId::new(u8::try_from(index).ok()?)
    }

    /// The world owner: the longest-present player, whose world the session adopts. Not the
    /// server's owner, who runs it from outside the session.
    fn owner(&self) -> Option<usize> {
        self.players
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| Some((index, slot.as_ref()?.joined)))
            .min_by_key(|&(_, joined)| joined)
            .map(|(index, _)| index)
    }

    /// The version of B3313 the session plays: that of the players in it now, the first of
    /// them whose game is known. With nobody in it whose game is known it plays none yet, so
    /// a session everyone has left takes whichever game comes next.
    fn game(&self) -> Option<u8> {
        let mut games = self.players.iter().flatten().map(|player| player.game);
        games.find(|&game| game != 0)
    }

    /// Everyone listed, with their roles and names.
    #[must_use]
    pub fn roster(&self) -> Vec<b3313_protocol::RosterEntry> {
        self.people.roster()
    }

    /// Everyone in the session as `list` shows them, at `now`.
    #[must_use]
    pub fn listing(&self, now: Instant) -> Vec<Listed> {
        (0..self.players.len())
            .filter_map(|index| {
                let player = self.players.get(index)?.as_ref()?;
                let id = Self::id(index)?;
                Some(Listed {
                    player: id,
                    address: player.address,
                    name: self.people.name_of(id),
                    role: self.people.role_of(id),
                    connected: now.saturating_duration_since(player.joined_at),
                    link: player.last_link.clone(),
                })
            })
            .collect()
    }

    /// The session summed up, as `status` shows it, for a server that has run for
    /// `running_for` and bans `banned` addresses.
    #[must_use]
    pub fn status(&self, running_for: Duration, banned: usize) -> Status {
        let present = || self.players.iter().flatten();
        let traffic = present()
            .filter_map(|player| player.last_link.as_deref())
            .map(LinkReport::byte_rates)
            .fold((0.0, 0.0), |(sent, received), (out, came)| {
                (sent + out, received + came)
            });
        Status {
            players: present().count(),
            max_players: self.config.max_players,
            running_for,
            host: self
                .people
                .host()
                .map(|host| (host, self.people.name_of(host))),
            // Of the players in it now: one everyone has left takes whichever game comes next.
            game: self.game(),
            has_world: self.world.is_some(),
            ticks: self.last_ticks,
            traffic,
            has_password: !self.config.password.is_empty(),
            banned,
            rules: self.rules.get(),
        }
    }

    /// Everyone in the session.
    #[must_use]
    pub fn players(&self) -> Vec<(PlayerId, SocketAddr)> {
        (0..self.players.len())
            .filter_map(|index| {
                let player = self.players.get(index)?.as_ref()?;
                Some((Self::id(index)?, player.address))
            })
            .collect()
    }

    /// Counts a datagram received from `from`, as it came over the wire, for its player's report.
    pub fn record_received(&mut self, from: SocketAddr, bytes: usize) {
        if let Some(player) = self
            .find(from)
            .and_then(|index| self.players.get_mut(index)?.as_mut())
        {
            player.meter.received(bytes);
        }
    }

    /// Counts a datagram sent to `to`, as it went over the wire, for its player's report.
    pub fn record_sent(&mut self, to: SocketAddr, bytes: usize) {
        if let Some(player) = self
            .find(to)
            .and_then(|index| self.players.get_mut(index)?.as_mut())
        {
            player.meter.sent(bytes);
        }
    }

    /// Counts how late one tick started and how long it took to build and send.
    pub fn record_tick_time(&mut self, late: Duration, took: Duration) {
        self.ticks.late.record(late);
        self.ticks.took.record(took);
    }

    /// Drops silent players and returns a snapshot of the others for each remaining player.
    pub fn tick(&mut self, now: Instant) -> Vec<(SocketAddr, Packet)> {
        let silent: Vec<usize> = (0..self.players.len())
            .filter(|&index| {
                self.players
                    .get(index)
                    .and_then(Option::as_ref)
                    .is_some_and(|player| {
                        now.saturating_duration_since(player.last_heard)
                            > self.config.player_timeout
                    })
            })
            .collect();
        for index in silent {
            self.hold_seat(index, now);
            self.remove(index, Event::TimedOut, "lost their connection");
        }
        // A host who can no longer come back leaves the role to whoever knows its password.
        self.people.give_up_seats(now);
        if let Some(host) = self.people.crown_one_who_knows() {
            self.events.push(Event::RoleChanged(host, Role::Host));
        }
        for (player, name) in self.people.name_the_silent(now) {
            self.events.push(Event::Named(player, name));
        }
        self.report(now);
        self.mode_turn(now);
        self.timer_turn(now);

        self.tick = self.tick.wrapping_add(1);
        let mut outgoing = self.snapshots();
        if let Some(world) = &self.world
            && self.tick.is_multiple_of(WORLD_RESEND_TICKS)
        {
            let quiet_resend = self.tick.is_multiple_of(QUIET_RESEND_TICKS);
            for player in self.players.iter_mut().flatten() {
                if take_resend(&mut player.world_resends) || quiet_resend {
                    outgoing.push((player.address, Packet::World(world.clone())));
                }
            }
        }
        self.forget_coins_of_empty_levels();
        let resend = self.tick.is_multiple_of(WORLD_RESEND_TICKS);
        let quiet_resend = self.tick.is_multiple_of(QUIET_RESEND_TICKS);
        outgoing.extend(self.news_for_each((resend, quiet_resend), now));
        outgoing.extend(self.object_updates(now));
        outgoing.extend(self.progress_updates());
        outgoing.extend(self.mods_turn(now));
        for (index, slot) in self.players.iter().enumerate() {
            if let (Some(player), Some(id)) = (slot, Self::id(index)) {
                let packets = self.people.packets_for(id, resend, quiet_resend);
                outgoing.extend(packets.into_iter().map(|packet| (player.address, packet)));
            }
        }
        outgoing.retain(|(address, packet)| self.may_be_sent(*address, packet));
        outgoing
    }

    /// Whether `packet` may go between the server and the player at `address`: any message
    /// every program reads, and one of a feature only with a player who listed it.
    fn may_be_sent(&self, address: SocketAddr, packet: &Packet) -> bool {
        let Some(feature) = packet.feature() else {
            return true;
        };
        let player = self
            .find(address)
            .and_then(|index| self.players.get(index)?.as_ref());
        player.is_some_and(|player| player.features.has(feature))
    }
}

/// A state's level and area, which decide whether its player is near the receiver.
fn place_of(state: &PlayerState) -> (i16, u8) {
    let whereabouts = Whereabouts::of(state);
    (whereabouts.level, whereabouts.area)
}

/// Takes one of a player's settling resends, if any are left.
pub(crate) const fn take_resend(left: &mut u8) -> bool {
    if *left == 0 {
        return false;
    }
    *left -= 1;
    true
}

#[cfg(test)]
mod tests;
