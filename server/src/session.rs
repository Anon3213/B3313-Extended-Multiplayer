//! The session's rules: who is in it, what each player's game last said, and what goes to
//! whom on every tick. It does no I/O, so tests drive it directly.

use crate::coins::{CoinAllowance, CollectedCoins};
use crate::commands;
use crate::hide_and_seek::{HideAndSeek, Start};
use crate::hunt::{self, Hunt};
use crate::limits::{LogLimit, holder_of};
use crate::mode::{Back, Collected, Game, Judged, Present as InGame, Said, SessionMode};
use crate::movement::{Movement, Verdict};
use crate::objects::{self, Objects, Present, Report};
use crate::people::{ChatCommand, Claimed, People, Spoken};
use crate::progress::{Allowance, Outcome, SessionProgress};
use crate::race::{self, Race};
use crate::rules::{self, SessionRules, Told};
use crate::stars::StarRecord;
use crate::tag::{self, Tag};
use crate::timer::{self, SessionTimer};
use crate::where_am_i::{self, Arrivals, WhereAmI};
use crate::{Command, Config, Event, HitRejection, Listed, Status, TickReport};

use b3313_protocol::metrics::{LinkMeter, LinkReport, REPORT_INTERVAL};
use b3313_protocol::secure::Token;
use b3313_protocol::{
    Ack, Coin, Hit, Hurt, Inbox, Interaction, MAX_COINS_PER_PACKET, MAX_HITS_PER_PACKET, Message,
    Name, Outbox, Outfit, PING_SHOWN, PLAYER_STATE_SIZE, Packet, Ping, PlayerId, PlayerState,
    PlayerUpdate, Position, Progress, REJOIN_WINDOW, RejectReason, RemoveReason, Role, Rule, Rules,
    SESSION_SIZE, Sighting, StarNews, Stream, UNCOUNTED_COIN, Vitals, Whereabouts, WorldInputs,
};
use std::hash::{BuildHasher as _, RandomState};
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

/// What the players of one address may still add for everyone: progress, and coins.
#[derive(Debug)]
struct Allowances {
    progress: Allowance,
    coins: CoinAllowance,
}

impl Allowances {
    fn new(now: Instant) -> Self {
        Self {
            progress: Allowance::new(now),
            coins: CoinAllowance::new(now),
        }
    }
}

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

#[derive(Debug)]
struct Player {
    address: SocketAddr,
    /// The version of B3313 this player's game is, as `b3313_protocol::game` numbers them, or
    /// 0 if their bridge did not know.
    game: u8,
    /// Order of joining; the lowest present is the world owner, whose world the session takes.
    joined: u64,
    /// When they joined, for `list`.
    joined_at: Instant,
    last_heard: Instant,
    /// The newest state and the sequence it was sent under.
    latest: Option<(u32, PlayerState)>,
    /// When a state last came. A bridge sends one in every send slot while its game runs,
    /// and none while it is paused or at a menu: see `RUNNING_WITHIN`.
    state_at: Instant,
    /// Traffic with this player; its losses are of their states on the way to the server.
    meter: LinkMeter,
    /// The meter's latest report, for `list` and `status` between reports.
    last_link: Option<Box<LinkReport>>,
    /// Which of this player's hits have been taken, so repeats are dropped.
    hits: Inbox,
    /// When this player last landed an accepted hit on each other player.
    last_hit_on: [Option<Instant>; SESSION_SIZE],
    /// Accepted hits on this player, each sent until their bridge acknowledges it.
    hurts: Outbox<Hurt>,
    /// How fast this player moves, reported with their link.
    movement: Movement,
    /// Which of this player's interactions have been taken, so repeats are dropped.
    interactions: Inbox,
    /// The session's progress version this player was last sent. How much they may add is
    /// their address's (`Session::allowances`).
    progress_sent: u64,
    /// The send slot of the newest report on objects taken from this player.
    objects_reported: Option<u32>,
    /// Keep this player's refused progress and rejected hits from filling the log.
    progress_refusals: LogLimit,
    hit_rejections: LogLimit,
    /// How many of the `SETTLING_RESENDS` of the world, and of that progress version, this
    /// player has yet to be sent.
    world_resends: u8,
    progress_resends: u8,
    /// Which of this player's coins have been taken, so repeats are dropped, and others' coins
    /// to send it. How many coins' worth it may still collect for everyone is its address's
    /// (`Session::allowances`).
    coins_taken: Inbox,
    coins: Outbox<Coin>,
    /// The place whose earlier coins this player has been sent, so they go once on arriving.
    coins_told_of: Option<objects::Place>,
    /// Which of the session's rules this player's bridge was sent last.
    rules_told: Told,
    /// When this player last pinged their place, which they may do once in `PING_SHOWN`.
    pinged_at: Option<Instant>,
    /// Others' pings to send this player, each with the sends it has left.
    pings: Vec<(Ping, u8)>,
    /// Which of the session's games this player's bridge was sent last.
    mode_told: Told,
    /// Which of the timer's changes this player's bridge was sent last.
    timer_told: Told,
    /// Which of the stars this player's bridge reported have been taken, so repeats are
    /// dropped; and keep its stars refused from filling the log.
    stars_taken: Inbox,
    star_refusals: LogLimit,
}

