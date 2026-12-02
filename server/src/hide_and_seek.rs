//! Hide-and-seek, a game a session plays (`crate::mode`), as the host starts it with `/hide`:
//! one player seeks and everyone else hides. For the hiding time each seeker's own bridge
//! holds their controller still, and then they seek. A seeker finds a hider by touching them,
//! which the server judges from the two players' own latest states it holds, never from a
//! claim, and the hider found seeks from then on. The game ends when nobody is left hiding, or
//! when its time is up, when those still hiding win.
//!
//! While it runs every seeker wears `seekers_outfit` and nobody else may (a hider whose own it
//! is wears another), warps are held off for everyone, a hider may not `/ping`, and no hit lands
//! between a seeker and a hider while the hiders hide.
//!
//! What a seeker learns of a hider. A seeker's own bridge draws no name over a hider's Mario,
//! no mark of them on the minimap, lists no place of theirs, and tracks and takes nobody to
//! them (`bridge/src/game_mode.rs`). The server, for its part, sends a seeker a hider's place
//! only while the two are in the same level and area and the seekers seek: everywhere else, and
//! everywhere while the hiders hide, the state it sends of a hider places them nowhere, at the
//! same rate as of anyone elsewhere, so that how often it comes tells nothing either. In the
//! same area the seeker's game needs the hider's place to draw their Mario, which is how a
//! seeker who looks finds them; so a bridge changed to read it there can, wherever the hider
//! stands in that area, as it can see from the objects it is sent who else runs the area's
//! objects. Beyond the area, such a bridge can still tell that a hider's game has a Mario at
//! all (a snapshot's `present`), the area of its own level where someone collected a coin
//! (`CoinsCollected` names no collector), and what everyone's progress gained.

use crate::mode::{Game, Going, Present, Said, packed};
use crate::people::Target;
use b3313_protocol::secure::Token;
use b3313_protocol::{
    HideAndSeek as Told, MAX_PHASE_SECONDS, Mode, Outfit, Phase, PlayerId, PlayerSet, Rule, Rules,
    Whereabouts,
};
use std::time::{Duration, Instant};

/// How long the hiders hide unless the host says, and the least and most a host may give: long
/// enough to leave the room the game began in, as B3313's rooms are large, and short enough
/// that the seekers are not left holding still for long.
pub const DEFAULT_HIDING: Duration = Duration::from_secs(30);
const HIDING_TIMES: (Duration, Duration) = (Duration::from_secs(10), Duration::from_secs(120));
/// How long the seekers seek unless the host says, and the least and most a host may give.
pub const DEFAULT_SEEKING: Duration = Duration::from_mins(5);
const SEEKING_TIMES: (Duration, Duration) = (Duration::from_mins(1), Duration::from_mins(30));

/// How near a seeker's Mario must come to a hider's, side to side, for the hider to be found.
/// Two Marios touch at 74 units, their two cylinders of radius 37 side by side (Mario's hitbox,
/// which `Multiplayer/puppet.c` gives every puppet too), and each game pushes its own Mario out
/// of the other's, so that neither game ever has them nearer. The server judges from the two
/// players' latest states, each up to a send slot old and the seeker's game drawing the hider
/// about 100 ms in the past; 46 units more is that much of a walk (Mario walks at 32 units a
/// frame), so a seeker who touches a hider standing or walking is judged to, and one who only
/// comes near is not. A hider who runs from a seeker who runs as fast is not caught, as in the
/// playground.
pub const TAG_REACH: f32 = 120.0;
/// How far apart up or down two Marios may be and touch: Mario's height, 160, over which their
/// cylinders stop overlapping, as `overlaps_in_height` in `Multiplayer/puppet.c` has it.
pub const TAG_HEIGHT: f32 = 160.0;
/// How long a hider may have no Mario in a level, all told, while the seekers seek, and still
/// count as having lasted when time is up: a lost connection is joined again within a few
/// seconds and a game reset is back about as soon, and thirty seconds allows two of either.
/// More would let a hider out of every seeker's reach, at a menu or with the network cut, for
/// a tenth of a five-minute game; they still hide, and may still be found once back.
pub const AWAY_ALLOWED: Duration = Duration::from_secs(30);
/// The seconds before seeking begins at which the seekers are told how long is left.
const COUNTDOWN: [u64; 3] = [20, 10, 5];
/// The most tokens kept for one player: each joining again adds one, and their bridge shows the
/// newest.
const TOKENS_KEPT: usize = 4;

/// What the seekers wear while a game runs: orange, the color hunters wear to be seen, which
/// no other outfit is near but red, Mario's own, which has blue overalls where orange has teal.
#[must_use]
pub fn seekers_outfit() -> Outfit {
    Outfit::named("orange").unwrap_or_else(|| unreachable!("orange is one of the outfits"))
}

/// A `/hide`: who seeks first, if the host named one, and how long each part lasts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    pub seeker: Option<Target>,
    pub hiding: Duration,
    pub seeking: Duration,
}

impl Start {
    /// Reads what follows `/hide`: a player, by name or number, and the hiding time and the
    /// seeking time as a number of seconds and of minutes, `30s` and `5m`, in any order.
    ///
    /// # Errors
    /// Fails, with a line for whoever typed it, on a time out of its range or given twice.
    pub fn parse(words: &str) -> Result<Self, String> {
        let mut hiding = None;
        let mut seeking = None;
        let mut named = Vec::new();
        for word in words.split_whitespace() {
            let lower = word.to_ascii_lowercase();
            let number = |unit: char| {
                let digits = lower.strip_suffix(unit)?;
                let is_number = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
                is_number.then(|| digits.parse::<u64>().unwrap_or(u64::MAX))
            };
            if let Some(seconds) = number('s') {
                set_once(&mut hiding, Duration::from_secs(seconds), "hiding time")?;
            } else if let Some(minutes) = number('m') {
                let minutes = Duration::from_secs(minutes.saturating_mul(60));
                set_once(&mut seeking, minutes, "game length")?;
            } else {
                named.push(word);
            }
        }
        let hiding = hiding.unwrap_or(DEFAULT_HIDING);
        let seeking = seeking.unwrap_or(DEFAULT_SEEKING);
        if !(HIDING_TIMES.0..=HIDING_TIMES.1).contains(&hiding) {
            return Err(format!(
                "The hiding time is {} to {} seconds, as 30s.",
                HIDING_TIMES.0.as_secs(),
                HIDING_TIMES.1.as_secs()
            ));
        }
        if !(SEEKING_TIMES.0..=SEEKING_TIMES.1).contains(&seeking) {
            return Err(format!(
                "The game is {} to {} minutes long, as 5m.",
                SEEKING_TIMES.0.as_secs() / 60,
                SEEKING_TIMES.1.as_secs() / 60
            ));
        }
        let named = named.join(" ");
        let seeker = (!named.is_empty()).then(|| {
            named
                .parse()
                .map_or_else(|_| Target::Name(named.clone()), Target::Number)
        });
        Ok(Self {
            seeker,
            hiding,
            seeking,
        })
    }
}