impl Player {
    /// Whether this player's game is running its objects at `now`: a state came lately.
    fn is_running(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.state_at) < RUNNING_WITHIN
    }

    /// What to answer a packet of `stream` from this player with: how far its events have been
    /// taken, so their bridge stops sending those again.
    fn ack(&self, stream: Stream) -> Option<Packet> {
        let inbox = match stream {
            Stream::Attacks => self.hits,
            Stream::Interactions => self.interactions,
            Stream::Coins => self.coins_taken,
            Stream::Stars => self.stars_taken,
            // The chat's numbers are kept with the names; see `People::ack`.
            Stream::Chat => return None,
        };
        inbox.ack(stream).map(|ack| Packet::Acks(vec![ack]))
    }

    /// Takes this player's bridge's word on how far it has taken the events sent to it.
    fn acknowledged(&mut self, ack: Ack) {
        match ack.stream {
            Stream::Attacks => self.hurts.acknowledge(ack.id),
            Stream::Coins => self.coins.acknowledge(ack.id),
            // Nothing of these is sent to a player: a claim is answered by who owns what, and
            // a star by nothing.
            Stream::Interactions | Stream::Chat | Stream::Stars => {}
        }
    }
}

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

    /// Allows `rule` in the session, or turns it off, as the host or, with no player `by`,
    /// the server's owner asked; everyone is told, and every bridge sent the rules.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, if the rule is so already.
    pub fn set_rule(
        &mut self,
        rule: Rule,
        allowed: bool,
        by: Option<PlayerId>,
    ) -> Result<(), String> {
        self.rules.set(rule, allowed)?;
        let who = self.who(by);
        self.people.announce(&rules::changed(&who, rule, allowed));
        if allowed && self.rules.is_held_off(rule) {
            self.people.announce(&format!(
                "{} stay off until the game being played ends.",
                rules::capitalized(rule.word())
            ));
        }
        self.events.push(Event::RulesChanged { rule, allowed, by });
        Ok(())
    }

    /// Who did something, as the chat says it: a player by name, or the server's owner.
    fn who(&self, by: Option<PlayerId>) -> String {
        by.map_or_else(
            || "The server's owner".to_owned(),
            |player| self.people.name_of(player),
        )
    }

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
            let game = Hunt::new(start, &session.roll(), &named, (random, now), said)?;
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
            recorded: self.stars.known(star).map(|known| known.position),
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

    /// Counts a star the session took from `player` for them on the timer, if it runs.
    fn count_star(&mut self, player: PlayerId, star: &b3313_protocol::Star, at: Whereabouts) {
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
    fn tell_game_of_hit(&mut self, attacker: PlayerId, target: PlayerId, now: Instant) {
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
    fn say(&mut self, said: Said) {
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
    fn mode_turn(&mut self, now: Instant) {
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
    fn timer_turn(&mut self, now: Instant) {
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
    fn follow_mode(&mut self) {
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

    /// Marks where `player`'s Mario is, by the server's own latest state of them, for the
    /// others: on the minimaps of those in their level, and in everyone's chat, which says the
    /// level and area to those elsewhere. At most once in `PING_SHOWN`.
    ///
    /// # Errors
    /// Fails, with a line for the player, if they have no Mario in a level, pinged a moment
    /// ago, or nobody else is in the session, or the game being played keeps their place from
    /// someone.
    fn ping(&mut self, player: PlayerId, now: Instant) -> Result<(), String> {
        self.mode.may_ping(player)?;
        let index = usize::from(player.get());
        let pinger = self.players.get(index).and_then(Option::as_ref);
        let here = pinger
            .and_then(|pinger| pinger.latest)
            .map(|(_, state)| Whereabouts::of(&state));
        let (Some(pinger), Some(here)) = (pinger, here) else {
            return Err("You are in no level now, so there is no place to mark.".to_owned());
        };
        let position = Position::new(here.position)
            .ok_or_else(|| "Your game says no place for you to mark now.".to_owned())?;
        let is_too_soon = pinger
            .pinged_at
            .is_some_and(|at| now.saturating_duration_since(at) < PING_SHOWN);
        if is_too_soon {
            return Err("Wait a moment before marking your place again.".to_owned());
        }
        let ping = Ping {
            from: player,
            id: self.pings_made,
            level: here.level,
            area: here.area,
            position,
        };
        let name = self.people.name_of(player);
        let mut told = Vec::new();
        let mut marked = 0_usize;
        for (other, slot) in self.players.iter_mut().enumerate() {
            let Some(receiver) = slot.as_mut().filter(|_| other != index) else {
                continue;
            };
            // Only a player in the level has a minimap the place can be on; the others, and
            // those at a menu, are told where it is in words.
            let there = receiver
                .latest
                .map(|(_, state)| Whereabouts::of(&state))
                .filter(|there| there.level == here.level);
            let line = match there {
                Some(there) => {
                    receiver.pings.push((ping, PING_SENDS));
                    marked += 1;
                    if there.area == here.area {
                        format!("{name} pinged where they are.")
                    } else {
                        format!(
                            "{name} pinged where they are, in area {} of this level.",
                            here.area
                        )
                    }
                }
                None => format!(
                    "{name} pinged where they are, in level {}, area {}.",
                    here.level, here.area
                ),
            };
            told.extend(Self::id(other).map(|other| (other, line)));
        }
        if told.is_empty() {
            return Err("Nobody else is in the session to see it.".to_owned());
        }
        for (other, line) in &told {
            self.people.tell(*other, line);
        }
        self.pings_made = self.pings_made.wrapping_add(1);
        if let Some(pinger) = self.players.get_mut(index).and_then(Option::as_mut) {
            pinger.pinged_at = Some(now);
        }
        self.people
            .tell(player, &ping_receipt(marked, told.len() - marked));
        Ok(())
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

    /// Handles one packet, already opened and let through by the gate, and returns the reply, if
    /// any. A `Hello` from a stranger admits it: the gate passes one on only after the handshake
    /// checks out.
    pub fn receive(&mut self, from: SocketAddr, packet: Packet, now: Instant) -> Option<Packet> {
        let known = self.find(from);
        if let Some(player) = known.and_then(|index| self.players.get_mut(index)?.as_mut()) {
            player.last_heard = now;
        }
        match (packet, known) {
            // A repeat means the Welcome was lost, so it is sent again.
            (Packet::Hello { .. }, Some(index)) => {
                let player = Self::id(index)?;
                let token = self.people.token_of(player)?;
                Some(Packet::Welcome { player, token })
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
                    let is_newest = player.objects_reported.is_none_or(|last| {
                        (1..u32::MAX / 2).contains(&sequence.wrapping_sub(last))
                    });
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
                if self.world.is_none() && self.owner() == Some(index) {
                    self.world = Some(world);
                    if let Some(owner) = Self::id(index) {
                        self.events.push(Event::WorldSet(owner));
                    }
                }
                None
            }
            // Server-to-client packets, or state from a stranger.
            _ => None,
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

    /// The version of B3313 the session plays: that of the players in it now, the first of
    /// them whose game is known. With nobody in it whose game is known it plays none yet, so
    /// a session everyone has left takes whichever game comes next.
    fn game(&self) -> Option<u8> {
        let mut games = self.players.iter().flatten().map(|player| player.game);
        games.find(|&game| game != 0)
    }

    /// Lets the newcomer at `address` in, or says why not; or nothing, if no token can be
    /// made for them, as when the system gives no random numbers.
    fn admit(&mut self, address: SocketAddr, game: u8, now: Instant) -> Option<Packet> {
        // Before a place is looked for: of a full session playing another game, the game is
        // what the newcomer can do something about. A game that is not known is let in, as
        // nothing says it is another.
        if let Some(session) = self.game().filter(|&session| game != 0 && session != game) {
            self.events.push(Event::WrongGame {
                address,
                game,
                session,
            });
            return Some(Packet::Rejected(RejectReason::WrongGame(session)));
        }
        let limit = usize::from(self.config.max_players);
        let free = self.players.iter().take(limit).position(Option::is_none);
        let Some((index, player)) = free.and_then(|index| Some((index, Self::id(index)?))) else {
            return Some(Packet::Rejected(RejectReason::Full));
        };
        let token = Token::generate().ok()?;
        if game != 0 {
            // A session everyone has left keeps its world and what its players got, for
            // those who come back. Not for another version of the game: its stars are other
            // stars, which this would write into the newcomers' saves.
            if self.kept_for_game.is_some_and(|kept| kept != game) {
                self.world = None;
                self.progress = SessionProgress::default();
                self.collected = CollectedCoins::default();
                self.stars = StarRecord::default();
                self.arrivals = Arrivals::default();
            }
            self.kept_for_game = Some(game);
        }
        self.timer.joined(!self.has_players(), now);
        if let Some(slot) = self.players.get_mut(index) {
            *slot = Some(Player {
                address,
                game,
                joined: self.joins,
                joined_at: now,
                last_heard: now,
                latest: None,
                state_at: now,
                meter: LinkMeter::new(now),
                last_link: None,
                hits: Inbox::default(),
                last_hit_on: [None; SESSION_SIZE],
                hurts: Outbox::default(),
                movement: Movement::default(),
                interactions: Inbox::default(),
                objects_reported: None,
                progress_refusals: LogLimit::default(),
                hit_rejections: LogLimit::default(),
                progress_sent: 0,
                world_resends: SETTLING_RESENDS,
                progress_resends: 0,
                coins_taken: Inbox::default(),
                coins: Outbox::default(),
                coins_told_of: None,
                rules_told: Told::default(),
                pinged_at: None,
                pings: Vec::new(),
                mode_told: Told::default(),
                timer_told: Told::default(),
                stars_taken: Inbox::default(),
                star_refusals: LogLimit::default(),
            });
            self.joins += 1;
        }
        self.people.join(player, token, address.ip(), now);
        self.events.push(Event::Joined(player, address));
        Some(Packet::Welcome { player, token })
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
        if !matches!(verdict, Verdict::Refused { .. }) {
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

    /// Keeps the name and role of the player at `index`, who is being lost to the session,
    /// for as long as their bridge may be trying to join again. Its trying begins once it has
    /// heard nothing for its own timeout, which may be as long after this as the server's.
    fn hold_seat(&mut self, index: usize, now: Instant) {
        if let Some(player) = Self::id(index) {
            let until = now + REJOIN_WINDOW + self.config.player_timeout;
            self.people.hold_seat(player, until);
            // As long, whether a seat was kept or not: a game's part is the player's by their
            // token, which a player with no name of their own comes back with all the same.
            self.mode.awaits(player, until);
        }
    }

    /// Takes a bridge's word on who its player is. With the token of a player lost to the
    /// session, or still here under another number, they are that player come back; otherwise
    /// they have the name they asked for, made unlike the others' (a name kept for a player
    /// lost from their IP address is theirs to take), and the host's role if their bridge
    /// knows the host password and nobody has the role or may come back to it.
    fn introduce(&mut self, player: PlayerId, introduced: &Introduced<'_>) {
        // A bridge says who its player is once. Checked before anything is done for it: a
        // player could otherwise have another removed, by showing a token again.
        if self.people.is_introduced(player) {
            return;
        }
        let host_password = introduced.host_password;
        let knows =
            !self.config.host_password.is_empty() && host_password == self.config.host_password;
        // A token that is nobody's, as a guess, one of another session, or one given up, is as
        // none: whoever showed it is told nothing they would not be told without it.
        let claimed = (introduced.returning)
            .and_then(|token| Some((token, self.people.claim(token, player)?)));
        if let Some((token, claimed)) = claimed {
            self.come_back(player, (claimed, token), introduced.outfit, knows);
            self.tell_rules_turned_off(player);
            return;
        }
        // No seat is kept for a player with no name of their own and no role, and a game and
        // the timer keep their part for them all the same.
        let given = self.people.token_of(player);
        if let (Some(shown), Some(given)) = (introduced.returning, given) {
            let back = Back {
                player,
                shown,
                given,
                seated: false,
            };
            self.mode.came_back(back);
            self.timer.came_back(back);
        }
        // A bridge started anew knows no token. Asking for its player's name from where they
        // were lost, it has that back, and a role only as anyone else would have it; a game
        // and the timer know them by the token the seat kept.
        let back_from =
            (introduced.name).and_then(|name| self.people.give_up_seat_named(name, player));
        if let (Some((_, shown)), Some(given)) = (back_from, given) {
            let back = Back {
                player,
                shown,
                given,
                seated: true,
            };
            self.mode.came_back(back);
            self.timer.came_back(back);
        }
        let back_from = back_from.map(|(role, _)| role);
        let holder = self.people.host().filter(|&holder| holder != player);
        let is_host = knows && holder.is_none() && !self.people.host_seat_held();
        let said = (is_host, knows);
        let Some(name) = self.people.introduce(player, introduced.name, said) else {
            return;
        };
        // Only with a first introduction, like the name: later ones are repeats.
        if let Some(outfit) = introduced.outfit {
            self.people.wear(player, outfit);
        }
        self.events.push(Event::Named(player, name));
        if is_host {
            self.report_host(player, holder);
        } else if let (true, Some(holder)) = (knows, holder) {
            let line = format!(
                "{} is the host, so you are a player.",
                self.people.name_of(holder)
            );
            self.people.tell(player, &line);
            self.events.push(Event::HostRefused(player, holder));
        } else if let (true, Some(away)) = (knows, self.people.host_seat_name()) {
            let line = format!(
                "{} is the host, and may be back in a moment, so you are a player for now.",
                away.as_str()
            );
            self.people.tell(player, &line);
        } else if !host_password.is_empty() {
            self.events.push(Event::HostPasswordWrong(player));
        }
        if back_from == Some(Role::Moderator) {
            let line = "Your game joined anew, so you are not a moderator now; the host can make you one again.";
            self.people.tell(player, line);
        }
        self.tell_rules_turned_off(player);
    }

    /// Tells a player who has just joined, or joined again, which rules are turned off, if
    /// any is: they may have missed the line that said so. Nothing while all are allowed.
    fn tell_rules_turned_off(&mut self, player: PlayerId) {
        if let Some(line) = rules::for_joiner(self.rules.get()) {
            self.people.tell(player, &line);
        }
    }

    /// Gives `player`, whose bridge showed `token`, the name and role `claimed` kept for them,
    /// in place of the connection they had, if it is still here.
    fn come_back(
        &mut self,
        player: PlayerId,
        (claimed, token): (Claimed, Token),
        outfit: Option<Outfit>,
        knows: bool,
    ) {
        // Before the connection they had goes: the game knows them as this one from now on,
        // and not as one who left.
        if let Some(given) = self.people.token_of(player) {
            let back = Back {
                player,
                shown: token,
                given,
                seated: true,
            };
            self.mode.came_back(back);
            self.timer.came_back(back);
        }
        if let Some(from) = claimed.from {
            let how = "lost their connection";
            self.remove(usize::from(from.get()), Event::TimedOut, how);
        }
        let role = claimed.seat.role();
        let back = (claimed.seat, token);
        let Some(name) = self.people.come_back(player, back, outfit, knows) else {
            return;
        };
        self.events.push(Event::Named(player, name));
        if role != Role::Player {
            self.events.push(Event::RoleChanged(player, role));
        }
    }

    /// Reports that `player` has the host's role, and that `former` has it no longer.
    fn report_host(&mut self, player: PlayerId, former: Option<PlayerId>) {
        if let Some(former) = former {
            self.events.push(Event::RoleChanged(former, Role::Player));
        }
        self.events.push(Event::RoleChanged(player, Role::Host));
    }

    /// Takes something a player typed: chat, which goes to everyone, or a command.
    fn hear(&mut self, player: PlayerId, id: u16, said: &Message, now: Instant) {
        let spoken = self.people.say(player, id, said, now);
        if spoken == Spoken::Nothing {
            return;
        }
        self.events.push(Event::Chat {
            from: Some(player),
            name: self.people.name_of(player),
            text: said.clone(),
        });
        if let Spoken::Command(command, allowed) = spoken
            && let Err(why) = self.run_chat_command(player, &command, allowed, now)
        {
            self.people.tell(player, &why);
        }
    }

    /// Whether `actor` may ban `target` in the chat. A ban is of an address, or for IPv6 of
    /// its network (`holder_of`), and removes everyone who plays from it: not the actor
    /// themself, then, nor anyone the actor could not remove alone.
    fn may_ban_address_of(&self, actor: PlayerId, target: PlayerId) -> Result<(), String> {
        let ip_of = |player: PlayerId| {
            let slot = self.players.get(usize::from(player.get()));
            slot.and_then(Option::as_ref)
                .map(|player| holder_of(player.address.ip()))
        };
        let banned = ip_of(target);
        let name = self.people.name_of(target);
        if ip_of(actor) == banned {
            return Err(format!(
                "{name} plays from your own address, which a ban would shut out. /kick removes them."
            ));
        }
        let is_host = self.people.role_of(actor) == Role::Host;
        let spared = self.players().into_iter().find(|&(other, _)| {
            other != target
                && ip_of(other) == banned
                && !is_host
                && self.people.role_of(other).moderates()
        });
        match spared {
            Some((other, _)) => Err(format!(
                "{name} plays from the address {} does, whom only the host can remove. /kick removes {name} alone.",
                self.people.name_of(other)
            )),
            None => Ok(()),
        }
    }

    /// Carries out a command `actor` gave in the chat, if their role is one `allowed` it.
    fn run_chat_command(
        &mut self,
        actor: PlayerId,
        command: &ChatCommand,
        allowed: commands::Rule,
        now: Instant,
    ) -> Result<(), String> {
        let role = self.people.role_of(actor);
        if !allowed.may.allows(role) {
            return Err(allowed.refusal.to_owned());
        }
        match command {
            ChatCommand::Help => {
                for line in self.people.help_for(actor) {
                    self.people.tell(actor, line);
                }
            }
            ChatCommand::List => {
                for line in self.people.listing() {
                    self.people.tell(actor, &line);
                }
            }
            ChatCommand::Kick(target) | ChatCommand::Ban(target) => {
                let target = self.people.find(target)?;
                if target == actor {
                    return Err("You cannot remove yourself.".to_owned());
                }
                match self.people.role_of(target) {
                    Role::Host => {
                        return Err("Nobody can remove the host.".to_owned());
                    }
                    Role::Moderator if role != Role::Host => {
                        return Err("Only the host can remove a moderator.".to_owned());
                    }
                    Role::Moderator | Role::Player => {}
                }
                if matches!(command, ChatCommand::Ban(_)) {
                    self.may_ban_address_of(actor, target)?;
                }
                let order = match command {
                    ChatCommand::Ban(_) => Command::Ban(target),
                    _ => Command::Kick(target),
                };
                let meant = self.joined_of(target).map(|joined| (joined, actor));
                self.orders.push((order, meant));
            }
            ChatCommand::Mod(target) | ChatCommand::Unmod(target) => {
                let target = self.people.find(target)?;
                self.set_moderator(target, matches!(command, ChatCommand::Mod(_)))?;
            }
            ChatCommand::Host(target) => {
                let target = self.people.find(target)?;
                self.make_host(target)?;
            }
            ChatCommand::Color(wanted) => {
                let mode = &self.mode;
                let may_choose = |outfit| mode.may_choose(actor, outfit);
                self.people.choose_outfit(actor, wanted, may_choose)?;
            }
            ChatCommand::Name(wanted) => {
                if let Some(name) = self.people.rename(actor, wanted, now)? {
                    self.events.push(Event::Named(actor, name));
                }
            }
            ChatCommand::End => self.orders.push((Command::End, None)),
            ChatCommand::Rules => self.tell_rules(actor),
            ChatCommand::Allow(which) => self.set_rule(*which, true, Some(actor))?,
            ChatCommand::Forbid(which) => self.set_rule(*which, false, Some(actor))?,
            ChatCommand::Ping => self.ping(actor, now)?,
            ChatCommand::Hide(start) => self.start_hide_and_seek(start, Some(actor), now)?,
            ChatCommand::Race(start) => self.start_race(start, Some(actor), now)?,
            ChatCommand::Hunt(start) => self.start_hunt(start, Some(actor), now)?,
            ChatCommand::WhereAmI(start) => self.start_where_am_i(start, Some(actor), now)?,
            ChatCommand::Tag(start) => self.start_tag(start, Some(actor), now)?,
            ChatCommand::EndGame => self.end_game(Some(actor), now)?,
            ChatCommand::Timer(order) => {
                for line in self.order_timer(*order, Some(actor), now)? {
                    self.people.tell(actor, &line);
                }
            }
        }
        Ok(())
    }

    /// Carries out `/rules`: what the session allows, and what a game holds off meanwhile.
    fn tell_rules(&mut self, player: PlayerId) {
        let listing = rules::listing(self.rules.get());
        self.people.tell(player, &listing);
        let held: Vec<&str> = self.mode.holds_off().turned_off().map(Rule::word).collect();
        if !held.is_empty() {
            let held = held.join(" and ");
            let line = format!("A game is being played: {held} are off until it ends.");
            self.people.tell(player, &line);
        }
    }

    /// Makes a player a moderator, or an ordinary player again, and tells everyone.
    ///
    /// # Errors
    /// Fails, with why, if the player is not here, is the host, or already is what was asked.
    pub fn set_moderator(&mut self, player: PlayerId, moderator: bool) -> Result<(), String> {
        self.people.set_moderator(player, moderator)?;
        self.events
            .push(Event::RoleChanged(player, self.people.role_of(player)));
        Ok(())
    }

    /// Makes a player the host and tells everyone; whoever was the host is an ordinary player
    /// again.
    ///
    /// # Errors
    /// Fails, with why, if the player is not here or is the host already.
    pub fn make_host(&mut self, player: PlayerId) -> Result<(), String> {
        let former = self.people.make_host(player)?;
        self.report_host(player, former);
        Ok(())
    }

    /// Says something to everyone from the server's owner, at its console or in the panel.
    pub fn say_as_server(&mut self, text: &Message) {
        self.hear_server(text);
        self.events.push(Self::said_by_server(text));
    }

    /// Shows everyone a line of the server owner's, reporting nothing: for a line said in
    /// every session of a server at once, which is reported once.
    pub fn hear_server(&mut self, text: &Message) {
        self.people
            .announce(&format!("[{SERVER_NAME}] {}", text.as_str()));
    }

    /// What is reported of a line the server's owner said.
    #[must_use]
    pub fn said_by_server(text: &Message) -> Event {
        Event::Chat {
            from: None,
            name: SERVER_NAME.to_owned(),
            text: text.clone(),
        }
    }

    /// Where the player numbered `player` is in the order of joining, if one is here.
    fn joined_of(&self, player: PlayerId) -> Option<u64> {
        let slot = self.players.get(usize::from(player.get()))?;
        slot.as_ref().map(|player| player.joined)
    }

    /// The removals asked for in the chat since the last call, for `serve` to carry out.
    /// Not one of a player who has left since: whoever has their number now was not meant,
    /// and who asked is told that nobody was removed.
    pub fn take_orders(&mut self) -> Vec<Command> {
        let asked = self.take_orders_asked().into_iter();
        asked.map(|(order, _)| order).collect()
    }

    /// As `take_orders`, each with who asked for it, if it was a removal: to be told if it is
    /// refused after all.
    pub fn take_orders_asked(&mut self) -> Vec<(Command, Option<PlayerId>)> {
        let mut carried_out = Vec::new();
        for (order, meant) in std::mem::take(&mut self.orders) {
            let (Command::Kick(player) | Command::Ban(player)) = order else {
                carried_out.push((order, None));
                continue;
            };
            match meant {
                Some((joined, actor)) if self.joined_of(player) == Some(joined) => {
                    carried_out.push((order, Some(actor)));
                }
                Some((_, actor)) => self
                    .people
                    .tell(actor, "They left before that; nobody was removed."),
                None => {}
            }
        }
        carried_out
    }

    /// Tells `asker` that their ban of `target` is refused: a ban is the whole server's, and
    /// someone in another game's session plays from that address, whom only the server's
    /// owner may shut out with them.
    pub fn refuse_ban_of_shared_address(&mut self, asker: PlayerId, target: PlayerId) {
        let name = self.people.name_of(target);
        let why = format!(
            "{name} shares an address with another version's player: /kick, or ask the server owner."
        );
        self.people.tell(asker, &why);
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

    /// Keeps nothing more for the players lost from `ip`, which is banned: their names are
    /// free, and a role they held is given as one nobody holds.
    pub fn give_up_seats_at(&mut self, ip: IpAddr) {
        self.people.give_up_seats_at(ip);
    }

    /// Removes a player, as someone who may asked, returning the address they played from.
    pub fn kick(&mut self, player: PlayerId, reason: RemoveReason) -> Option<SocketAddr> {
        let index = usize::from(player.get());
        let address = self.players.get(index)?.as_ref()?.address;
        let how = match reason {
            // A session that ends or starts again removes nobody by name; whoever is, was.
            RemoveReason::Kicked | RemoveReason::Ended | RemoveReason::Restarting => "was removed",
            RemoveReason::Banned => "was banned",
        };
        self.remove(index, Event::Kicked, how);
        Some(address)
    }

    /// Removes a player, and tells the others `how` they went, as "left".
    fn remove(&mut self, index: usize, event: fn(PlayerId) -> Event, how: &str) {
        if let (Some(slot), Some(id)) = (self.players.get_mut(index), Self::id(index))
            && slot.take().is_some()
        {
            // What the others hold of them, which whoever takes the number would inherit: a
            // hurt not yet delivered would name the newcomer as its attacker.
            for other in self.players.iter_mut().flatten() {
                other.hurts.retain(|hurt| hurt.attacker != id);
                if let Some(last) = other.last_hit_on.get_mut(index) {
                    *last = None;
                }
            }
            self.objects.forget(id);
            self.mode.lost(id);
            self.timer.lost(id);
            self.people.leave(id, how);
            self.events.push(event(id));
        }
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

    /// Queues the reports that are due as events.
    fn report(&mut self, now: Instant) {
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
        for (index, slot) in self.players.iter().enumerate() {
            if let (Some(player), Some(id)) = (slot, Self::id(index)) {
                let packets = self.people.packets_for(id, resend, quiet_resend);
                outgoing.extend(packets.into_iter().map(|packet| (player.address, packet)));
            }
        }
        outgoing
    }

    /// This tick's snapshot for each player: everyone else's latest state, of those in their
    /// level and area every tick and of the others now and then. A player whose place the game
    /// being played keeps from the receiver is sent as nowhere, and only now and then, as one
    /// elsewhere is, so that how often it comes says nothing of where they are either.
    fn snapshots(&self) -> Vec<(SocketAddr, Packet)> {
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
    fn news_for_each(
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
    fn forget_coins_of_empty_levels(&mut self) {
        let levels: Vec<i16> = self
            .players
            .iter()
            .filter_map(|slot| Some(place_of(&slot.as_ref()?.latest?.1).0))
            .collect();
        self.collected
            .forget_empty_levels(|level| levels.contains(&level));
    }

    /// The coins to send `player` this tick: those their bridge has not acknowledged.
    fn next_coins(player: &Player) -> Option<Packet> {
        let batch = player.coins.batch(MAX_COINS_PER_PACKET);
        (!batch.is_empty()).then_some(Packet::CoinsCollected(batch))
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

    /// The session's progress, to each player who has not had its newest, and to everyone now and
    /// then, as UDP may have lost it. Nothing until there is some.
    fn progress_updates(&mut self) -> Vec<(SocketAddr, Packet)> {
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
    fn object_updates(&mut self, now: Instant) -> Vec<(SocketAddr, Packet)> {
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

    /// The hurts to send `player` this tick: those their bridge has not acknowledged.
    fn next_hurts(player: &Player) -> Option<Packet> {
        let batch = player.hurts.batch(MAX_HITS_PER_PACKET);
        (!batch.is_empty()).then_some(Packet::Hurts(batch))
    }
}

/// What a player who pinged is told: how many have the place on their minimaps, being in the
/// level, and how many elsewhere were told of it in words.
fn ping_receipt(marked: usize, elsewhere: usize) -> String {
    let players = |count: usize| match count {
        1 => "1 other player".to_owned(),
        count => format!("{count} other players"),
    };
    match (marked, elsewhere) {
        (0, elsewhere) => format!(
            "Nobody else is in this level to see your place on the minimap; {} told where you are.",
            if elsewhere == 1 {
                "1 other player was".to_owned()
            } else {
                format!("{elsewhere} other players were")
            }
        ),
        (marked, 0) => format!(
            "Your place is marked for {} in this level.",
            players(marked)
        ),
        (marked, elsewhere) => format!(
            "Your place is marked for {} in this level, and {} elsewhere told of it.",
            players(marked),
            elsewhere
        ),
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

/// The allowances of whoever holds address `ip` (`holder_of`: for IPv6 its network of 64
/// bits, from any address of which one machine can join), from `allowances`, where they are
/// made full if they are not there yet, and moved last as the ones used last; those used
/// longest ago go to make room.
fn shared_allowances(
    allowances: &mut Vec<(IpAddr, Allowances)>,
    ip: IpAddr,
    now: Instant,
) -> &mut Allowances {
    let ip = holder_of(ip);
    let kept = if let Some(index) = allowances.iter().position(|&(kept, _)| kept == ip) {
        allowances.remove(index).1
    } else {
        if allowances.len() >= ALLOWANCES_KEPT {
            allowances.remove(0);
        }
        Allowances::new(now)
    };
    allowances.push((ip, kept));
    let (_, allowance) = allowances
        .last_mut()
        .unwrap_or_else(|| unreachable!("one was just pushed"));
    allowance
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

/// Whether a player elsewhere is due an update this tick. Each player's turn is staggered by their
/// number, so far updates spread over the ticks instead of all landing on one.
fn is_far_update_due(update: &PlayerUpdate, tick: u32) -> bool {
    tick.wrapping_add(u32::from(update.player.get()))
        .is_multiple_of(FAR_UPDATE_TICKS)
}

#[cfg(test)]
mod tests {
    use super::{
        Command, Config, Event, FAR_UPDATE_TICKS, HitRejection, INTERACTION_REACH, PING_SHOWN,
        Ping, Rule, Rules, Session, TICK_INTERVAL, Verdict, WORLD_RESEND_TICKS,
    };
    use crate::limits::LOG_INTERVAL;
    use crate::people::RENAME_INTERVAL;
    use b3313_protocol::REJOIN_WINDOW;
    use b3313_protocol::metrics::REPORT_INTERVAL;
    use b3313_protocol::secure::Token;
    use b3313_protocol::{
        Ack, Coin, Hit, HitKind, Interaction, Message, Name, OBJECT_STATE_SIZE, ObjectSet, Outfit,
        PLAYER_STATE_SIZE, PROGRESS_SIZE, Packet, PlayerId, PlayerState, PlayerUpdate, Progress,
        RejectReason, RemoveReason, Role, Stream, UNCOUNTED_COIN, WORLD_INPUTS_SIZE,
    };
    use std::net::{Ipv4Addr, SocketAddr};
    use std::time::{Duration, Instant};

    /// What a bridge says as its player leaves for good.
    const GONE: Packet = Packet::Bye { returning: false };

    fn offer(marker: u8) -> Packet {
        Packet::OfferWorld(Box::new([marker; WORLD_INPUTS_SIZE]))
    }

    /// Ticks until the world goes out, and returns who received which world marker.
    fn worlds_sent(session: &mut Session, now: Instant) -> Vec<(SocketAddr, u8)> {
        (0..WORLD_RESEND_TICKS)
            .flat_map(|_| session.tick(now))
            .filter_map(|(address, packet)| match packet {
                Packet::World(world) => Some((address, world.first().copied().unwrap_or(0))),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_owners_world_reaches_everyone_and_others_are_ignored() {
        let mut session = Session::new();
        let now = Instant::now();
        for port in 0..3 {
            send(&mut session, client(port), &hello(), now);
        }
        send(&mut session, client(1), &offer(1), now);
        assert_eq!(worlds_sent(&mut session, now), vec![]);

        send(&mut session, client(0), &offer(9), now);
        send(&mut session, client(0), &offer(7), now);

        assert_eq!(
            worlds_sent(&mut session, now),
            vec![(client(0), 9), (client(1), 9), (client(2), 9)]
        );
        assert!(session.take_events().contains(&Event::WorldSet(id(0))));
    }

    #[test]
    fn the_world_and_progress_are_resent_each_second_at_first_and_then_every_five() {
        let mut session = Session::new();
        let now = Instant::now();
        send(&mut session, client(0), &hello(), now);
        send(&mut session, client(0), &offer(9), now);
        let mut star = [0; PROGRESS_SIZE];
        star[4] = 1;
        let report = Packet::Progress(Box::new(Progress::from_bytes(star)));
        send(&mut session, client(0), &report, now);

        let twenty_seconds = 20 * WORLD_RESEND_TICKS;
        let sent: Vec<Packet> = (0..twenty_seconds)
            .flat_map(|_| session.tick(now))
            .map(|(_, packet)| packet)
            .collect();
        let worlds = sent
            .iter()
            .filter(|packet| matches!(packet, Packet::World(_)));
        let progress = sent
            .iter()
            .filter(|packet| matches!(packet, Packet::SessionProgress(_)));
        // Seconds 1 to 5, then 10, 15 and 20; the progress also at once, when it was new.
        assert_eq!(worlds.count(), 8);
        assert_eq!(progress.count(), 9);
    }

    #[test]
    fn the_world_outlives_its_owner_and_ownership_passes_on() {
        let mut session = Session::new();
        let now = Instant::now();
        send(&mut session, client(0), &hello(), now);
        send(&mut session, client(1), &hello(), now);
        send(&mut session, client(0), &GONE, now);

        // Player 1 is now the longest present, so its offer counts.
        send(&mut session, client(1), &offer(4), now);
        send(&mut session, client(1), &GONE, now);
        send(&mut session, client(2), &hello(), now);

        assert_eq!(worlds_sent(&mut session, now), vec![(client(2), 4)]);
    }

    /// One version's stars are not another's: what a session kept would be written into the
    /// saves of players of another game.
    #[test]
    fn a_world_and_progress_are_not_kept_for_players_of_another_game() {
        let mut session = Session::new();
        let now = Instant::now();
        let mut star = [0; PROGRESS_SIZE];
        star[4] = 1;
        let report = Packet::Progress(Box::new(Progress::from_bytes(star)));
        let kept_for = |session: &mut Session, port: u16, game: u8| {
            send(session, client(port), &hello_playing(game), now);
            let sent: Vec<Packet> = (0..WORLD_RESEND_TICKS)
                .flat_map(|_| session.tick(now))
                .map(|(_, packet)| packet)
                .collect();
            let is_kept =
                |packet: &Packet| matches!(packet, Packet::World(_) | Packet::SessionProgress(_));
            sent.into_iter().filter(is_kept).count()
        };
        send(&mut session, client(0), &hello_playing(1), now);
        send(&mut session, client(0), &offer(4), now);
        send(&mut session, client(0), &report, now);
        send(&mut session, client(0), &GONE, now);

        // Someone of the same game has both, as before.
        assert!(kept_for(&mut session, 1, 1) >= 2);
        send(&mut session, client(1), &GONE, now);
        // Someone of another has neither.
        assert_eq!(kept_for(&mut session, 2, 2), 0);
    }

    /// The `port`th of the tests' players, each at an address of their own.
    fn client(port: u16) -> SocketAddr {
        let [high, low] = port.to_be_bytes();
        SocketAddr::from((Ipv4Addr::new(127, 1, high, low), port))
    }

    fn id(value: u8) -> PlayerId {
        PlayerId::new(value).unwrap_or_else(|| unreachable!())
    }

    /// A state in area 1 of level 16, filled with `marker` after that.
    fn state(marker: u8) -> PlayerState {
        let mut state = [marker; PLAYER_STATE_SIZE];
        state[..4].copy_from_slice(&[1, 1, 0, 16]);
        state
    }

    fn update(player: u8, sequence: u32, marker: u8) -> PlayerUpdate {
        PlayerUpdate {
            player: id(player),
            sequence,
            state: state(marker),
        }
    }

    /// Passes a packet to the session, as the gate does once it has let it through.
    fn send(
        session: &mut Session,
        from: SocketAddr,
        packet: &Packet,
        now: Instant,
    ) -> Option<Packet> {
        session.receive(from, packet.clone(), now)
    }

    /// What the gate passes on once a stranger's handshake checks out.
    fn hello() -> Packet {
        hello_playing(0)
    }

    /// The same, from a bridge whose game is the version of B3313 numbered `game`.
    fn hello_playing(game: u8) -> Packet {
        Packet::Hello {
            cookie: 0,
            game,
            handshake: vec![],
        }
    }

    fn snapshot_for(session: &mut Session, who: SocketAddr, now: Instant) -> Option<Packet> {
        session
            .tick(now)
            .into_iter()
            .find(|(address, _)| *address == who)
            .map(|(_, packet)| packet)
    }

    /// The number a reply welcomed its receiver as, if it did.
    fn welcomed(reply: Option<Packet>) -> Option<PlayerId> {
        match reply? {
            Packet::Welcome { player, .. } => Some(player),
            _ => None,
        }
    }

    #[test]
    fn sixteen_players_join_and_the_seventeenth_is_turned_away() {
        let mut session = Session::new();
        let now = Instant::now();
        for port in 0..16 {
            assert_eq!(
                welcomed(send(&mut session, client(port), &hello(), now)),
                Some(id(u8::try_from(port).unwrap_or(0)))
            );
        }
        assert_eq!(
            send(&mut session, client(99), &hello(), now),
            Some(Packet::Rejected(RejectReason::Full))
        );
    }

    #[test]
    fn a_smaller_player_limit_from_the_config_turns_players_away_sooner() {
        let config = Config {
            max_players: 2,
            ..Config::default()
        };
        let mut session = Session::with_config(config);
        let now = Instant::now();
        send(&mut session, client(0), &hello(), now);
        send(&mut session, client(1), &hello(), now);
        assert_eq!(
            send(&mut session, client(2), &hello(), now),
            Some(Packet::Rejected(RejectReason::Full))
        );
    }

    #[test]
    fn a_player_with_another_game_is_refused_and_takes_no_place() {
        let config = Config {
            max_players: 2,
            ..Config::default()
        };
        let mut session = Session::with_config(config);
        let now = Instant::now();
        send(&mut session, client(0), &hello_playing(2), now);
        session.take_events();

        assert_eq!(
            send(&mut session, client(1), &hello_playing(1), now),
            Some(Packet::Rejected(RejectReason::WrongGame(2)))
        );
        assert!(!session.is_player(client(1)));
        let refusal = Event::WrongGame {
            address: client(1),
            game: 1,
            session: 2,
        };
        // The server's owner reads both games by name.
        let line = refusal.to_string();
        assert!(line.contains("B3313 Unabandoned A2 Anniversary Edition"));
        assert!(line.ends_with("B3313 1.0.2 hotfix 3"), "{line}");
        assert_eq!(session.take_events(), [refusal]);

        // The second of the two places is still free, for one who plays the session's game.
        assert_eq!(
            welcomed(send(&mut session, client(2), &hello_playing(2), now)),
            Some(id(1))
        );
        // Full now: that is said to whoever could have joined, and the game to who could not.
        assert_eq!(
            send(&mut session, client(3), &hello_playing(2), now),
            Some(Packet::Rejected(RejectReason::Full))
        );
        assert_eq!(
            send(&mut session, client(4), &hello_playing(3), now),
            Some(Packet::Rejected(RejectReason::WrongGame(2)))
        );
    }

    #[test]
    fn a_game_that_is_not_known_joins_any_session_and_decides_nothing() {
        let mut session = Session::new();
        let now = Instant::now();
        // Nobody's game is known yet, so the first that is decides.
        send(&mut session, client(0), &hello(), now);
        assert_eq!(
            welcomed(send(&mut session, client(1), &hello_playing(3), now)),
            Some(id(1))
        );
        assert_eq!(
            welcomed(send(&mut session, client(2), &hello(), now)),
            Some(id(2))
        );
        assert_eq!(
            send(&mut session, client(3), &hello_playing(1), now),
            Some(Packet::Rejected(RejectReason::WrongGame(3)))
        );
    }

    #[test]
    fn a_session_everyone_has_left_takes_another_game() {
        let mut session = Session::new();
        let now = Instant::now();
        send(&mut session, client(0), &hello_playing(1), now);
        send(&mut session, client(1), &hello_playing(1), now);
        send(&mut session, client(0), &GONE, now);
        // One player of the first game is still here.
        assert_eq!(
            send(&mut session, client(2), &hello_playing(2), now),
            Some(Packet::Rejected(RejectReason::WrongGame(1)))
        );
        send(&mut session, client(1), &GONE, now);
        assert_eq!(
            welcomed(send(&mut session, client(2), &hello_playing(2), now)),
            Some(id(0))
        );
        assert_eq!(
            send(&mut session, client(3), &hello_playing(1), now),
            Some(Packet::Rejected(RejectReason::WrongGame(2)))
        );
    }

    #[test]
    fn the_tick_report_counts_what_the_gate_dropped() {
        let mut session = Session::new();
        let start = Instant::now();
        session.tick(start);
        session.record_rate_limited(150);
        session.record_rate_limited(2);
        session.tick(start + REPORT_INTERVAL);
        let events = session.take_events();
        let dropped = events.into_iter().find_map(|event| match event {
            Event::Ticks(report) => Some(report.rate_limited),
            _ => None,
        });
        assert_eq!(dropped, Some(152));
    }

    #[test]
    fn a_repeated_hello_keeps_the_same_player() {
        let mut session = Session::new();
        let now = Instant::now();
        let first = send(&mut session, client(1), &hello(), now);
        assert_eq!(send(&mut session, client(1), &hello(), now), first);
        assert_eq!(session.take_events().len(), 1);
    }

    #[test]
    fn each_player_receives_everyone_else_but_not_themself() {
        let mut session = Session::new();
        let now = Instant::now();
        for port in 0..3 {
            send(&mut session, client(port), &hello(), now);
            let marker = u8::try_from(port).unwrap_or(0) + 10;
            send(
                &mut session,
                client(port),
                &Packet::State {
                    sequence: 1,
                    state: state(marker),
                },
                now,
            );
        }

        assert_eq!(
            snapshot_for(&mut session, client(1), now),
            Some(Packet::Snapshot {
                tick: 1,
                present: 0b101,
                players: vec![update(0, 1, 10), update(2, 1, 12)]
            })
        );
    }

    #[test]
    fn players_elsewhere_are_sent_now_and_then_but_always_listed_as_present() {
        let now = Instant::now();
        let mut session = Session::new();
        // Player 0 in level 16, player 1 beside it, player 2 in level 17.
        for (port, level) in [(0, 16), (1, 16), (2, 17)] {
            send(&mut session, client(port), &hello(), now);
            let mut here = state(port.try_into().unwrap_or(0));
            here[3] = level;
            let packet = Packet::State {
                sequence: 1,
                state: here,
            };
            send(&mut session, client(port), &packet, now);
        }

        let mut near = 0;
        let mut far = 0;
        for _ in 0..FAR_UPDATE_TICKS * 3 {
            let snapshot = snapshot_for(&mut session, client(0), now);
            let Some(Packet::Snapshot {
                present, players, ..
            }) = snapshot
            else {
                continue;
            };
            assert_eq!(present, 0b110);
            near += players.iter().filter(|u| u.player == id(1)).count();
            far += players.iter().filter(|u| u.player == id(2)).count();
        }
        // The player beside it every tick, the one elsewhere once in every `FAR_UPDATE_TICKS`.
        let ticks = usize::try_from(FAR_UPDATE_TICKS * 3).unwrap_or(0);
        assert_eq!((near, far), (ticks, 3));
    }

    #[test]
    fn late_states_do_not_replace_newer_ones() {
        let mut session = Session::new();
        let now = Instant::now();
        send(&mut session, client(0), &hello(), now);
        send(&mut session, client(1), &hello(), now);
        let watching = Packet::State {
            sequence: 1,
            state: state(0),
        };
        send(&mut session, client(0), &watching, now);
        send(
            &mut session,
            client(1),
            &Packet::State {
                sequence: 5,
                state: state(5),
            },
            now,
        );
        send(
            &mut session,
            client(1),
            &Packet::State {
                sequence: 4,
                state: state(4),
            },
            now,
        );

        assert_eq!(
            snapshot_for(&mut session, client(0), now),
            Some(Packet::Snapshot {
                tick: 1,
                present: 0b10,
                players: vec![update(1, 5, 5)]
            })
        );
    }

    #[test]
    fn alive_keeps_the_last_state_and_counts_as_sent() {
        let mut session = Session::new();
        let start = Instant::now();
        send(&mut session, client(0), &hello(), start);
        send(&mut session, client(1), &hello(), start);
        // Player 0 is playing too, beside player 1, so it gets player 1's every state.
        let watching = Packet::State {
            sequence: 1,
            state: state(0),
        };
        send(&mut session, client(0), &watching, start);
        let first = Packet::State {
            sequence: 1,
            state: state(1),
        };
        let between = Packet::Alive {
            sequence: 2,
            away: false,
        };
        send(&mut session, client(1), &first, start);
        send(&mut session, client(1), &between, start);
        let third = Packet::State {
            sequence: 3,
            state: state(3),
        };
        send(&mut session, client(1), &third, start);

        let snapshot = snapshot_for(&mut session, client(0), start);
        assert_eq!(
            snapshot,
            Some(Packet::Snapshot {
                tick: 1,
                present: 0b10,
                players: vec![update(1, 3, 3)]
            })
        );
        session.take_events();
        let end = start + REPORT_INTERVAL;
        let paused = Packet::Alive {
            sequence: 4,
            away: false,
        };
        send(&mut session, client(1), &paused, end);
        session.tick(end);
        let missing = session.take_events().iter().find_map(|event| match event {
            Event::Link(player, report) if *player == id(1) => Some(report.losses.missing),
            _ => None,
        });
        assert_eq!(missing, Some(0));
    }

    /// A paused game's Mario stands where he was for the others. One whose game is at a
    /// menu, or has stopped for good, as after a crash, is shown to nobody: he stood in the
    /// others' games for as long as that game stayed open.
    #[test]
    fn a_player_whose_game_has_no_mario_to_show_is_shown_to_nobody() {
        let mut session = Session::new();
        let now = Instant::now();
        for port in 0..2 {
            send(&mut session, client(port), &hello(), now);
            let here = Packet::State {
                sequence: 1,
                state: state(1),
            };
            send(&mut session, client(port), &here, now);
        }
        let shown_to_0 = |session: &mut Session| match snapshot_for(session, client(0), now) {
            Some(Packet::Snapshot { present, .. }) => present,
            _ => 0,
        };

        let paused = Packet::Alive {
            sequence: 2,
            away: false,
        };
        send(&mut session, client(1), &paused, now);
        assert_eq!(shown_to_0(&mut session), 0b10, "paused: still shown");

        let away = Packet::Alive {
            sequence: 3,
            away: true,
        };
        send(&mut session, client(1), &away, now);
        assert_eq!(shown_to_0(&mut session), 0, "away: shown to nobody");
        assert!(session.is_player(client(1)), "and still in the session");

        // Back in a level, he is shown again.
        let back = Packet::State {
            sequence: 4,
            state: state(1),
        };
        send(&mut session, client(1), &back, now);
        assert_eq!(shown_to_0(&mut session), 0b10);
    }

    #[test]
    fn strangers_cannot_post_state_or_get_snapshots() {
        let mut session = Session::new();
        let now = Instant::now();
        send(&mut session, client(0), &hello(), now);
        send(
            &mut session,
            client(7),
            &Packet::State {
                sequence: 1,
                state: state(7),
            },
            now,
        );

        // The player alone is sent anything: the snapshot, with nobody in it, and the rules,
        // the game played, none, and the timer, begun as they joined, which a player is sent
        // as they join.
        assert_eq!(
            session.tick(now),
            vec![
                (
                    client(0),
                    Packet::Snapshot {
                        tick: 1,
                        present: 0,
                        players: vec![]
                    }
                ),
                (client(0), Packet::Rules(b3313_protocol::Rules::ALLOWED)),
                (client(0), Packet::Mode(None)),
                (
                    client(0),
                    Packet::Timer(b3313_protocol::Timer {
                        running: true,
                        ..b3313_protocol::Timer::default()
                    })
                ),
            ]
        );
    }

    #[test]
    fn bye_and_silence_both_remove_a_player_and_free_their_number() {
        let mut session = Session::new();
        let start = Instant::now();
        send(&mut session, client(0), &hello(), start);
        send(&mut session, client(1), &hello(), start);
        send(&mut session, client(0), &GONE, start);

        // Player 0 left; player 1 stays quiet past the timeout.
        let later = start + Config::default().player_timeout + Duration::from_millis(1);
        assert_eq!(session.tick(later), vec![]);
        assert_eq!(
            session.take_events(),
            vec![
                Event::Joined(id(0), client(0)),
                Event::Joined(id(1), client(1)),
                Event::Left(id(0)),
                Event::TimedOut(id(1)),
            ]
        );
        assert_eq!(
            welcomed(send(&mut session, client(5), &hello(), later)),
            Some(id(0))
        );
    }

    #[test]
    fn players_get_pongs_and_strangers_do_not() {
        let mut session = Session::new();
        let now = Instant::now();
        send(&mut session, client(0), &hello(), now);

        let ping = Packet::Ping { id: 7 };
        assert_eq!(
            send(&mut session, client(0), &ping, now),
            Some(Packet::Pong { id: 7 })
        );
        assert_eq!(send(&mut session, client(1), &ping, now), None);
    }

    #[test]
    fn each_link_and_the_ticks_are_reported_once_per_interval() {
        let mut session = Session::new();
        let start = Instant::now();
        send(&mut session, client(0), &hello(), start);
        for sequence in [1, 2, 4] {
            let packet = Packet::State {
                sequence,
                state: state(1),
            };
            send(&mut session, client(0), &packet, start);
        }
        session.record_sent(client(0), 100);
        session.record_sent(client(9), 100);
        // The gate counts datagrams as they came over the wire.
        for _ in 0..4 {
            session.record_received(client(0), 60);
        }
        session.record_received(client(9), 60);
        session.tick(start);
        session.record_tick_time(Duration::from_millis(1), Duration::from_millis(5));
        session.take_events();

        let end = start + REPORT_INTERVAL;
        let paused = Packet::Alive {
            sequence: 5,
            away: false,
        };
        send(&mut session, client(0), &paused, end);
        session.tick(end);
        let events = session.take_events();

        let link = events.iter().find_map(|event| match event {
            Event::Link(player, report) if *player == id(0) => Some(**report),
            _ => None,
        });
        // Only player 0's datagrams count; a stranger's are nobody's.
        let counts = link.map(|r| (r.received.bytes, r.losses.missing, r.sent.bytes));
        assert_eq!(counts, Some((240, 1, 100)));
        let ticks = events.iter().find_map(|event| match event {
            Event::Ticks(report) => Some(*report),
            _ => None,
        });
        assert_eq!(
            ticks.map(|t| (t.took.count, t.took.max, t.late.max)),
            Some((1, Duration::from_millis(5), Duration::from_millis(1)))
        );
        session.tick(end + TICK_INTERVAL);
        assert_eq!(session.take_events(), []);
    }

    /// A state in area 1 of `level`, at `x` along one axis.
    fn standing(level: u8, x: f32) -> PlayerState {
        let mut state = [0; PLAYER_STATE_SIZE];
        state[..4].copy_from_slice(&[1, 1, 0, level]);
        state[4..8].copy_from_slice(&x.to_be_bytes());
        state
    }

    /// Players 0 and 1, both playing in level 16, `apart` units from each other.
    fn two_players(apart: f32, now: Instant) -> Session {
        let mut session = Session::new();
        for (port, x) in [(0, 0.0), (1, apart)] {
            send(&mut session, client(port), &hello(), now);
            let state = Packet::State {
                sequence: 1,
                state: standing(16, x),
            };
            send(&mut session, client(port), &state, now);
        }
        session
    }

    fn punch(target: u8, id: u16) -> Hit {
        Hit {
            target: self::id(target),
            kind: HitKind::Punch,
            id,
        }
    }

    /// The hurts each tick sends to `who`, over `ticks` ticks.
    fn hurts_for(session: &mut Session, who: SocketAddr, ticks: usize, now: Instant) -> Vec<u16> {
        (0..ticks)
            .flat_map(|_| session.tick(now))
            .filter(|(address, _)| *address == who)
            .filter_map(|(_, packet)| match packet {
                Packet::Hurts(hurts) => Some(hurts),
                _ => None,
            })
            .flatten()
            .map(|hurt| hurt.id)
            .collect()
    }

    /// Has the bridge at `port` acknowledge the events of `stream` up to number `id`.
    fn acknowledge(session: &mut Session, port: u16, stream: Stream, id: u16, now: Instant) {
        let acks = Packet::Acks(vec![Ack { stream, id }]);
        send(session, client(port), &acks, now);
    }

    #[test]
    fn an_accepted_hit_goes_to_its_target_until_acknowledged_and_repeats_count_once() {
        let now = Instant::now();
        let mut session = two_players(100.0, now);
        session.take_events();
        let hits = Packet::Hits(vec![punch(1, 7)]);
        // The attacker's bridge is told the hit arrived, so it stops repeating it.
        let taken = Packet::Acks(vec![Ack {
            stream: Stream::Attacks,
            id: 7,
        }]);
        assert_eq!(
            send(&mut session, client(0), &hits, now),
            Some(taken.clone())
        );
        // The same hit again, as the attacker's bridge repeats it until it hears that.
        assert_eq!(send(&mut session, client(0), &hits, now), Some(taken));

        // Every tick, until the target's bridge says it has it.
        assert_eq!(hurts_for(&mut session, client(1), 5, now), [0; 5]);
        acknowledge(&mut session, 1, Stream::Attacks, 0, now);
        assert_eq!(hurts_for(&mut session, client(1), 5, now), [0_u16; 0]);
        assert_eq!(hurts_for(&mut session, client(0), 5, now), [0_u16; 0]);
        assert_eq!(
            session.take_events(),
            [Event::Hit {
                attacker: id(0),
                target: id(1),
                kind: HitKind::Punch
            }]
        );
    }

    fn punch_from_0(session: &mut Session, target: u8, id: u16, now: Instant) {
        let hits = Packet::Hits(vec![punch(target, id)]);
        send(session, client(0), &hits, now);
    }

    fn rejection(session: &mut Session) -> Option<HitRejection> {
        let events = session.take_events();
        events.into_iter().find_map(|event| match event {
            Event::HitRejected { reason, .. } => Some(reason),
            _ => None,
        })
    }

    /// A hurt not yet delivered when its attacker leaves would name whoever takes their number.
    #[test]
    fn a_hurt_goes_with_an_attacker_who_leaves() {
        let now = Instant::now();
        let mut session = two_players(100.0, now);
        punch_from_0(&mut session, 1, 0, now);
        assert_eq!(hurts_for(&mut session, client(1), 1, now).len(), 1);
        // Gone before player 1's bridge said it had it.
        send(&mut session, client(0), &GONE, now);
        assert_eq!(hurts_for(&mut session, client(1), 3, now), []);
    }

    #[test]
    fn hits_out_of_reach_or_on_nobody_are_rejected() {
        let now = Instant::now();
        let mut far = two_players(Config::default().max_hit_distance + 1.0, now);
        far.take_events();
        punch_from_0(&mut far, 1, 1, now);
        assert_eq!(rejection(&mut far), Some(HitRejection::OutOfReach));

        let mut session = two_players(100.0, now);
        let elsewhere = Packet::State {
            sequence: 2,
            state: standing(17, 100.0),
        };
        send(&mut session, client(1), &elsewhere, now);
        session.take_events();
        punch_from_0(&mut session, 1, 1, now);
        assert_eq!(rejection(&mut session), Some(HitRejection::OutOfReach));

        // Each after the log has room for another line about this player.
        let mut later = now;
        for (target, id) in [(0, 2), (5, 3)] {
            later += LOG_INTERVAL;
            punch_from_0(&mut session, target, id, later);
            assert_eq!(rejection(&mut session), Some(HitRejection::NoSuchTarget));
        }

        let broken = Packet::State {
            sequence: 3,
            state: standing(16, f32::NAN),
        };
        later += LOG_INTERVAL;
        send(&mut session, client(1), &broken, later);
        punch_from_0(&mut session, 1, 4, later);
        assert_eq!(rejection(&mut session), Some(HitRejection::OutOfReach));
        assert_eq!(hurts_for(&mut session, client(1), 5, later), [0_u16; 0]);
    }

    #[test]
    fn rejected_hits_and_refused_progress_do_not_fill_the_log() {
        let now = Instant::now();
        let mut session = two_players(Config::default().max_hit_distance + 1.0, now);
        session.take_events();

        for id in 1..=20 {
            punch_from_0(&mut session, 1, id, now);
        }
        // More than the allowance holds, reported again and again as a bridge does.
        let everything = Packet::Progress(Box::new(Progress::from_bytes([0xFF; PROGRESS_SIZE])));
        for _ in 0..20 {
            send(&mut session, client(0), &everything, now);
        }

        let events = session.take_events();
        let hits = events
            .iter()
            .filter(|event| matches!(event, Event::HitRejected { .. }));
        let refusals = events
            .iter()
            .filter(|event| matches!(event, Event::ProgressRefused(..)));
        assert_eq!((hits.count(), refusals.count()), (1, 1));
    }

    #[test]
    fn a_player_whose_game_is_paused_cannot_be_hit_until_it_goes_on() {
        let now = Instant::now();
        let mut session = two_players(100.0, now);
        session.take_events();

        // Player 1's bridge sends no state while their game is paused; player 0's goes on.
        let paused = now + super::RUNNING_WITHIN;
        let still_here = Packet::State {
            sequence: 2,
            state: standing(16, 0.0),
        };
        send(&mut session, client(0), &still_here, paused);
        punch_from_0(&mut session, 1, 1, paused);
        assert_eq!(rejection(&mut session), Some(HitRejection::Paused));
        assert_eq!(hurts_for(&mut session, client(1), 5, paused), [0_u16; 0]);

        // On again, they can be hit as before.
        let resumed = Packet::State {
            sequence: 2,
            state: standing(16, 100.0),
        };
        send(&mut session, client(1), &resumed, paused);
        punch_from_0(&mut session, 1, 2, paused);
        assert_eq!(rejection(&mut session), None);
    }

    #[test]
    fn a_player_who_has_not_played_cannot_hit_or_be_hit() {
        let now = Instant::now();
        let mut session = Session::new();
        send(&mut session, client(0), &hello(), now);
        send(&mut session, client(1), &hello(), now);
        session.take_events();
        punch_from_0(&mut session, 1, 1, now);
        assert_eq!(rejection(&mut session), Some(HitRejection::NotPlaying));
    }

    /// With hits turned off, the server itself lets none land and fills no log with them, and
    /// they land again once allowed.
    #[test]
    fn with_hits_turned_off_none_lands_until_they_are_allowed_again() {
        use b3313_protocol::Rule;
        let now = Instant::now();
        let mut session = two_players(100.0, now);
        assert_eq!(session.set_rule(Rule::Hits, false, None), Ok(()));
        session.take_events();
        punch_from_0(&mut session, 1, 1, now);
        assert_eq!(hurts_for(&mut session, client(1), 3, now), [0_u16; 0]);
        let events = session.take_events();
        let of_hits =
            |event: &Event| matches!(event, Event::Hit { .. } | Event::HitRejected { .. });
        assert!(!events.iter().any(of_hits), "{events:?}");

        assert_eq!(session.set_rule(Rule::Hits, true, None), Ok(()));
        punch_from_0(&mut session, 1, 2, now);
        assert_eq!(hurts_for(&mut session, client(1), 1, now), [0]);
    }

    #[test]
    fn a_jump_over_the_allowance_is_held_back_and_flagged() {
        let now = Instant::now();
        let config = Config {
            jumps_per_minute: 1,
            ..Config::default()
        };
        let mut session = Session::with_config(config);
        for port in [0, 1] {
            send(&mut session, client(port), &hello(), now);
        }
        move_to(&mut session, 0, 1, 0.0, now);
        move_to(&mut session, 1, 1, 0.0, now);
        move_to(&mut session, 1, 2, 5000.0, now); // Allowed: the first jump this minute.
        session.take_events();

        move_to(&mut session, 1, 3, 0.0, now); // Over the allowance.
        let flagged = session.take_events().into_iter().any(|event| {
            matches!(event, Event::Flagged(player, Verdict::Refused { .. }) if player == id(1))
        });
        assert!(flagged, "the refused jump should be flagged");
        // Player 0 still sees player 1 where the last allowed state put them.
        assert_eq!(sequence_seen(&mut session, now), Some(2));

        move_to(&mut session, 1, 4, 5000.0 + 33.0, now); // Running on from there: passed on.
        assert_eq!(sequence_seen(&mut session, now), Some(4));
    }

    fn move_to(session: &mut Session, port: u16, sequence: u32, x: f32, now: Instant) {
        let state = Packet::State {
            sequence,
            state: standing(16, x),
        };
        send(session, client(port), &state, now);
    }

    /// The sequence of player 1's state in player 0's next snapshot.
    fn sequence_seen(session: &mut Session, now: Instant) -> Option<u32> {
        match snapshot_for(session, client(0), now)? {
            Packet::Snapshot { players, .. } => players.first().map(|update| update.sequence),
            _ => None,
        }
    }

    #[test]
    fn hits_faster_than_any_attack_are_rejected() {
        let start = Instant::now();
        let mut session = two_players(100.0, start);
        punch_from_0(&mut session, 1, 1, start);
        session.take_events();

        let interval = Config::default().min_hit_interval;
        let soon = start + interval / 2;
        punch_from_0(&mut session, 1, 2, soon);
        assert_eq!(rejection(&mut session), Some(HitRejection::TooSoon));

        let later = start + interval;
        punch_from_0(&mut session, 1, 3, later);
        assert_eq!(rejection(&mut session), None);
        // Both accepted hits wait for the next tick, and go out together.
        assert_eq!(hurts_for(&mut session, client(1), 1, later), [0, 1]);
    }

    #[test]
    fn object_states_pass_from_their_owner_to_the_others_in_its_area() {
        let mut session = Session::new();
        let now = Instant::now();
        for port in 0..2 {
            send(&mut session, client(port), &hello(), now);
            let playing = Packet::State {
                sequence: 1,
                state: state(0),
            };
            send(&mut session, client(port), &playing, now);
        }
        // Nobody has reported positions yet, so player 0, there first, owns every object.
        session.tick(now);
        let mut object = [0; OBJECT_STATE_SIZE];
        object[1] = 5;
        let report = Packet::Objects {
            level: 16,
            area: 1,
            sequence: 1,
            gone: ObjectSet::default(),
            gone_children: vec![],
            states: vec![object],
        };
        send(&mut session, client(1), &report, now);
        // Who received how many object states in one tick.
        let states_sent = |session: &mut Session| -> Vec<(SocketAddr, usize)> {
            let outgoing = session.tick(now).into_iter();
            outgoing
                .filter_map(|(address, packet)| match packet {
                    Packet::ObjectUpdates { states, .. } if !states.is_empty() => {
                        Some((address, states.len()))
                    }
                    _ => None,
                })
                .collect()
        };
        assert_eq!(states_sent(&mut session), []);

        send(&mut session, client(0), &report, now);
        assert_eq!(states_sent(&mut session), [(client(1), 1)]);

        // An earlier report that the network delivers late is not news.
        let late = Packet::Objects {
            level: 16,
            area: 1,
            sequence: 0,
            gone: ObjectSet::default(),
            gone_children: vec![],
            states: vec![object],
        };
        send(&mut session, client(0), &late, now);
        assert_eq!(states_sent(&mut session), []);

        // More news than a packet holds, none of it sent before: it goes in more packets in
        // the same tick, rather than a packet's worth a tick.
        let full = u8::try_from(b3313_protocol::MAX_OBJECTS_PER_PACKET).unwrap_or(0);
        for (sequence, first) in [(2, 10), (3, 10 + full)] {
            let states = (first..first + full)
                .map(|number| {
                    let mut object = [0; OBJECT_STATE_SIZE];
                    object[1] = number;
                    object
                })
                .collect();
            let report = Packet::Objects {
                level: 16,
                area: 1,
                sequence,
                gone: ObjectSet::default(),
                gone_children: vec![],
                states,
            };
            send(&mut session, client(0), &report, now);
        }
        let each = usize::from(full);
        assert_eq!(
            states_sent(&mut session),
            [(client(1), each), (client(1), each)]
        );
    }

    #[test]
    fn a_touch_makes_a_nearby_player_the_objects_owner() {
        let mut session = Session::new();
        let now = Instant::now();
        for port in 0..2 {
            send(&mut session, client(port), &hello(), now);
            let playing = Packet::State {
                sequence: 1,
                state: state(0),
            };
            send(&mut session, client(port), &playing, now);
        }
        session.tick(now);
        // Player 0 owns object 5 and reports it at the origin, where both players stand.
        let mut object = [0; OBJECT_STATE_SIZE];
        object[1] = 5;
        let report = Packet::Objects {
            level: 16,
            area: 1,
            sequence: 1,
            gone: ObjectSet::default(),
            gone_children: vec![],
            states: vec![object],
        };
        send(&mut session, client(0), &report, now);
        session.tick(now);
        let touch = |object: u16, id: u16| Interaction {
            level: 16,
            area: 1,
            object,
            status: 0xC001,
            id,
        };
        // Which player the server's next word on ownership gives `object` to.
        let owner_of = |session: &mut Session, object: u16| -> Option<SocketAddr> {
            let outgoing = session.tick(now).into_iter();
            let mut owners = outgoing.filter_map(|(address, packet)| match packet {
                Packet::ObjectUpdates { owned, .. } if owned.contains(object) => Some(address),
                _ => None,
            });
            owners.next()
        };
        // A touch on an object nobody has reported changes nothing: player 0 runs it still.
        let unreported = Packet::Interactions(vec![touch(6, 0)]);
        send(&mut session, client(1), &unreported, now);
        // Every packet is acknowledged, so the bridge stops repeating it.
        let taken = |id: u16| {
            Some(Packet::Acks(vec![Ack {
                stream: Stream::Interactions,
                id,
            }]))
        };
        let claim = Packet::Interactions(vec![touch(5, 1)]);
        assert_eq!(send(&mut session, client(1), &claim, now), taken(1));
        // Player 1 attacked object 5, beside it: it is theirs from the next tick.
        assert_eq!(owner_of(&mut session, 5), Some(client(1)));
        assert_eq!(owner_of(&mut session, 6), None);

        // Far from the object, player 0's touch does not take it back.
        let mut far = state(0);
        far[4..8].copy_from_slice(&(2.0 * INTERACTION_REACH).to_be_bytes());
        let away = Packet::State {
            sequence: 2,
            state: far,
        };
        send(&mut session, client(0), &away, now);
        // Player 1's game reports it now, so the server knows where it is.
        send(&mut session, client(1), &report, now);
        let from_afar = Packet::Interactions(vec![touch(5, 0)]);
        send(&mut session, client(0), &from_afar, now);
        assert_eq!(owner_of(&mut session, 5), None);
        let near = Packet::State {
            sequence: 3,
            state: state(0),
        };
        send(&mut session, client(0), &near, now);
        let hit_back = Packet::Interactions(vec![touch(5, 1)]);
        send(&mut session, client(0), &hit_back, now);
        assert_eq!(owner_of(&mut session, 5), Some(client(0)));
    }

    #[test]
    fn progress_one_player_gets_goes_to_everyone_once() {
        let mut session = Session::new();
        let now = Instant::now();
        for port in 0..2 {
            send(&mut session, client(port), &hello(), now);
        }
        let progress_sent = |session: &mut Session| -> Vec<SocketAddr> {
            let outgoing = session.tick(now).into_iter();
            outgoing
                .filter(|(_, packet)| matches!(packet, Packet::SessionProgress(_)))
                .map(|(address, _)| address)
                .collect()
        };
        // Nothing to share yet.
        assert_eq!(progress_sent(&mut session), []);

        let mut star = [0; PROGRESS_SIZE];
        star[4] = 1;
        let report = Packet::Progress(Box::new(Progress::from_bytes(star)));
        send(&mut session, client(1), &report, now);
        let events = session.take_events();
        assert!(events.contains(&Event::ProgressAdded(id(1), 1)));
        assert_eq!(progress_sent(&mut session), [client(0), client(1)]);
        assert_eq!(progress_sent(&mut session), []);
    }

    /// Shared progress can never be taken back, so leaving and joining again is no way to a
    /// full allowance.
    #[test]
    fn joining_again_does_not_fill_the_progress_allowance() {
        let mut session = Session::new();
        let now = Instant::now();
        send(&mut session, client(0), &hello(), now);
        send(&mut session, client(1), &hello(), now);
        let everything = Packet::Progress(Box::new(Progress::from_bytes([0xFF; PROGRESS_SIZE])));
        let added = |session: &mut Session| -> u32 {
            let events = session.take_events().into_iter();
            events
                .filter_map(|event| match event {
                    Event::ProgressAdded(_, count) => Some(count),
                    _ => None,
                })
                .sum()
        };
        send(&mut session, client(1), &everything, now);
        assert!(added(&mut session) > 0);

        // Gone, and back at once from the same address and another port.
        send(&mut session, client(1), &GONE, now);
        let again = SocketAddr::from((client(1).ip(), 9000));
        send(&mut session, again, &hello(), now);
        session.take_events();
        send(&mut session, again, &everything, now);
        assert_eq!(added(&mut session), 0);

        // Nor by a second connection from there while the first is still in.
        let also = SocketAddr::from((client(1).ip(), 9001));
        let welcomed = send(&mut session, also, &hello(), now);
        assert!(
            matches!(welcomed, Some(Packet::Welcome { .. })),
            "{welcomed:?}"
        );
        session.take_events();
        send(&mut session, also, &everything, now);
        assert_eq!(added(&mut session), 0);

        // Nor by another address of the IPv6 network one machine holds.
        let of_network = |host: u16| {
            let ip = std::net::Ipv6Addr::new(0x2001, 0xdb8, 0, 7, 0, 0, 0, host);
            SocketAddr::from((ip, 4000))
        };
        let mut fresh = Session::new();
        send(&mut fresh, of_network(1), &hello(), now);
        send(&mut fresh, of_network(1), &everything, now);
        assert!(added(&mut fresh) > 0);
        send(&mut fresh, of_network(2), &hello(), now);
        fresh.take_events();
        send(&mut fresh, of_network(2), &everything, now);
        assert_eq!(added(&mut fresh), 0);
    }

    /// Coins shared count for everyone at once, so leaving and joining again is no way to a
    /// full coin allowance either.
    #[test]
    fn joining_again_does_not_fill_the_coin_allowance() {
        let mut session = Session::new();
        let now = Instant::now();
        let playing = Packet::State {
            sequence: 1,
            state: state(0),
        };
        let coins = |count: u16| {
            let coin = |id| Coin {
                level: 16,
                area: 1,
                name: 0,
                value: 1,
                id,
            };
            Packet::Coins((0..count).map(coin).collect())
        };
        let refused = |session: &mut Session| {
            let events = session.take_events();
            events
                .iter()
                .any(|event| matches!(event, Event::CoinsRefused(_)))
        };
        send(&mut session, client(0), &hello(), now);
        send(&mut session, client(1), &hello(), now);
        send(&mut session, client(1), &playing, now);
        // A whole allowance's worth at once.
        send(&mut session, client(1), &coins(40), now);
        assert!(!refused(&mut session));

        // Gone, and back at once from the same address and another port.
        send(&mut session, client(1), &GONE, now);
        let again = SocketAddr::from((client(1).ip(), 9000));
        send(&mut session, again, &hello(), now);
        send(&mut session, again, &playing, now);
        send(&mut session, again, &coins(1), now);
        assert!(refused(&mut session));
    }

    /// A session with a host password, and players 0, 1 and 2 called Mario, Luigi and Peach;
    /// Mario's bridge knows the password.
    fn named_session(now: Instant) -> Session {
        let mut session = Session::with_config(Config {
            host_password: "my own".to_owned(),
            ..Config::default()
        });
        for (port, name) in [(0, "Mario"), (1, "Luigi"), (2, "Peach")] {
            send(&mut session, client(port), &hello(), now);
            let introduce = Packet::Introduce {
                name: Name::new(name),
                // Peach comes already dressed; the others take what their numbers give.
                outfit: Outfit::named("pink").filter(|_| port == 2),
                host_password: if port == 0 { "my own" } else { "" }.to_owned(),
                returning: None,
            };
            send(&mut session, client(port), &introduce, now);
        }
        session
    }

    /// Has the player at `port` say `text`, under a new id each time.
    fn say(session: &mut Session, port: u16, id: u16, text: &str, now: Instant) {
        let text = Message::new(text).unwrap_or_else(|| unreachable!("the test's text"));
        send(session, client(port), &Packet::Say { id, text }, now);
    }

    /// One tick's chat lines for the player at `port`, as text, which their bridge then
    /// acknowledges.
    fn chat_for(session: &mut Session, port: u16, now: Instant) -> Vec<String> {
        chat_at(session, client(port), now)
    }

    /// As `chat_for`, for the player at `at`.
    fn chat_at(session: &mut Session, at: SocketAddr, now: Instant) -> Vec<String> {
        let outgoing = session.tick(now).into_iter();
        let lines: Vec<_> = outgoing
            .filter(|&(address, _)| address == at)
            .filter_map(|(_, packet)| match packet {
                Packet::Said(lines) => Some(lines),
                _ => None,
            })
            .flatten()
            .collect();
        if let Some(last) = lines.last() {
            let acks = Packet::Acks(vec![Ack {
                stream: Stream::Chat,
                id: last.id,
            }]);
            send(session, at, &acks, now);
        }
        let texts = lines.iter().map(|line| line.text.as_str().to_owned());
        texts.collect()
    }

    #[test]
    fn a_player_wears_what_they_brought_or_chose_and_everyone_is_told() {
        let now = Instant::now();
        let mut session = named_session(now);
        let worn = |session: &Session| -> Vec<&'static str> {
            let roster = session.roster();
            roster.iter().map(|entry| entry.outfit.name()).collect()
        };
        // By their numbers, but for Peach, who brought hers.
        assert_eq!(worn(&session), ["red", "green", "pink"]);
        chat_for(&mut session, 1, now);

        say(&mut session, 1, 1, "/color", now);
        let listed = chat_for(&mut session, 1, now).join(" ");
        assert!(
            listed.contains("red") && listed.contains("gray"),
            "{listed}"
        );
        say(&mut session, 1, 2, "/color plaid", now);
        assert!(
            chat_for(&mut session, 1, now)
                .join(" ")
                .contains("not a color")
        );
        assert_eq!(worn(&session), ["red", "green", "pink"]);

        // Two may wear the same; the roster that carries it goes to everyone again.
        say(&mut session, 1, 3, "/color Pink", now);
        assert_eq!(worn(&session), ["red", "pink", "pink"]);
        let sent = session.tick(now);
        let told = |port, wanted: fn(&Packet) -> bool| {
            sent.iter()
                .any(|(address, packet)| *address == client(port) && wanted(packet))
        };
        assert!(told(1, |packet| matches!(packet, Packet::Said(_))));
        assert!(told(0, |packet| matches!(packet, Packet::Roster(_))));
    }

    #[test]
    fn the_host_is_whoever_knows_the_host_password_and_a_wrong_one_is_flagged() {
        let now = Instant::now();
        let mut session = named_session(now);
        let roles: Vec<(u8, Role)> = session
            .roster()
            .iter()
            .map(|entry| (entry.player.get(), entry.role))
            .collect();
        assert_eq!(
            roles,
            [(0, Role::Host), (1, Role::Player), (2, Role::Player)]
        );
        session.take_events();

        send(&mut session, client(3), &hello(), now);
        let guess = Packet::Introduce {
            name: Name::new("Wario"),
            outfit: None,
            host_password: "a guess".to_owned(),
            returning: None,
        };
        send(&mut session, client(3), &guess, now);
        assert!(
            session
                .take_events()
                .contains(&Event::HostPasswordWrong(id(3)))
        );
        assert_eq!(
            session.roster().last().map(|entry| entry.role),
            Some(Role::Player)
        );
    }

    /// Has a player join from `port` as Wario, whose bridge knows the host password.
    fn join_knowing_the_host_password(session: &mut Session, port: u16, now: Instant) {
        send(session, client(port), &hello(), now);
        let introduce = Packet::Introduce {
            name: Name::new("Wario"),
            outfit: None,
            host_password: "my own".to_owned(),
            returning: None,
        };
        send(session, client(port), &introduce, now);
    }

    /// Who is the host, by name: everyone who is, so that two would show.
    fn hosts(session: &Session) -> Vec<String> {
        let roster = session.roster();
        let hosts = roster.iter().filter(|entry| entry.role == Role::Host);
        hosts.map(|entry| entry.name.as_str().to_owned()).collect()
    }

    #[test]
    fn a_host_who_is_heard_keeps_the_role_from_another_who_knows_the_password() {
        let now = Instant::now();
        let mut session = named_session(now);
        session.take_events();

        join_knowing_the_host_password(&mut session, 3, now);

        assert_eq!(hosts(&session), ["Mario"]);
        let events = session.take_events();
        assert!(
            events.contains(&Event::HostRefused(id(3), id(0))),
            "{events:?}"
        );
        let told = chat_for(&mut session, 3, now).join(" ");
        assert!(told.contains("Mario is the host"), "{told}");
    }

    /// The token the player at `port` was given, as their bridge has it from its Welcome,
    /// which a Hello sent again brings again.
    fn token_of(session: &mut Session, port: u16, now: Instant) -> Token {
        match send(session, client(port), &hello(), now) {
            Some(Packet::Welcome { token, .. }) => token,
            other => unreachable!("the player at {port} is not in: {other:?}"),
        }
    }

    /// Has a bridge join from `port` asking for `name`, showing `returning`, as one joining
    /// again does, and knowing the host password if `knows`.
    fn join_again(
        session: &mut Session,
        (port, name): (u16, &str),
        (returning, knows): (Option<Token>, bool),
        now: Instant,
    ) {
        join_again_at(session, (client(port), name), (returning, knows), now);
    }

    /// As `join_again`, from `at`.
    fn join_again_at(
        session: &mut Session,
        (at, name): (SocketAddr, &str),
        (returning, knows): (Option<Token>, bool),
        now: Instant,
    ) {
        send(session, at, &hello(), now);
        let introduce = Packet::Introduce {
            name: Name::new(name),
            outfit: None,
            host_password: if knows { "my own" } else { "" }.to_owned(),
            returning,
        };
        send(session, at, &introduce, now);
    }

    /// When a session loses everyone who was in `named_session` at `now`, who were last heard
    /// then: a moment past the timeout.
    fn all_lost(now: Instant) -> Instant {
        now + Config::default().player_timeout + Duration::from_millis(1)
    }

    /// When nothing is held any longer for those lost at `lost`.
    fn too_late(lost: Instant) -> Instant {
        lost + REJOIN_WINDOW + Config::default().player_timeout + Duration::from_secs(1)
    }

    fn role_of(session: &Session, name: &str) -> Option<Role> {
        let roster = session.roster();
        let entry = roster.iter().find(|entry| entry.name.as_str() == name);
        entry.map(|entry| entry.role)
    }

    #[test]
    fn players_lost_and_back_with_their_tokens_have_their_names_and_roles_from_anywhere() {
        let now = Instant::now();
        let mut session = named_session(now);
        say(&mut session, 0, 0, "/mod Luigi", now);
        let mario = token_of(&mut session, 0, now);
        let luigi = token_of(&mut session, 1, now);

        let lost = all_lost(now);
        session.tick(lost);
        assert_eq!(session.players(), []);
        session.take_events();

        // Back from addresses of their own, as after a router gave them others, and asking
        // for other names: the token is who they are, and the host password is not needed.
        join_again(&mut session, (10, "Somebody"), (Some(mario), false), lost);
        join_again(&mut session, (11, "Luigi"), (Some(luigi), false), lost);

        assert_eq!(names(&session), ["Mario", "Luigi"]);
        assert_eq!(hosts(&session), ["Mario"]);
        assert_eq!(role_of(&session, "Luigi"), Some(Role::Moderator));
        let events = session.take_events();
        assert!(events.contains(&Event::RoleChanged(id(0), Role::Host)));
        assert!(events.contains(&Event::RoleChanged(id(1), Role::Moderator)));
    }

    /// A bridge that joined again and lost the server before its roster said it was in cannot
    /// know whether its token was taken: it shows the one it came back with, which still works.
    #[test]
    fn a_player_lost_twice_comes_back_with_either_token() {
        let now = Instant::now();
        let (lost, lost_again) = (all_lost(now), all_lost(all_lost(now)));
        for shows_the_second in [false, true] {
            let mut session = named_session(now);
            let mario = token_of(&mut session, 0, now);
            session.tick(lost);
            join_again(&mut session, (10, "Mario"), (Some(mario), false), lost);
            let second = token_of(&mut session, 10, lost);
            session.tick(lost_again);

            let shown = Some(if shows_the_second { second } else { mario });
            join_again(&mut session, (11, "Luigi"), (shown, false), lost_again);
            assert_eq!(hosts(&session), ["Mario"], "{shows_the_second}");
        }
    }

    #[test]
    fn a_player_back_before_they_timed_out_takes_the_place_of_the_connection_they_lost() {
        let now = Instant::now();
        let mut session = named_session(now);
        let mario = token_of(&mut session, 0, now);
        session.take_events();

        // Silent, and not yet given up: the connection is gone, and the server cannot tell.
        let later = now + Duration::from_secs(3);
        join_again(&mut session, (10, "Mario"), (Some(mario), true), later);

        assert!(!session.is_player(client(0)) && session.is_player(client(10)));
        assert_eq!(names(&session), ["Luigi", "Peach", "Mario"]);
        assert_eq!(hosts(&session), ["Mario"]);
        assert!(session.take_events().contains(&Event::TimedOut(id(0))));
    }

    /// The lines a player is told, with every number taken out, so that two players told the
    /// same of names numbered apart can be compared.
    fn told_without_numbers(session: &mut Session, port: u16, now: Instant) -> Vec<String> {
        let told = chat_for(session, port, now).into_iter();
        let without = told.map(|line| line.replace(|letter: char| letter.is_ascii_digit(), ""));
        without.collect()
    }

    #[test]
    fn nobody_without_the_token_takes_the_name_or_role_of_a_player_who_may_come_back() {
        let now = Instant::now();
        let mut session = named_session(now);
        let mario = token_of(&mut session, 0, now);

        // Mario has gone silent, and someone else who knows the host password asks for his name.
        let silent = now + Duration::from_secs(3);
        join_again(&mut session, (3, "Mario"), (None, true), silent);
        assert!(session.is_player(client(0)), "removed for another");
        assert_eq!(names(&session), ["Mario", "Luigi", "Peach", "Mario 2"]);
        assert_eq!(hosts(&session), ["Mario"]);
        let told = chat_for(&mut session, 3, silent).join(" ");
        assert!(told.contains("Mario is the host"), "{told}");

        // Mario is given up, and his name and role are kept for him: two more ask for them,
        // one with a token that is not his. Each is told just what the other is.
        let lost = all_lost(now);
        session.tick(lost);
        join_again(&mut session, (4, "mario"), (None, true), lost);
        let without = told_without_numbers(&mut session, 4, lost);
        let guessed = Token::generate().ok();
        join_again(&mut session, (5, "mario"), (guessed, true), lost);
        assert_eq!(told_without_numbers(&mut session, 5, lost), without);
        let told = without.join(" ");
        assert!(told.contains("Mario is the host"), "{told}");
        assert_eq!(hosts(&session), [""; 0]);
        for port in [4, 5] {
            let is_a_mario = |listed: &crate::Listed| {
                listed.address == client(port) && listed.name.starts_with("mario ")
            };
            let named = session.listing(lost).into_iter().find(is_a_mario);
            let is_player = named.is_some_and(|listed| listed.role == Role::Player);
            assert!(is_player, "{port}");
        }

        // And he has them back with his token.
        join_again(&mut session, (6, "Mario"), (Some(mario), false), lost);
        assert_eq!(hosts(&session), ["Mario"]);
        let all = names(&session);
        let marios = all.iter().filter(|name| *name == "Mario").count();
        assert_eq!(marios, 1, "{all:?}");
    }

    /// Another port at the IP address the player at `port` plays from, as a game started
    /// anew on the same computer is given.
    fn beside(port: u16) -> SocketAddr {
        SocketAddr::new(client(port).ip(), 40_000 + port)
    }

    /// A bridge that started anew, as after the panel or the emulator was restarted, has no
    /// token. From the IP address its player was lost from, asking for the player's name, it
    /// has the name back; a role only as anyone else would have it.
    #[test]
    fn a_player_back_without_the_token_from_the_same_address_has_their_name_back() {
        let now = Instant::now();
        let lost = all_lost(now);
        // The host, who knows the host password, and an ordinary player, who does not.
        let mut session = named_session(now);
        session.tick(lost);
        join_again_at(&mut session, (beside(0), "Mario"), (None, true), lost);
        join_again_at(&mut session, (beside(1), "luigi"), (None, false), lost);
        assert_eq!(names(&session), ["Mario", "luigi"]);
        assert_eq!(hosts(&session), ["Mario"]);

        // A token that is nobody's is as none.
        let mut session = named_session(now);
        session.tick(lost);
        let guessed = Token::generate().ok();
        join_again_at(&mut session, (beside(0), "Mario"), (guessed, true), lost);
        assert_eq!(names(&session), ["Mario"]);
        assert_eq!(hosts(&session), ["Mario"]);

        // Without the host password the name comes back, but not the role, which the
        // session gives as it gives an unheld one: to someone here who knows the password.
        let mut session = named_session(now);
        session.tick(lost);
        join_again_at(&mut session, (beside(0), "Mario"), (None, false), lost);
        assert_eq!(names(&session), ["Mario"]);
        assert_eq!(hosts(&session), [""; 0]);
        join_knowing_the_host_password(&mut session, 3, lost);
        assert_eq!(hosts(&session), ["Wario"]);
    }

    /// The token alone gives a moderator's role back: an address may be shared by others.
    #[test]
    fn a_moderator_back_without_the_token_has_their_name_and_is_told_the_role_is_not_back() {
        let now = Instant::now();
        let mut session = named_session(now);
        say(&mut session, 0, 0, "/mod Luigi", now);
        let lost = all_lost(now);
        send(&mut session, client(0), &Packet::Ping { id: 1 }, lost);
        session.tick(lost);
        session.take_events();

        join_again_at(&mut session, (beside(1), "Luigi"), (None, false), lost);
        assert_eq!(role_of(&session, "Luigi"), Some(Role::Player));
        let told = chat_at(&mut session, beside(1), lost).join(" ");
        assert!(told.contains("moderator"), "{told}");
        let events = session.take_events();
        assert!(
            !events.contains(&Event::RoleChanged(id(1), Role::Moderator)),
            "{events:?}"
        );
    }

    /// From anywhere else, a name kept is still kept from whoever has no token.
    #[test]
    fn a_name_kept_is_kept_from_another_address_without_the_token() {
        let now = Instant::now();
        let mut session = named_session(now);
        let lost = all_lost(now);
        session.tick(lost);
        // Peach's address, not Mario's.
        join_again_at(&mut session, (beside(2), "Mario"), (None, true), lost);
        assert_eq!(names(&session), ["Mario 2"]);
        assert_eq!(hosts(&session), [""; 0]);
    }

    #[test]
    fn a_token_of_a_player_removed_of_another_session_or_too_late_gives_nothing() {
        let now = Instant::now();
        let lost = all_lost(now);

        // Removed by the host: no way back to the role they had.
        let mut session = named_session(now);
        say(&mut session, 0, 0, "/mod Luigi", now);
        let luigi = token_of(&mut session, 1, now);
        session.kick(id(1), RemoveReason::Kicked);
        join_again(&mut session, (10, "Luigi"), (Some(luigi), false), now);
        assert_eq!(role_of(&session, "Luigi"), Some(Role::Player));

        // Another session's: its own Mario lost, a token of the first session's claims nothing.
        let mut other = named_session(now);
        let theirs = token_of(&mut session, 0, now);
        other.tick(lost);
        join_again(&mut other, (10, "Mario"), (Some(theirs), false), lost);
        assert_eq!(names(&other), ["Mario 2"]);
        assert_eq!(hosts(&other), [""; 0]);

        // Too late: what was kept for him is gone, and his name, being free, is all he gets.
        let mut session = named_session(now);
        let mario = token_of(&mut session, 0, now);
        let expired = too_late(lost);
        session.tick(lost);
        session.tick(expired);
        join_again(&mut session, (10, "Mario"), (Some(mario), false), expired);
        assert_eq!(names(&session), ["Mario"]);
        assert_eq!(hosts(&session), [""; 0]);
    }

    #[test]
    fn a_player_who_leaves_for_good_frees_their_name_and_role_at_once() {
        let now = Instant::now();
        let mut session = named_session(now);
        let peach = token_of(&mut session, 2, now);
        send(&mut session, client(0), &GONE, now);
        // Peach's bridge says it is coming back: lost, not gone, as the chat says.
        session.take_events();
        let returning = Packet::Bye { returning: true };
        send(&mut session, client(2), &returning, now);
        let lost = session.take_events();
        assert!(lost.contains(&Event::TimedOut(id(2))), "{lost:?}");

        join_knowing_the_host_password(&mut session, 3, now);
        join_again(&mut session, (4, "Peach"), (None, false), now);
        assert_eq!(hosts(&session), ["Wario"]);
        assert_eq!(names(&session), ["Wario", "Luigi", "Peach 2"]);

        join_again(&mut session, (5, "Peach"), (Some(peach), false), now);
        assert!(names(&session).contains(&"Peach".to_owned()));
    }

    #[test]
    fn a_host_who_may_come_back_comes_back_a_player_if_the_role_was_passed_on_meanwhile() {
        let now = Instant::now();
        let mut session = named_session(now);
        let mario = token_of(&mut session, 0, now);
        let lost = all_lost(now);
        // Luigi is still here as Mario is lost, and the server's owner makes him the host.
        send(&mut session, client(1), &Packet::Ping { id: 1 }, lost);
        session.tick(lost);
        assert_eq!(session.make_host(id(1)), Ok(()));

        join_again(&mut session, (10, "Mario"), (Some(mario), false), lost);
        assert_eq!(hosts(&session), ["Luigi"]);
        assert_eq!(role_of(&session, "Mario"), Some(Role::Player));
    }

    #[test]
    fn the_hosts_role_goes_to_one_who_knows_the_password_once_its_holder_cannot_come_back() {
        let now = Instant::now();
        let mut session = named_session(now);
        let later = now + Duration::from_secs(3);
        join_knowing_the_host_password(&mut session, 3, later);
        assert_eq!(hosts(&session), ["Mario"]);

        let lost = all_lost(now);
        session.tick(lost);
        assert_eq!(hosts(&session), [""; 0], "held for Mario");
        session.take_events();

        // Wario is still here when Mario can no longer come back.
        let expired = too_late(lost);
        send(&mut session, client(3), &Packet::Ping { id: 1 }, expired);
        session.tick(expired);
        assert_eq!(hosts(&session), ["Wario"]);
        assert!(
            session
                .take_events()
                .contains(&Event::RoleChanged(id(3), Role::Host))
        );
    }

    #[test]
    fn the_hosts_role_is_free_once_the_host_has_left() {
        let now = Instant::now();
        let mut session = named_session(now);
        session.kick(id(0), RemoveReason::Kicked);
        assert_eq!(hosts(&session), [""; 0]);

        join_knowing_the_host_password(&mut session, 3, now);

        assert_eq!(hosts(&session), ["Wario"]);
    }

    /// Has a player join from `port` asking to be called `name`.
    fn join_as(session: &mut Session, port: u16, name: &str, now: Instant) {
        send(session, client(port), &hello(), now);
        let introduce = Packet::Introduce {
            name: Name::new(name),
            outfit: None,
            host_password: String::new(),
            returning: None,
        };
        send(session, client(port), &introduce, now);
    }

    /// Everyone's name, in order of their numbers.
    fn names(session: &Session) -> Vec<String> {
        let roster = session.roster();
        let names = roster.iter().map(|entry| entry.name.as_str().to_owned());
        names.collect()
    }

    #[test]
    fn a_name_someone_here_has_gets_a_number_and_its_player_is_told_why() {
        let now = Instant::now();
        let mut session = named_session(now);

        join_as(&mut session, 3, "mario", now);

        assert_eq!(names(&session), ["Mario", "Luigi", "Peach", "mario 2"]);
        let told = chat_for(&mut session, 3, now).join(" ");
        assert!(
            told.contains("mario is taken, so you are mario 2. /name changes it."),
            "{told}"
        );
        // Nobody who got the name they asked for is told anything of the kind.
        assert!(!chat_for(&mut session, 1, now).join(" ").contains("taken"));
    }

    /// A server with no host password has no host until its owner names one: every bridge
    /// that knows none gives an empty one, which must match nothing.
    #[test]
    fn nobody_is_the_host_of_a_server_that_has_no_host_password() {
        let now = Instant::now();
        let mut session = Session::new();
        for port in 0..2 {
            send(&mut session, client(port), &hello(), now);
            let introduce = Packet::Introduce {
                name: None,
                outfit: None,
                host_password: String::new(),
                returning: None,
            };
            send(&mut session, client(port), &introduce, now);
        }

        let hosts = session
            .roster()
            .into_iter()
            .filter(|entry| entry.role == Role::Host);
        assert_eq!(hosts.count(), 0);
        let events = session.take_events();
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, Event::HostPasswordWrong(_)))
        );
    }

    /// Only a newcomer's first word on who they are frees a name: a player already in the
    /// session cannot have someone removed by saying their name over and over until they
    /// happen to be silent for a moment.
    #[test]
    fn a_player_already_named_cannot_remove_another_by_claiming_their_name() {
        let now = Instant::now();
        let mut session = named_session(now);
        session.take_events();
        let claim = Packet::Introduce {
            name: Name::new("Mario"),
            outfit: None,
            host_password: String::new(),
            returning: None,
        };

        let later = now + Duration::from_secs(3);
        send(&mut session, client(1), &claim, later);

        assert_eq!(names(&session), ["Mario", "Luigi", "Peach"]);
        assert_eq!(session.take_events(), []);
    }

    /// Named by the server for saying nothing, a player is no one's game come back: a late word
    /// from its bridge is a change of name like any, said to everyone, and removes nobody.
    #[test]
    fn a_player_named_for_saying_nothing_cannot_remove_another_by_claiming_their_name() {
        let now = Instant::now();
        let mut session = named_session(now);
        send(&mut session, client(3), &hello(), now);
        let later = now + Duration::from_secs(4);
        session.tick(later);
        assert_eq!(names(&session), ["Mario", "Luigi", "Peach", "Player 3"]);
        // Read by Luigi, whose acknowledging it says nothing of Mario: Mario stays silent.
        chat_for(&mut session, 1, later);

        let claim = Packet::Introduce {
            name: Name::new("Mario"),
            outfit: None,
            host_password: String::new(),
            returning: None,
        };
        send(&mut session, client(3), &claim, later);

        assert_eq!(names(&session), ["Mario", "Luigi", "Peach", "Mario 2"]);
        assert_eq!(
            chat_for(&mut session, 1, later),
            ["Player 3 is now Mario 2"]
        );
    }

    /// A ban is of an address, and shuts out everyone who plays from it.
    #[test]
    fn a_ban_in_the_chat_is_refused_if_it_would_shut_out_more_than_the_actor_may_remove() {
        let now = Instant::now();
        let mut session = named_session(now);
        let from_address_of = |port: u16| SocketAddr::from((client(port).ip(), 9000));
        // Daisy plays from the host's address, and Toad from Luigi's.
        for (address, name) in [(from_address_of(0), "Daisy"), (from_address_of(1), "Toad")] {
            send(&mut session, address, &hello(), now);
            let introduce = Packet::Introduce {
                name: Name::new(name),
                outfit: None,
                host_password: String::new(),
                returning: None,
            };
            send(&mut session, address, &introduce, now);
        }
        say(&mut session, 0, 0, "/mod Luigi", now);
        say(&mut session, 0, 1, "/mod Peach", now);
        chat_for(&mut session, 0, now);
        chat_for(&mut session, 2, now);

        // The host's own address, and a moderator's, which only the host may shut out.
        say(&mut session, 0, 2, "/ban Daisy", now);
        say(&mut session, 2, 0, "/ban Toad", now);
        assert_eq!(session.take_orders(), []);
        let told = chat_for(&mut session, 0, now).join(" ");
        assert!(told.contains("Daisy plays from your own address"), "{told}");
        let told = chat_for(&mut session, 2, now).join(" ");
        assert!(told.contains("the address Luigi does"), "{told}");

        // The host may: Luigi goes with Toad, which removing the player then sees to.
        say(&mut session, 0, 3, "/ban Toad", now);
        assert_eq!(session.take_orders(), [Command::Ban(id(4))]);

        // A removal is of the player it named. If they leave before it is carried out and a
        // newcomer has their number, the newcomer is not the one removed.
        say(&mut session, 0, 4, "/kick Toad", now);
        send(&mut session, from_address_of(1), &GONE, now);
        send(&mut session, client(7), &hello(), now);
        assert!(session.is_player(client(7)));
        assert_eq!(session.take_orders(), []);
        // And whoever asked is told so, not left to think it was done.
        let told = chat_for(&mut session, 0, now).join(" ");
        assert!(told.contains("nobody was removed"), "{told}");
    }

    #[test]
    fn a_player_takes_a_new_name_that_is_free_and_fit_and_not_too_often() {
        let now = Instant::now();
        let mut session = named_session(now);
        for port in 0..3 {
            chat_for(&mut session, port, now);
        }
        session.take_events();
        let told = |session: &mut Session, id: u16, line: &str| {
            say(session, 1, id, line, now);
            chat_for(session, 1, now).join(" ")
        };

        let renamed = told(&mut session, 0, "/name Wario");
        assert!(renamed.contains("Luigi is now Wario"), "{renamed}");
        assert_eq!(names(&session), ["Mario", "Wario", "Peach"]);
        let events = session.take_events();
        let named = Name::new("Wario").map(|name| Event::Named(id(1), name));
        assert!(named.is_some_and(|named| events.contains(&named)));
        // Everyone is told, by the name they knew.
        assert_eq!(chat_for(&mut session, 2, now), ["Luigi is now Wario"]);

        // Another's name in any case, one too long, and a change too soon are each refused.
        assert!(told(&mut session, 1, "/name mario").contains("mario is taken"));
        assert!(told(&mut session, 2, "/name Seventeen letters").contains("1 to 16"));
        assert!(told(&mut session, 3, "/name Waluigi").contains("Wait a moment"));
        assert!(told(&mut session, 4, "/name").contains("You are Wario"));
        assert_eq!(names(&session), ["Mario", "Wario", "Peach"]);

        say(&mut session, 1, 5, "/name Waluigi", now + RENAME_INTERVAL);
        assert_eq!(names(&session), ["Mario", "Waluigi", "Peach"]);
    }

    #[test]
    fn the_host_passes_the_role_on_and_its_powers_with_it() {
        let now = Instant::now();
        let mut session = named_session(now);
        for port in 0..3 {
            chat_for(&mut session, port, now);
        }
        session.take_events();

        // Not Luigi's to give, and not to oneself.
        say(&mut session, 1, 0, "/host Peach", now);
        say(&mut session, 0, 0, "/host Mario", now);
        assert_eq!(hosts(&session), ["Mario"]);
        let refused = chat_for(&mut session, 1, now).join(" ");
        assert!(refused.contains("Only the host can pass"), "{refused}");
        let refused = chat_for(&mut session, 0, now).join(" ");
        assert!(refused.contains("is the host already"), "{refused}");

        say(&mut session, 0, 1, "/host luigi", now);
        assert_eq!(hosts(&session), ["Luigi"]);
        let events = session.take_events();
        assert!(events.contains(&Event::RoleChanged(id(0), Role::Player)));
        assert!(events.contains(&Event::RoleChanged(id(1), Role::Host)));
        assert_eq!(chat_for(&mut session, 2, now), ["Luigi is now the host"]);

        // Mario can end nothing now, and Luigi can.
        say(&mut session, 0, 2, "/end", now);
        assert_eq!(session.take_orders(), []);
        say(&mut session, 1, 1, "/end", now);
        assert_eq!(session.take_orders(), [Command::End]);
    }

    #[test]
    fn the_servers_owner_names_the_host_and_there_is_still_one() {
        let now = Instant::now();
        let mut session = named_session(now);

        assert_eq!(session.make_host(id(2)), Ok(()));
        assert_eq!(hosts(&session), ["Peach"]);
        assert!(session.make_host(id(2)).is_err());
        assert!(session.make_host(id(9)).is_err());

        // And where nobody was the host, as on a server with no host password.
        session.kick(id(2), RemoveReason::Kicked);
        assert_eq!(session.make_host(id(1)), Ok(()));
        assert_eq!(hosts(&session), ["Luigi"]);
    }

    #[test]
    fn only_the_host_appoints_moderators_who_may_remove_players_but_not_each_other() {
        let now = Instant::now();
        let mut session = named_session(now);
        chat_for(&mut session, 1, now);

        // Luigi is nobody yet.
        say(&mut session, 1, 0, "/kick Peach", now);
        say(&mut session, 1, 1, "/mod Luigi", now);
        assert_eq!(session.take_orders(), []);
        let refused = chat_for(&mut session, 1, now);
        assert!(
            refused
                .iter()
                .any(|line| line.contains("Only the host and moderators"))
        );
        assert!(
            refused
                .iter()
                .any(|line| line.contains("Only the host can appoint"))
        );

        // The host makes him a moderator, by name in any case.
        say(&mut session, 0, 0, "/mod luigi", now);
        assert!(
            session
                .take_events()
                .contains(&Event::RoleChanged(id(1), Role::Moderator))
        );
        chat_for(&mut session, 1, now);
        say(&mut session, 1, 2, "/kick 2", now);
        say(&mut session, 1, 3, "/ban Mario", now);
        say(&mut session, 1, 4, "/kick Luigi", now);
        assert_eq!(session.take_orders(), [Command::Kick(id(2))]);
        // Told that Mario is the host, whom he cannot remove, and not that he is a moderator.
        let refused = chat_for(&mut session, 1, now);
        let says = |words: &str| refused.iter().any(|line| line.contains(words));
        assert!(says("remove the host"), "{refused:?}");
        assert!(!says("moderator"), "{refused:?}");

        // And the host may remove a moderator.
        say(&mut session, 0, 1, "/ban Luigi", now);
        assert_eq!(session.take_orders(), [Command::Ban(id(1))]);
    }

    #[test]
    fn what_the_servers_owner_says_is_marked_as_the_servers_and_not_the_hosts() {
        let now = Instant::now();
        let mut session = named_session(now);
        chat_for(&mut session, 1, now);
        session.take_events();

        // Mario is the host, a player. This is from outside the session, and says so.
        let Some(text) = Message::new("back in five") else {
            unreachable!("the test's message is not empty");
        };
        session.say_as_server(&text);

        assert_eq!(chat_for(&mut session, 1, now), ["[Server] back in five"]);
        let from_nobody = session
            .take_events()
            .iter()
            .any(|event| matches!(event, Event::Chat { from: None, name, .. } if name == "Server"));
        assert!(from_nobody);
    }

    #[test]
    fn only_the_host_ends_the_session_from_the_chat() {
        let now = Instant::now();
        let mut session = named_session(now);
        chat_for(&mut session, 0, now);
        chat_for(&mut session, 1, now);

        say(&mut session, 1, 0, "/end", now);
        assert_eq!(session.take_orders(), []);
        let refused = chat_for(&mut session, 1, now).join(" ");
        assert!(refused.contains("Only the host can end"), "{refused}");

        // The host's help names it, at the end of more lines than one packet holds, and the
        // host's word is an order to stop.
        say(&mut session, 0, 0, "/help", now);
        let help: Vec<String> = std::iter::from_fn(|| {
            let lines = chat_for(&mut session, 0, now);
            (!lines.is_empty()).then_some(lines)
        })
        .flatten()
        .collect();
        assert!(
            help.len() > b3313_protocol::MAX_LINES_PER_PACKET,
            "{help:?}"
        );
        assert!(help.join(" ").contains("/end"), "{help:?}");
        say(&mut session, 0, 1, "/end", now);
        assert_eq!(session.take_orders(), [Command::End]);
    }

    #[test]
    fn chat_reaches_everyone_and_a_removal_is_announced() {
        let now = Instant::now();
        let mut session = named_session(now);
        for port in 0..3 {
            chat_for(&mut session, port, now);
        }
        say(&mut session, 2, 0, "hello all", now);
        assert_eq!(chat_for(&mut session, 0, now), ["hello all"]);
        let events = session.take_events();
        let chat = events.iter().find_map(|event| match event {
            Event::Chat { from, name, text } => Some((*from, name.as_str(), text.as_str())),
            _ => None,
        });
        assert_eq!(chat, Some((Some(id(2)), "Peach", "hello all")));

        session.kick(id(2), RemoveReason::Banned);
        assert_eq!(chat_for(&mut session, 0, now), ["Peach was banned"]);
    }

    #[test]
    fn a_coin_counts_for_everyone_else_in_the_level_once() {
        let mut session = Session::new();
        let now = Instant::now();
        // Players 0 and 1 in level 16, player 2 in level 9.
        for (port, level) in [(0, 16), (1, 16), (2, 9)] {
            send(&mut session, client(port), &hello(), now);
            let mut here = state(0);
            here[2..4].copy_from_slice(&i16::to_be_bytes(level));
            let playing = Packet::State {
                sequence: 1,
                state: here,
            };
            send(&mut session, client(port), &playing, now);
        }
        let coin = Coin {
            level: 16,
            area: 1,
            name: 7,
            value: 1,
            id: 0,
        };
        let collected = Packet::Coins(vec![coin]);
        send(&mut session, client(0), &collected, now);
        // A repeat of the same coin is dropped.
        send(&mut session, client(0), &collected, now);
        let coins_sent = |session: &mut Session| -> Vec<(SocketAddr, usize)> {
            let outgoing = session.tick(now).into_iter();
            outgoing
                .filter_map(|(address, packet)| match packet {
                    Packet::CoinsCollected(coins) => Some((address, coins.len())),
                    _ => None,
                })
                .collect()
        };
        // Every tick, until player 1's bridge says it has it.
        for _ in 0..5 {
            assert_eq!(coins_sent(&mut session), [(client(1), 1)]);
        }
        acknowledge(&mut session, 1, Stream::Coins, 0, now);
        assert_eq!(coins_sent(&mut session), []);
    }

    /// A coin that comes before the player's first state, as one carried over from a connection
    /// lost does, is not used up: it is taken when it comes again.
    #[test]
    fn a_coin_before_a_state_is_taken_when_it_comes_again() {
        let mut session = Session::new();
        let now = Instant::now();
        let coin = Packet::Coins(vec![Coin {
            level: 16,
            area: 1,
            name: 7,
            value: 1,
            id: 0,
        }]);
        for port in [0, 1] {
            send(&mut session, client(port), &hello(), now);
        }
        send(&mut session, client(0), &coin, now);
        let playing = |sequence| Packet::State {
            sequence,
            state: state(0),
        };
        send(&mut session, client(1), &playing(1), now);
        send(&mut session, client(0), &playing(1), now);
        send(&mut session, client(0), &coin, now);
        let passed = session.tick(now).into_iter().any(|(address, packet)| {
            address == client(1)
                && matches!(packet, Packet::CoinsCollected(coins) if coins.len() == 1)
        });
        assert!(passed);
    }

    #[test]
    fn a_player_who_comes_later_is_told_which_coins_are_gone() {
        let mut session = Session::new();
        let now = Instant::now();
        let enter = |session: &mut Session, port: u16, sequence: u32, level: i16| {
            let mut here = state(0);
            here[2..4].copy_from_slice(&level.to_be_bytes());
            let playing = Packet::State {
                sequence,
                state: here,
            };
            send(session, client(port), &playing, now);
        };
        for port in 0..2 {
            send(&mut session, client(port), &hello(), now);
        }
        enter(&mut session, 0, 1, 16);
        enter(&mut session, 1, 1, 9);
        let coin = |name: u16, id: u16| Coin {
            level: 16,
            area: 1,
            name,
            value: 1,
            id,
        };
        // Player 0 collects coin 7 and one with no name, alone in level 16.
        let collected = Packet::Coins(vec![coin(7, 0), coin(0, 1)]);
        send(&mut session, client(0), &collected, now);
        let coins_for = |session: &mut Session, port: u16| -> Vec<(u16, u8)> {
            let outgoing = session.tick(now).into_iter();
            outgoing
                .filter(|&(address, _)| address == client(port))
                .filter_map(|(_, packet)| match packet {
                    Packet::CoinsCollected(coins) => Some(coins),
                    _ => None,
                })
                .flatten()
                .map(|coin| (coin.name, coin.value))
                .collect()
        };
        assert_eq!(coins_for(&mut session, 1), []);

        // Player 1 arrives: coin 7 is to go from their game, worth nothing to them.
        enter(&mut session, 1, 2, 16);
        assert_eq!(coins_for(&mut session, 1), [(7, 0)]);
        acknowledge(&mut session, 1, Stream::Coins, 0, now);
        assert_eq!(coins_for(&mut session, 1), []);

        // Another coin that shares coin 7's name, as two of one ring may: it counts for
        // player 0 like any other, and is kept as well.
        send(
            &mut session,
            client(1),
            &Packet::Coins(vec![coin(7, 0)]),
            now,
        );
        assert_eq!(coins_for(&mut session, 0), [(7, 1)]);
        acknowledge(&mut session, 0, Stream::Coins, 0, now);

        // Player 0 leaves the area and comes back to it: both are to go from their game again.
        let elsewhere = |session: &mut Session, port: u16, sequence: u32| {
            let mut here = state(0);
            here[1] = 2;
            let playing = Packet::State {
                sequence,
                state: here,
            };
            send(session, client(port), &playing, now);
        };
        elsewhere(&mut session, 0, 2);
        enter(&mut session, 0, 3, 16);
        assert_eq!(coins_for(&mut session, 0), [(7, 0), (7, 0)]);

        // Once the level is empty its coins are back, so nobody is told of them.
        enter(&mut session, 0, 4, 9);
        enter(&mut session, 1, 3, 9);
        session.tick(now);
        enter(&mut session, 1, 4, 16);
        assert_eq!(coins_for(&mut session, 1), []);
    }

    /// A coin whose effect was its collector's alone, as B3313's green and purple coins heal or
    /// hurt, goes from the others' games and adds nothing to their counts, and from the game
    /// of whoever comes later as any collected coin does. Each still takes a coin's worth of
    /// its address's allowance, as it takes a coin from every game.
    #[test]
    fn an_uncounted_coin_goes_for_everyone_and_counts_for_nobody() {
        let mut session = Session::new();
        let now = Instant::now();
        let playing = Packet::State {
            sequence: 1,
            state: state(0),
        };
        for port in 0..3 {
            send(&mut session, client(port), &hello(), now);
        }
        send(&mut session, client(0), &playing, now);
        send(&mut session, client(1), &playing, now);
        let coins_for = |session: &mut Session, port: u16| -> Vec<(u16, u8)> {
            let outgoing = session.tick(now).into_iter();
            outgoing
                .filter(|&(address, _)| address == client(port))
                .filter_map(|(_, packet)| match packet {
                    Packet::CoinsCollected(coins) => Some(coins),
                    _ => None,
                })
                .flatten()
                .map(|coin| (coin.name, coin.value))
                .collect()
        };
        let uncounted = |id: u16| Coin {
            level: 16,
            area: 1,
            name: 7,
            value: UNCOUNTED_COIN,
            id,
        };
        send(
            &mut session,
            client(0),
            &Packet::Coins(vec![uncounted(0)]),
            now,
        );
        assert_eq!(coins_for(&mut session, 1), [(7, UNCOUNTED_COIN)]);
        acknowledge(&mut session, 1, Stream::Coins, 0, now);

        // Player 2 comes to the area later: it goes from their game too, worth nothing.
        send(&mut session, client(2), &playing, now);
        assert_eq!(coins_for(&mut session, 2), [(7, 0)]);

        // Forty in all, the allowance of one alone at an address, are taken; one more is not.
        let refused = |session: &mut Session| {
            let events = session.take_events();
            events
                .iter()
                .any(|event| matches!(event, Event::CoinsRefused(_)))
        };
        for id in 1..40 {
            send(
                &mut session,
                client(0),
                &Packet::Coins(vec![uncounted(id)]),
                now,
            );
        }
        assert!(!refused(&mut session));
        send(
            &mut session,
            client(0),
            &Packet::Coins(vec![uncounted(40)]),
            now,
        );
        assert!(refused(&mut session));
    }

    /// The rules each player at `ports` was sent over one tick: the last, if any.
    fn rules_sent(session: &mut Session, ports: &[u16], now: Instant) -> Vec<Option<Rules>> {
        let sent = session.tick(now);
        ports
            .iter()
            .map(|&port| {
                sent.iter()
                    .rev()
                    .find_map(|(address, packet)| match packet {
                        Packet::Rules(rules) if *address == client(port) => Some(*rules),
                        _ => None,
                    })
            })
            .collect()
    }

    #[test]
    fn every_player_is_sent_the_rules_as_they_join_and_again_when_the_host_changes_them() {
        let now = Instant::now();
        let config = Config {
            host_password: "my own".to_owned(),
            rules: Rules::ALLOWED.with(Rule::Bots, false),
            ..Config::default()
        };
        let mut session = Session::with_config(config);
        let mut join = |port: u16, name: &str, password: &str| {
            send(&mut session, client(port), &hello(), now);
            let introduce = Packet::Introduce {
                name: Name::new(name),
                outfit: None,
                host_password: password.to_owned(),
                returning: None,
            };
            send(&mut session, client(port), &introduce, now);
        };
        join(0, "Mario", "my own");
        join(1, "Luigi", "");
        let settings = Some(Rules::ALLOWED.with(Rule::Bots, false));
        assert_eq!(rules_sent(&mut session, &[0, 1], now), [settings; 2]);
        // A joiner is told which are turned off, as none would be told it was.
        let told = chat_for(&mut session, 1, now).join(" ");
        assert!(told.contains("bots are turned off"), "{told}");
        chat_for(&mut session, 0, now);

        // Not by a moderator, nor by anyone but the host.
        assert_eq!(session.set_moderator(id(1), true), Ok(()));
        chat_for(&mut session, 1, now);
        say(&mut session, 1, 0, "/forbid warps", now);
        assert!(session.rules().allows(Rule::Warps));
        let refused = chat_for(&mut session, 1, now).join(" ");
        assert!(refused.contains("Only the host"), "{refused}");

        say(&mut session, 0, 0, "/forbid warps", now);
        let both = Some(
            Rules::ALLOWED
                .with(Rule::Bots, false)
                .with(Rule::Warps, false),
        );
        assert_eq!(rules_sent(&mut session, &[0, 1], now), [both; 2]);
        let told = chat_for(&mut session, 1, now).join(" ");
        assert!(told.contains("Mario turned off warps"), "{told}");
        assert!(session.take_events().contains(&Event::RulesChanged {
            rule: Rule::Warps,
            allowed: false,
            by: Some(id(0)),
        }));
        // Asked for what they are already, and told so.
        say(&mut session, 0, 1, "/forbid warps", now);
        let already = chat_for(&mut session, 0, now).join(" ");
        assert!(already.contains("already"), "{already}");
        // Anyone may ask what they are.
        say(&mut session, 1, 2, "/rules", now);
        let listed = chat_for(&mut session, 1, now).join(" ");
        assert!(
            listed.contains("Warps are turned off; bots are turned off"),
            "{listed}"
        );

        // The server's owner changes them too, with nobody's name to it.
        assert_eq!(session.set_rule(Rule::Bots, true, None), Ok(()));
        let warps_off = Some(Rules::ALLOWED.with(Rule::Warps, false));
        assert_eq!(rules_sent(&mut session, &[0, 1], now), [warps_off; 2]);
        let told = chat_for(&mut session, 1, now).join(" ");
        assert!(told.contains("The server's owner allowed bots"), "{told}");
    }

    #[test]
    fn a_player_back_with_their_token_is_sent_the_rules_and_told_those_turned_off() {
        let now = Instant::now();
        let mut session = named_session(now);
        assert_eq!(session.set_rule(Rule::Warps, false, None), Ok(()));
        let token = token_of(&mut session, 1, now);
        send(
            &mut session,
            client(1),
            &Packet::Bye { returning: true },
            now,
        );
        join_again(&mut session, (9, "Luigi"), (Some(token), false), now);
        let sent = rules_sent(&mut session, &[9], now);
        assert_eq!(sent, [Some(Rules::ALLOWED.with(Rule::Warps, false))]);
        let told = chat_for(&mut session, 9, now).join(" ");
        assert!(told.contains("warps are turned off"), "{told}");
    }

    /// A state in `area` of `level`, at `x` along one axis.
    fn standing_in(level: u8, area: u8, x: f32) -> PlayerState {
        let mut state = standing(level, x);
        state[1] = area;
        state
    }

    /// The pings each tick sends to the player at `port`, over `ticks` ticks.
    fn pings_for(session: &mut Session, port: u16, ticks: usize, now: Instant) -> Vec<Ping> {
        (0..ticks)
            .flat_map(|_| session.tick(now))
            .filter(|(address, _)| *address == client(port))
            .filter_map(|(_, packet)| match packet {
                Packet::Pinged(ping) => Some(ping),
                _ => None,
            })
            .collect()
    }

    /// Mario, Luigi and Peach of `named_session`, Mario and Luigi in area 1 of level 16 and
    /// Peach in level 9; and Wario, player 3, in area 2 of level 16.
    fn spread_out(now: Instant) -> Session {
        let mut session = named_session(now);
        let places = [(0, 16, 1, 300.0), (1, 16, 1, 0.0), (2, 9, 1, 0.0)];
        for (port, level, area, x) in places {
            let state = Packet::State {
                sequence: 1,
                state: standing_in(level, area, x),
            };
            send(&mut session, client(port), &state, now);
        }
        join_as(&mut session, 3, "Wario", now);
        let state = Packet::State {
            sequence: 1,
            state: standing_in(16, 2, -50.0),
        };
        send(&mut session, client(3), &state, now);
        for port in 0..4 {
            chat_for(&mut session, port, now);
        }
        session
    }

    #[test]
    fn a_ping_marks_the_minimaps_of_those_in_the_level_and_is_told_to_everyone() {
        let now = Instant::now();
        let mut session = spread_out(now);
        say(&mut session, 0, 0, "/ping", now);
        // Its place is Mario's latest state's, sent a few times under one id.
        let to_luigi = pings_for(&mut session, 1, 1, now);
        let [ping] = to_luigi.as_slice() else {
            unreachable!("one ping in a tick: {to_luigi:?}");
        };
        assert_eq!((ping.from, ping.level, ping.area), (id(0), 16, 1));
        assert_eq!(ping.position.get(), [300.0, 0.0, 0.0]);
        let again = pings_for(&mut session, 1, 5, now);
        assert_eq!(again.len(), usize::from(super::PING_SENDS) - 1);
        assert!(again.iter().all(|resent| resent == ping));
        // No mark to Peach, whose minimap is of another level, nor back to Mario.
        say(&mut session, 0, 1, "/mark", now);
        assert_eq!(pings_for(&mut session, 2, 5, now), []);
        assert_eq!(pings_for(&mut session, 0, 5, now), []);

        let luigi = chat_for(&mut session, 1, now).join(" ");
        assert!(luigi.contains("Mario pinged where they are."), "{luigi}");
        let wario = chat_for(&mut session, 3, now).join(" ");
        assert!(wario.contains("in area 1 of this level"), "{wario}");
        // Peach is told in words, with the level, as she cannot see it.
        let peach = chat_for(&mut session, 2, now).join(" ");
        assert!(
            peach.contains("Mario pinged where they are, in level 16, area 1."),
            "{peach}"
        );
        let mario = chat_for(&mut session, 0, now).join(" ");
        assert!(
            mario.contains("marked for 2 other players in this level, and 1 elsewhere told"),
            "{mario}"
        );
        // And the second, said at once after, was too soon.
        assert!(mario.contains("Wait a moment"), "{mario}");
    }

    #[test]
    fn a_ping_waits_its_time_and_needs_a_mario_in_a_level_and_someone_to_see_it() {
        let now = Instant::now();
        let mut session = spread_out(now);
        say(&mut session, 1, 0, "/ping", now);
        say(&mut session, 1, 1, "/ping", now + PING_SHOWN / 2);
        let later = now + PING_SHOWN;
        say(&mut session, 1, 2, "/ping", later);
        let marked = pings_for(&mut session, 0, 1, later);
        let ids: Vec<u16> = marked.iter().map(|ping| ping.id).collect();
        // The first and the third, each its own; the second was refused.
        assert_eq!(ids.len(), 2, "{marked:?}");
        assert_ne!(ids.first(), ids.last());
        let told = chat_for(&mut session, 1, later).join(" ");
        assert!(told.contains("Wait a moment"), "{told}");

        // Peach is alone in her level: nobody's minimap has her place, and all are told.
        say(&mut session, 2, 0, "/ping", now);
        let told = chat_for(&mut session, 2, now).join(" ");
        assert!(
            told.contains("Nobody else is in this level") && told.contains("3 other players were"),
            "{told}"
        );
        let wario = chat_for(&mut session, 3, later).join(" ");
        assert!(
            wario.contains("Peach pinged where they are, in level "),
            "{wario}"
        );
        // At a menu, Luigi has no place to mark.
        let away = Packet::Alive {
            sequence: 2,
            away: true,
        };
        send(&mut session, client(1), &away, later);
        say(&mut session, 1, 3, "/ping", later + PING_SHOWN);
        let told = chat_for(&mut session, 1, later).join(" ");
        assert!(told.contains("in no level"), "{told}");
    }

    /// A ping is of where the server has the player, so one that told it a jump it held
    /// back is marked where it was let be, and not where it claimed to be.
    #[test]
    fn a_ping_is_where_the_server_let_the_player_be() {
        let now = Instant::now();
        let mut session = Session::with_config(Config {
            jumps_per_minute: 1,
            ..Config::default()
        });
        for (port, name) in [(0, "Mario"), (1, "Luigi")] {
            join_as(&mut session, port, name, now);
            move_to(&mut session, port, 1, 0.0, now);
        }
        move_to(&mut session, 1, 2, 5000.0, now);
        // Over the allowance: held back at 5000.
        move_to(&mut session, 1, 3, 90_000.0, now);
        session.tick(now);
        say(&mut session, 1, 0, "/ping", now);
        let marked = pings_for(&mut session, 0, 1, now);
        let places: Vec<[f32; 3]> = marked.iter().map(|ping| ping.position.get()).collect();
        assert_eq!(places, [[5000.0, 0.0, 0.0]]);
    }
}