/// Sets `slot` to `value` unless it was set already, which is said with `what`.
fn set_once(slot: &mut Option<Duration>, value: Duration, what: &str) -> Result<(), String> {
    if slot.replace(value).is_some() {
        return Err(format!("/hide takes one {what}."));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Hider,
    Seeker,
}

/// Someone playing: the session's numbers change as players join again, so a player is known
/// by the tokens their bridges were given.
#[derive(Debug)]
struct Entrant {
    tokens: Vec<Token>,
    /// Their number now, or none while they are out of the session and may come back.
    player: Option<PlayerId>,
    /// Their name as last listed.
    name: String,
    side: Side,
    /// How long they have been with no Mario in a level while hiding and the seekers sought.
    unseen: Duration,
}

/// A hider found: who, by whom, and how long after seeking began.
#[derive(Debug)]
struct Found {
    hider: String,
    seeker: String,
    after: Duration,
}

/// Why a game ended.
enum Ending {
    AllFound,
    NoHiders,
    NoSeekers,
    TimeUp,
    Stopped(String),
}

/// A game of hide-and-seek under way.
#[derive(Debug)]
pub(crate) struct HideAndSeek {
    entrants: Vec<Entrant>,
    phase: Phase,
    seek_at: Instant,
    ends_at: Instant,
    found: Vec<Found>,
    last_tick: Instant,
    /// The next of `COUNTDOWN` to tell the seekers.
    countdown: usize,
    /// Whether the last hider to stop hiding left the game, and was not found.
    hider_left_last: bool,
    version: u64,
}

/// Whether two Marios touch: in the same level and area, within `TAG_REACH` side to side and
/// `TAG_HEIGHT` up or down. A place that is not a number touches nothing.
fn touching(seeker: &Whereabouts, hider: &Whereabouts) -> bool {
    if (seeker.level, seeker.area) != (hider.level, hider.area) {
        return false;
    }
    let [x, y, z] = seeker.position;
    let [to_x, to_y, to_z] = hider.position;
    let (across, along, up) = (to_x - x, to_z - z, to_y - y);
    across.hypot(along) <= TAG_REACH && up.abs() <= TAG_HEIGHT
}

/// A span of the game as the chat says it, as `1:05`.
fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// Whole seconds of `time`, any part of one counted as one.
fn seconds_up(time: Duration) -> u64 {
    time.as_secs() + u64::from(time.subsec_nanos() > 0)
}

/// "1 player is" or "3 players are", for so many.
fn hiding_count(count: usize) -> String {
    match count {
        1 => "1 player is".to_owned(),
        count => format!("{count} players are"),
    }
}

impl HideAndSeek {
    /// A game begun at `now` as `start` asks, by the players on `roll`, with `seeker` seeking
    /// first: or, with none named, one of those with a Mario in a level, chosen by `random`.
    /// What everyone and each side is told goes into `said`.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, while fewer than two players have a Mario in a
    /// level, or if the seeker named is not listed.
    pub(crate) fn new(
        start: &Start,
        roll: &[Present],
        seeker: Option<PlayerId>,
        (random, now): (u64, Instant),
        said: &mut Said,
    ) -> Result<Self, String> {
        let playing: Vec<&Present> = roll.iter().filter(|p| p.whereabouts.is_some()).collect();
        if playing.len() < 2 {
            return Err(format!(
                "Hide-and-seek needs two players in a level, and {} in one now.",
                match playing.len() {
                    0 => "nobody is".to_owned(),
                    count => hiding_count(count),
                }
            ));
        }
        let seeker = if let Some(named) = seeker {
            let mut listed = roll.iter();
            let found = listed.find(|present| present.player == named);
            found.ok_or_else(|| "That player is not listed yet.".to_owned())?
        } else {
            let count = u64::try_from(playing.len()).unwrap_or(u64::MAX);
            let index = usize::try_from(random % count).unwrap_or(0);
            let chosen = playing.get(index).or(playing.first()).copied();
            chosen.ok_or_else(|| "Nobody is in a level to seek.".to_owned())?
        };
        let entrants: Vec<Entrant> = roll
            .iter()
            .map(|present| Entrant {
                tokens: vec![present.token],
                player: Some(present.player),
                name: present.name.clone(),
                side: if present.player == seeker.player {
                    Side::Seeker
                } else {
                    Side::Hider
                },
                unseen: Duration::ZERO,
            })
            .collect();
        let hiders = entrants.len() - 1;
        let seek_at = now + start.hiding;
        let game = Self {
            entrants,
            phase: Phase::Hiding,
            seek_at,
            ends_at: seek_at + start.seeking,
            found: Vec::new(),
            last_tick: now,
            countdown: COUNTDOWN
                .iter()
                .position(|&mark| mark < start.hiding.as_secs())
                .unwrap_or(COUNTDOWN.len()),
            hider_left_last: false,
            version: 0,
        };
        let (hide, seek) = (start.hiding.as_secs(), start.seeking.as_secs() / 60);
        said.all(format!(
            "Hide-and-seek! {} seeks, in orange; everyone else hides.",
            seeker.name
        ));
        said.all(format!(
            "{hide} s to hide, then {seek} min to find {}.",
            match hiders {
                1 => "the hider".to_owned(),
                count => format!("all {count} hiders"),
            }
        ));
        for entrant in &game.entrants {
            let Some(player) = entrant.player else {
                continue;
            };
            match entrant.side {
                Side::Seeker => said.one(
                    player,
                    format!("You seek: your Mario is held still for {hide} s. Touch a hider to find them."),
                ),
                Side::Hider => said.one(
                    player,
                    "Hide! A seeker sees no name or map mark of yours, only your Mario.",
                ),
            }
        }
        Ok(game)
    }

    fn entrant(&self, player: PlayerId) -> Option<&Entrant> {
        let mut entrants = self.entrants.iter();
        entrants.find(|entrant| entrant.player == Some(player))
    }

    fn side(&self, player: PlayerId) -> Option<Side> {
        self.entrant(player).map(|entrant| entrant.side)
    }

    fn count(&self, side: Side) -> usize {
        let on_side = self.entrants.iter().filter(|entrant| entrant.side == side);
        on_side.count()
    }

    /// Follows the players on `roll`: their names, how long a hider has had no Mario in a
    /// level, who is gone for good, and who joined, who seeks.
    fn follow_roll(
        &mut self,
        roll: &[Present],
        may_come_back: &dyn Fn(Token) -> bool,
        since: Duration,
        said: &mut Said,
    ) {
        let seeking = self.phase == Phase::Seeking;
        for entrant in &mut self.entrants {
            let present = entrant
                .player
                .and_then(|player| roll.iter().find(|present| present.player == player));
            if let Some(present) = present {
                entrant.name.clone_from(&present.name);
            }
            let away = present.is_none_or(|present| present.whereabouts.is_none());
            if away && seeking && entrant.side == Side::Hider {
                entrant.unseen += since;
            }
        }
        let is_gone = |entrant: &Entrant| {
            entrant.player.is_none() && !entrant.tokens.iter().any(|&token| may_come_back(token))
        };
        for gone in self.entrants.iter().filter(|entrant| is_gone(entrant)) {
            said.all(format!("{} is out of the game: they left.", gone.name));
            if gone.side == Side::Hider {
                self.hider_left_last = true;
            }
        }
        let before = self.entrants.len();
        self.entrants.retain(|entrant| !is_gone(entrant));
        if self.entrants.len() != before {
            self.version += 1;
        }
        for present in roll {
            if self.entrant(present.player).is_some() {
                continue;
            }
            self.entrants.push(Entrant {
                tokens: vec![present.token],
                player: Some(present.player),
                name: present.name.clone(),
                side: Side::Seeker,
                unseen: Duration::ZERO,
            });
            self.version += 1;
            said.all(format!("{} joins the game as a seeker.", present.name));
            let hiding = hiding_count(self.count(Side::Hider));
            said.one(
                present.player,
                format!("Hide-and-seek is on: you seek, in orange. {hiding} still hiding."),
            );
        }
    }

    /// Tells the seekers how long is left of the hiding time, at each of `COUNTDOWN`, and
    /// begins the seeking once it is over.
    fn count_down(&mut self, now: Instant, said: &mut Said) {
        if now >= self.seek_at {
            self.phase = Phase::Seeking;
            self.version += 1;
            let minutes = self.ends_at.saturating_duration_since(self.seek_at).as_secs() / 60;
            said.all(format!(
                "Ready or not: seek! {minutes} min to find {}.",
                match self.count(Side::Hider) {
                    1 => "the hider".to_owned(),
                    count => format!("{count} hiders"),
                }
            ));
            return;
        }
        let left = seconds_up(self.seek_at.saturating_duration_since(now));
        let Some(&mark) = COUNTDOWN.get(self.countdown) else {
            return;
        };
        if left > mark {
            return;
        }
        self.countdown += 1;
        for entrant in &self.entrants {
            if let (Side::Seeker, Some(player)) = (entrant.side, entrant.player) {
                said.one(player, format!("Seeking begins in {left} s."));
            }
        }
    }

    /// Finds each hider a seeker touches, by the two players' latest states.
    fn find_hiders(&mut self, roll: &[Present], now: Instant, said: &mut Said) {
        let place = |player: Option<PlayerId>| {
            let present = roll.iter().find(|present| Some(present.player) == player)?;
            present.whereabouts
        };
        // The seekers as the tick began: one found now seeks from the next.
        let seekers: Vec<(String, Whereabouts)> = (self.entrants.iter())
            .filter(|entrant| entrant.side == Side::Seeker)
            .filter_map(|entrant| Some((entrant.name.clone(), place(entrant.player)?)))
            .collect();
        let mut found = Vec::new();
        for entrant in &mut self.entrants {
            let Some(hider) = place(entrant.player).filter(|_| entrant.side == Side::Hider) else {
                continue;
            };
            if let Some((seeker, _)) = seekers.iter().find(|(_, at)| touching(at, &hider)) {
                entrant.side = Side::Seeker;
                found.push(Found {
                    hider: entrant.name.clone(),
                    seeker: seeker.clone(),
                    after: now.saturating_duration_since(self.seek_at),
                });
            }
        }
        for one in found {
            self.version += 1;
            self.hider_left_last = false;
            let left = self.count(Side::Hider);
            let found = format!("{} found {}!", one.seeker, one.hider);
            said.all(if left > 0 {
                let still = hiding_count(left);
                format!("{found} {} seeks now; {still} still hiding.", one.hider)
            } else {
                found
            });
            self.found.push(one);
        }
    }

    /// Why the game is over at `now`, if it is.
    fn ending(&self, now: Instant) -> Option<Ending> {
        if self.count(Side::Hider) == 0 {
            return Some(if self.hider_left_last {
                Ending::NoHiders
            } else {
                Ending::AllFound
            });
        }
        if self.count(Side::Seeker) == 0 {
            return Some(Ending::NoSeekers);
        }
        (self.phase == Phase::Seeking && now >= self.ends_at).then_some(Ending::TimeUp)
    }

    /// Says how the game ended: why, who lasted, who was away too long to count, and who was
    /// found by whom, in order.
    fn finish(&self, ending: &Ending, said: &mut Said) {
        let headline = match ending {
            Ending::AllFound => "Everyone was found: the seekers win!".to_owned(),
            Ending::NoHiders => "Nobody is left hiding: the game is over.".to_owned(),
            Ending::NoSeekers => "No seeker is left: the game is over.".to_owned(),
            Ending::TimeUp => "Time is up!".to_owned(),
            Ending::Stopped(by) => format!("{by} ended the game."),
        };
        said.all(headline);
        let hiders = self.entrants.iter().filter(|entrant| entrant.side == Side::Hider);
        let (lasted, away): (Vec<&Entrant>, Vec<&Entrant>) =
            hiders.partition(|entrant| entrant.unseen <= AWAY_ALLOWED);
        let names = |entrants: &[&Entrant]| -> Vec<String> {
            entrants.iter().map(|entrant| entrant.name.clone()).collect()
        };
        let stopped = matches!(ending, Ending::Stopped(_));
        if !lasted.is_empty() {
            let lead = if stopped { "Still hiding:" } else { "Lasted, and win:" };
            said.everyone.extend(packed(lead, &names(&lasted)));
        } else if matches!(ending, Ending::TimeUp | Ending::NoSeekers) {
            said.all("Nobody lasted.");
        }
        if !away.is_empty() {
            said.everyone
                .extend(packed("Away too long to count:", &names(&away)));
        }
        if !self.found.is_empty() {
            let found: Vec<String> = (self.found.iter())
                .map(|one| format!("{} by {} at {}", one.hider, one.seeker, clock(one.after)))
                .collect();
            said.everyone.extend(packed("Found:", &found));
        }
        said.all("Everyone wears their own colors again.");
    }
}

impl Game for HideAndSeek {
    fn tick(
        &mut self,
        roll: &[Present],
        may_come_back: &dyn Fn(Token) -> bool,
        now: Instant,
        said: &mut Said,
    ) -> Going {
        let since = now.saturating_duration_since(self.last_tick);
        self.last_tick = now;
        self.follow_roll(roll, may_come_back, since, said);
        match self.phase {
            Phase::Hiding => self.count_down(now, said),
            Phase::Seeking => self.find_hiders(roll, now, said),
        }
        match self.ending(now) {
            Some(ending) => {
                self.finish(&ending, said);
                Going::Over
            }
            None => Going::On,
        }
    }

    fn came_back(&mut self, player: PlayerId, shown: Token, given: Token) {
        let mut entrants = self.entrants.iter_mut();
        if let Some(entrant) = entrants.find(|entrant| entrant.tokens.contains(&shown)) {
            entrant.player = Some(player);
            if entrant.tokens.len() >= TOKENS_KEPT {
                entrant.tokens.remove(0);
            }
            entrant.tokens.push(given);
            self.version += 1;
        }
    }

    fn lost(&mut self, player: PlayerId) {
        let mut entrants = self.entrants.iter_mut();
        if let Some(entrant) = entrants.find(|entrant| entrant.player == Some(player)) {
            entrant.player = None;
            self.version += 1;
        }
    }

    fn stop(&mut self, by: &str, _now: Instant, said: &mut Said) {
        self.finish(&Ending::Stopped(by.to_owned()), said);
    }

    fn told(&self, now: Instant) -> Mode {
        let left = match self.phase {
            Phase::Hiding => self.seek_at,
            Phase::Seeking => self.ends_at,
        }
        .saturating_duration_since(now);
        let on = |side: Side| -> PlayerSet {
            (self.entrants.iter())
                .filter(|entrant| entrant.side == side)
                .filter_map(|entrant| entrant.player)
                .collect()
        };
        let seconds = u16::try_from(seconds_up(left)).unwrap_or(MAX_PHASE_SECONDS);
        Mode::HideAndSeek(Told {
            phase: self.phase,
            seconds_left: seconds.min(MAX_PHASE_SECONDS),
            seekers: on(Side::Seeker),
            hiders: on(Side::Hider),
        })
    }

    fn version(&self) -> u64 {
        self.version
    }

    fn holds_off(&self) -> Rules {
        Rules::ALLOWED.with(Rule::Warps, false)
    }

    fn shows(&self, receiver: PlayerId, other: PlayerId, same_place: bool) -> bool {
        match (self.side(receiver), self.side(other)) {
            (Some(Side::Hider), _) => true,
            (_, Some(Side::Hider)) => self.phase == Phase::Seeking && same_place,
            _ => true,
        }
    }

    fn dress(&self, player: PlayerId, own: Outfit, others: &[Outfit]) -> Option<Outfit> {
        let orange = seekers_outfit();
        match self.side(player)? {
            Side::Seeker => Some(orange),
            Side::Hider if own == orange => {
                let mut free = Outfit::all().filter(|outfit| *outfit != orange);
                let unworn = Outfit::all().find(|o| *o != orange && !others.contains(o));
                unworn.or_else(|| free.next())
            }
            Side::Hider => None,
        }
    }

    fn may_ping(&self, player: PlayerId) -> Result<(), String> {
        match self.side(player) {
            Some(Side::Hider) => {
                Err("You hide: /ping would show the seekers where you are.".to_owned())
            }
            _ => Ok(()),
        }
    }

    fn may_choose(&self, player: PlayerId, outfit: Outfit) -> Result<Option<String>, String> {
        let orange = seekers_outfit();
        match self.side(player) {
            Some(Side::Hider) if outfit == orange => {
                Err("Seekers wear orange while the game runs: choose another color.".to_owned())
            }
            Some(Side::Seeker) => Ok(Some(format!(
                "You wear {} once the game ends: seekers wear orange until then.",
                outfit.name()
            ))),
            _ => Ok(None),
        }
    }

    fn allows_hit(&self, attacker: PlayerId, target: PlayerId) -> bool {
        let sides = (self.side(attacker), self.side(target));
        let across = matches!(
            sides,
            (Some(Side::Hider), Some(Side::Seeker)) | (Some(Side::Seeker), Some(Side::Hider))
        );
        !(self.phase == Phase::Hiding && across)
    }
}

#[cfg(test)]
mod tests;
