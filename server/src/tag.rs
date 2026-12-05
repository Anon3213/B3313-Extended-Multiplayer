//! Tag, a game a session plays (`crate::mode`), as the host starts it with `/tag`: one player
//! is it, in orange, and passes it on by touching another player, or by a hit that lands on
//! them. Whoever was it the longest, all told, when time is up loses.
//!
//! Why the longest and not whoever is it at the end: every second of the game then counts, so
//! there is no reason to idle until the last minute, and a player who leaves or loses their
//! connection takes nothing from the others' standing. Whoever is it at the end has that time
//! counted with the rest.
//!
//! A touch is judged as hide-and-seek judges a find (`crate::hide_and_seek::touching`), from
//! the two players' own latest states the server holds, never from a claim; a hit is taken as
//! the server takes every hit. Whoever is it is held still by their own bridge through a head
//! start (`bridge/src/game_mode.rs`), when nothing tags; and whoever was tagged may not tag the
//! one who tagged them for a moment after, so that it is not passed straight back while the two
//! still touch. No hit lands that the game would not count meanwhile: none of whoever is it, or
//! on them, through the head start, and none of theirs on the one they may not tag back.
//!
//! A player away from a level is out of reach, so time away counts against them: whoever is it
//! and stays away for `IT_AWAY_LIMIT` has it passed to someone in a level, still counted as it
//! until then; anyone else's time away beyond `AWAY_ALLOWED`, all told, counts as time it. A
//! player who joins while the game is played starts with the least time it anyone has, so that
//! joining late neither wins nor loses by itself. The game ends early when fewer than two are
//! left in it.
//!
//! Leaving is no way out of losing. A player who leaves for good keeps their standing to the
//! end, out of a level all the while, so their time away goes on counting, and the result names
//! them as having left. One who joins again under the same name takes it up again, as a game or
//! panel started anew has no token and takes its name back by its address; the name is safe to
//! go by, as nobody else has it while its seat is kept, and a stranger who takes it after only
//! takes on its time. Joining again under another name leaves the old standing counting.
//!
//! While it runs whoever is it wears `seekers_outfit` and nobody else may, and warps are held
//! off for everyone. Nothing is hidden, so a changed bridge has nothing to read; one changed not
//! to hold its player still gains the head start's seconds.

use crate::hide_and_seek::{AWAY_ALLOWED, dress_marked, seekers_outfit, touching};
use crate::mode::{
    Entrants, Game, Going, Present, Said, choose, clock, listed, packed, seconds_up,
};
use crate::people::Target;
use b3313_protocol::secure::Token;
use b3313_protocol::{
    MAX_PHASE_SECONDS, Mode, Outfit, PlayerId, Rule, Rules, Tag as Told, TagPhase, Whereabouts,
};
use std::time::{Duration, Instant};

/// How long the bridge of whoever is it first holds them still, as a hunter's is held: enough
/// to leave the room the game began in.
pub const HEAD_START: Duration = Duration::from_secs(10);
/// How long whoever was tagged may not tag the one who tagged them. Two Marios stay within a
/// touch of each other a moment after one, and a Mario running away covers a touch's reach in
/// well under a second; three seconds leaves the one who tagged a clear start, and no more.
pub const NO_TAG_BACK: Duration = Duration::from_secs(3);
/// How long whoever is it may have no Mario in a level, without a break, before it is passed
/// to someone who has: a lost connection is joined again within a few seconds, and nobody can
/// be tagged meanwhile.
pub const IT_AWAY_LIMIT: Duration = Duration::from_secs(10);
/// How long a game lasts unless the host says, and the least and most a host may give.
const DEFAULT_LENGTH: Duration = Duration::from_mins(3);
const LENGTHS: (Duration, Duration) = (Duration::from_mins(1), Duration::from_mins(30));

/// A `/tag`: who is it first, if the host named one, and how long the game lasts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    pub it: Option<Target>,
    pub length: Duration,
}

impl Start {
    /// Reads what follows `/tag`: a player, by name or number, and the game's length as a
    /// number of minutes, `3m`, in any order.
    ///
    /// # Errors
    /// Fails, with a line for whoever typed it, on a length out of its range or given twice.
    pub fn parse(words: &str) -> Result<Self, String> {
        let mut length = None;
        let mut named = Vec::new();
        for word in words.split_whitespace() {
            let lower = word.to_ascii_lowercase();
            let minutes = lower.strip_suffix('m').filter(|digits| {
                !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
            });
            let Some(minutes) = minutes else {
                named.push(word);
                continue;
            };
            let minutes = minutes.parse::<u64>().unwrap_or(u64::MAX);
            if length
                .replace(Duration::from_secs(minutes.saturating_mul(60)))
                .is_some()
            {
                return Err("/tag takes one length.".to_owned());
            }
        }
        let length = length.unwrap_or(DEFAULT_LENGTH);
        if !(LENGTHS.0..=LENGTHS.1).contains(&length) {
            return Err(format!(
                "A game of tag is {} to {} minutes long, as 3m.",
                LENGTHS.0.as_secs() / 60,
                LENGTHS.1.as_secs() / 60
            ));
        }
        let named = named.join(" ");
        let it = (!named.is_empty()).then(|| {
            named
                .parse()
                .map_or_else(|_| Target::Name(named.clone()), Target::Number)
        });
        Ok(Self { it, length })
    }
}

/// What the game keeps of each entrant.
#[derive(Debug, Default)]
struct Standing {
    it: bool,
    /// How long they were it while tagging went on.
    time_it: Duration,
    /// How long they had no Mario in a level while tagging went on and they were not it.
    away: Duration,
}

impl Standing {
    /// What counts against them: their time it, and their time away beyond what is allowed.
    fn score(&self) -> Duration {
        self.time_it + self.away.saturating_sub(AWAY_ALLOWED)
    }
}

/// A player who left the game for good, kept to the end by name.
#[derive(Debug)]
struct Departed {
    name: String,
    standing: Standing,
}

/// Why a game ended.
enum Ending {
    TimeUp,
    TooFew,
    Stopped(String),
}

/// A game of tag under way.
#[derive(Debug)]
pub(crate) struct Tag {
    entrants: Entrants<Standing>,
    /// Those who left for good, whose standing counts to the end.
    departed: Vec<Departed>,
    phase: TagPhase,
    loose_at: Instant,
    ends_at: Instant,
    last_tick: Instant,
    /// How long whoever is it has had no Mario in a level, without a break.
    it_away: Duration,
    /// Whom whoever is it may not tag back, and until when.
    no_tag_back: Option<(PlayerId, Instant)>,
    /// The random number the game began with, and how many times it was passed on at random
    /// since, from which the next is chosen.
    random: u64,
    passes: u64,
    version: u64,
}

/// How far apart two places are side to side.
fn across(one: &Whereabouts, other: &Whereabouts) -> f32 {
    let [x, _, z] = one.position;
    let [to_x, _, to_z] = other.position;
    (to_x - x).hypot(to_z - z)
}

/// Where `player` stands on `roll`, if they have a Mario in a level.
fn place_on(roll: &[Present], player: Option<PlayerId>) -> Option<Whereabouts> {
    let present = roll.iter().find(|present| Some(present.player) == player)?;
    present.whereabouts
}

impl Tag {
    /// A game begun at `now` as `start` asks, by the players on `roll`, with `it` first if the
    /// host named one, else one chosen by `random` among those with a Mario in a level. What
    /// everyone and whoever is it are told goes into `said`.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, while fewer than two players have a Mario in a
    /// level, or if the player named is not listed.
    pub(crate) fn new(
        start: &Start,
        roll: &[Present],
        it: Option<PlayerId>,
        (random, now): (u64, Instant),
        said: &mut Said,
    ) -> Result<Self, String> {
        let playing: Vec<&Present> = roll.iter().filter(|p| p.whereabouts.is_some()).collect();
        if playing.len() < 2 {
            return Err(format!(
                "Tag needs two players in a level, and {} in one now.",
                match playing.len() {
                    0 => "nobody is".to_owned(),
                    _ => "1 player is".to_owned(),
                }
            ));
        }
        let it = match it {
            Some(named) if roll.iter().any(|present| present.player == named) => named,
            Some(_) => return Err("That player is not listed yet.".to_owned()),
            None => (choose(random, playing.len(), 1).first())
                .and_then(|&index| playing.get(index))
                .map(|present| present.player)
                .ok_or_else(|| "Nobody could be chosen to be it.".to_owned())?,
        };
        let mut entrants = Entrants::default();
        for present in roll {
            let standing = Standing {
                it: present.player == it,
                ..Standing::default()
            };
            entrants.enter(present, standing);
        }
        let loose_at = now + HEAD_START;
        let game = Self {
            entrants,
            departed: Vec::new(),
            phase: TagPhase::HeadStart,
            loose_at,
            ends_at: loose_at + start.length,
            last_tick: now,
            it_away: Duration::ZERO,
            no_tag_back: None,
            random,
            passes: 0,
            version: 0,
        };
        let name = game.it_name();
        said.all(format!(
            "Tag! {name} is it, in orange: touch or hit someone to pass it on."
        ));
        let (head_start, minutes) = (HEAD_START.as_secs(), start.length.as_secs() / 60);
        said.all(format!(
            "{minutes} min; whoever is it longest loses. Tagging starts in {head_start} s."
        ));
        let away = AWAY_ALLOWED.as_secs();
        for entrant in game.entrants.iter() {
            let Some(player) = entrant.player else {
                continue;
            };
            if entrant.part.it {
                said.one(
                    player,
                    format!("You are it: your Mario is held still for {head_start} s."),
                );
            } else {
                said.one(
                    player,
                    format!("Run! Time out of a level past {away} s counts as time it."),
                );
            }
        }
        Ok(game)
    }

    fn is_it(&self, player: PlayerId) -> bool {
        self.entrants
            .of(player)
            .is_some_and(|entrant| entrant.part.it)
    }

    /// The number whoever is it has now, if they are in the session.
    fn it(&self) -> Option<PlayerId> {
        let mut entrants = self.entrants.iter();
        entrants.find(|entrant| entrant.part.it)?.player
    }

    /// The name of whoever is it, or nothing while nobody is.
    fn it_name(&self) -> String {
        (self.entrants.iter())
            .find(|entrant| entrant.part.it)
            .map_or_else(String::new, |entrant| entrant.name.clone())
    }

    /// Follows the players on `roll`: their names, who is gone for good, and who joined.
    fn follow_roll(
        &mut self,
        roll: &[Present],
        may_come_back: &dyn Fn(Token) -> bool,
        said: &mut Said,
    ) {
        self.entrants.follow(roll);
        let gone = self.entrants.drop_gone(may_come_back);
        if !gone.is_empty() {
            self.version += 1;
        }
        for gone in gone {
            said.all(format!(
                "{} is out of the game: they left; their time still counts.",
                gone.name
            ));
            self.keep_departed(gone.name, gone.part);
        }
        let least = (self.entrants.iter())
            .map(|entrant| entrant.part.score())
            .min()
            .unwrap_or_default();
        let anyone_it = self.entrants.iter().any(|entrant| entrant.part.it);
        for present in self.entrants.newcomers(roll) {
            let kept = (self.departed.iter())
                .position(|departed| departed.name.eq_ignore_ascii_case(&present.name));
            let standing = if let Some(index) = kept {
                let mut standing = self.departed.remove(index).standing;
                // Still it if nobody was given it while they were gone.
                standing.it &= !anyone_it;
                said.all(format!("{} is back in the game of tag.", present.name));
                standing
            } else {
                said.all(format!("{} joins the game of tag.", present.name));
                Standing {
                    time_it: least,
                    ..Standing::default()
                }
            };
            self.entrants.enter(present, standing);
            self.version += 1;
            said.one(
                present.player,
                format!("Tag is on: {} is it, in orange. Keep away!", self.it_name()),
            );
        }
    }

    /// Keeps the standing of `name`, who left for good, to the end: with whoever plays under
    /// that name now, if they joined again before the session let the old seat go, the larger
    /// of each time kept.
    fn keep_departed(&mut self, name: String, standing: Standing) {
        let mut entrants = self.entrants.iter_mut();
        if let Some(entrant) = entrants.find(|entrant| entrant.name.eq_ignore_ascii_case(&name)) {
            let part = &mut entrant.part;
            part.time_it = part.time_it.max(standing.time_it);
            part.away = part.away.max(standing.away);
            return;
        }
        self.departed.push(Departed { name, standing });
    }

    /// Counts `since` against whoever is it, and against whoever else has no Mario in a level;
    /// and how long whoever is it has been away.
    fn count_time(&mut self, roll: &[Present], since: Duration) {
        let mut it_away = None;
        for entrant in self.entrants.iter_mut() {
            let away = place_on(roll, entrant.player).is_none();
            if entrant.part.it {
                entrant.part.time_it += since;
                it_away = Some(away);
            } else if away {
                entrant.part.away += since;
            }
        }
        self.it_away = match it_away {
            Some(true) => self.it_away + since,
            _ => Duration::ZERO,
        };
        // Those who left are out of a level all the while.
        for departed in &mut self.departed {
            departed.standing.away += since;
        }
    }

    /// Passes it on at random to someone with a Mario in a level, if nobody is it or whoever
    /// is has been away too long; to nobody while nobody else is in a level.
    fn pass_if_away(&mut self, roll: &[Present], said: &mut Said) {
        let has_it = self.entrants.iter().any(|entrant| entrant.part.it);
        if has_it && self.it_away < IT_AWAY_LIMIT {
            return;
        }
        let candidates: Vec<PlayerId> = (self.entrants.iter())
            .filter(|entrant| !entrant.part.it)
            .filter_map(|entrant| entrant.player)
            .filter(|&player| place_on(roll, Some(player)).is_some())
            .collect();
        self.passes += 1;
        let random = self.random.wrapping_add(self.passes);
        let Some(&next) =
            (choose(random, candidates.len(), 1).first()).and_then(|&index| candidates.get(index))
        else {
            return;
        };
        let before = has_it.then(|| self.it_name());
        self.give_it(next);
        let name = self.it_name();
        said.all(match before {
            Some(before) => format!("{before} was away too long: {name} is it now."),
            None => format!("{name} is it now."),
        });
        said.one(next, "You are it! Touch or hit someone to pass it on.");
    }

    /// Makes `player` it, and nobody else.
    fn give_it(&mut self, player: PlayerId) {
        for entrant in self.entrants.iter_mut() {
            entrant.part.it = entrant.player == Some(player);
        }
        for departed in &mut self.departed {
            departed.standing.it = false;
        }
        self.it_away = Duration::ZERO;
        self.no_tag_back = None;
        self.version += 1;
    }

    /// Whether whoever is it may tag `target` at `now`: anyone else in the game, but the one
    /// who just tagged them.
    fn may_tag(&self, target: PlayerId, now: Instant) -> bool {
        let barred = self
            .no_tag_back
            .is_some_and(|(player, until)| player == target && now < until);
        !barred && self.entrants.of(target).is_some_and(|e| !e.part.it)
    }

    /// Tags the nearest player whoever is it touches, by the two players' latest states.
    fn tag_touched(&mut self, roll: &[Present], now: Instant, said: &mut Said) {
        let Some(it) = self.it() else {
            return;
        };
        let Some(from) = place_on(roll, Some(it)) else {
            return;
        };
        let touched = (self.entrants.iter())
            .filter_map(|entrant| entrant.player)
            .filter(|&player| player != it && self.may_tag(player, now))
            .filter_map(|player| Some((player, place_on(roll, Some(player))?)))
            .filter(|(_, at)| touching(&from, at))
            .min_by(|(_, one), (_, other)| across(&from, one).total_cmp(&across(&from, other)));
        if let Some((target, _)) = touched {
            self.tag(it, target, now, said);
        }
    }

    /// Whoever is it, `it`, tags `target`, who is it from now on.
    fn tag(&mut self, it: PlayerId, target: PlayerId, now: Instant, said: &mut Said) {
        let tagger = self.it_name();
        self.give_it(target);
        self.no_tag_back = Some((it, now + NO_TAG_BACK));
        let name = self.it_name();
        said.all(format!("{tagger} tagged {name}: {name} is it!"));
        said.one(
            target,
            format!(
                "You are it! You may not tag {tagger} back for {} s.",
                NO_TAG_BACK.as_secs()
            ),
        );
    }

    /// Why the game is over at `now`, if it is.
    fn ending(&self, now: Instant) -> Option<Ending> {
        if self.entrants.iter().count() < 2 {
            return Some(Ending::TooFew);
        }
        (self.phase == TagPhase::Tagging && now >= self.ends_at).then_some(Ending::TimeUp)
    }

    /// Says how the game ended: why, who loses if time is up, and how long each was it.
    fn finish(&self, ending: &Ending, said: &mut Said) {
        said.all(match ending {
            Ending::TimeUp => "Time is up!".to_owned(),
            Ending::TooFew => "Nobody is left to tag: the game is over.".to_owned(),
            Ending::Stopped(by) => format!("{by} ended the game."),
        });
        let playing =
            (self.entrants.iter()).map(|entrant| (entrant.part.score(), entrant.name.clone()));
        let left = (self.departed.iter()).map(|departed| {
            (
                departed.standing.score(),
                format!("{} (left)", departed.name),
            )
        });
        let mut standing: Vec<(Duration, String)> = playing.chain(left).collect();
        standing.sort_by_key(|(score, _)| *score);
        if let (Ending::TimeUp, Some(&(longest, _))) = (ending, standing.last()) {
            let losers: Vec<String> = (standing.iter())
                .filter(|(score, _)| *score == longest)
                .map(|(_, name)| name.clone())
                .collect();
            let (verb, outcome) = if losers.len() == 1 {
                ("was", "loses")
            } else {
                ("were", "lose")
            };
            said.all(format!(
                "{} {verb} it longest, {}, and {outcome}.",
                listed(&losers),
                clock(longest)
            ));
        }
        let times: Vec<String> = (standing.iter())
            .map(|(score, name)| format!("{name} {}", clock(*score)))
            .collect();
        if !times.is_empty() {
            said.everyone.extend(packed("Time it:", &times));
        }
        said.all("Everyone wears their own colors again.");
    }

    /// Whether the game goes on at `now`; if not, it says how it ended.
    fn going(&self, now: Instant, said: &mut Said) -> Going {
        match self.ending(now) {
            Some(ending) => {
                self.finish(&ending, said);
                Going::Over
            }
            None => Going::On,
        }
    }
}

impl Game for Tag {
    fn tick(
        &mut self,
        roll: &[Present],
        may_come_back: &dyn Fn(Token) -> bool,
        now: Instant,
        said: &mut Said,
    ) -> Going {
        let since = now.saturating_duration_since(self.last_tick);
        self.last_tick = now;
        self.follow_roll(roll, may_come_back, said);
        if self.entrants.iter().count() < 2 {
            return self.going(now, said);
        }
        if self.phase == TagPhase::HeadStart && now >= self.loose_at {
            self.phase = TagPhase::Tagging;
            self.version += 1;
            // Rounded up, as the tick that begins tagging comes a little after `loose_at`.
            let left = self.ends_at.saturating_duration_since(now);
            let minutes = seconds_up(left).div_ceil(60);
            said.all(format!(
                "Tag! {} is it; {minutes} min left.",
                self.it_name()
            ));
        }
        if self.phase == TagPhase::Tagging {
            // Only the time since tagging began, on the tick that begins it.
            let counted = since.min(now.saturating_duration_since(self.loose_at));
            self.count_time(roll, counted);
        }
        self.pass_if_away(roll, said);
        if self.phase == TagPhase::Tagging {
            self.tag_touched(roll, now, said);
        }
        self.going(now, said)
    }

    fn came_back(&mut self, player: PlayerId, shown: Token, given: Token) {
        if self.entrants.came_back(player, shown, given) {
            self.version += 1;
        }
    }

    fn lost(&mut self, player: PlayerId) {
        if self.entrants.lost(player) {
            self.version += 1;
        }
    }

    fn stop(&mut self, by: &str, _now: Instant, said: &mut Said) {
        self.finish(&Ending::Stopped(by.to_owned()), said);
    }

    fn told(&self, now: Instant) -> Mode {
        let left = match self.phase {
            TagPhase::HeadStart => self.loose_at,
            TagPhase::Tagging => self.ends_at,
        }
        .saturating_duration_since(now);
        let seconds = u16::try_from(seconds_up(left)).unwrap_or(MAX_PHASE_SECONDS);
        Mode::Tag(Told {
            phase: self.phase,
            seconds_left: seconds.min(MAX_PHASE_SECONDS),
            it: self.it(),
        })
    }

    fn version(&self) -> u64 {
        self.version
    }

    fn holds_off(&self) -> Rules {
        Rules::ALLOWED.with(Rule::Warps, false)
    }

    fn dress(&self, player: PlayerId, own: Outfit, others: &[Outfit]) -> Option<Outfit> {
        dress_marked(self.is_it(player), own, others)
    }

    fn may_choose(&self, player: PlayerId, outfit: Outfit) -> Result<Option<String>, String> {
        if self.is_it(player) {
            return Ok(Some(format!(
                "You wear {} once you are not it: whoever is it wears orange.",
                outfit.name()
            )));
        }
        if outfit == seekers_outfit() {
            return Err(
                "Whoever is it wears orange while tag is played: choose another color.".to_owned(),
            );
        }
        Ok(None)
    }

    /// No hit of whoever is it, or on them, lands through the head start, and none of theirs
    /// on the one they may not tag back yet, as of the last tick: the hit is judged between
    /// two, with no time of its own.
    fn allows_hit(&self, attacker: PlayerId, target: PlayerId) -> bool {
        let (from_it, on_it) = (self.is_it(attacker), self.is_it(target));
        if self.phase == TagPhase::HeadStart {
            return !(from_it || on_it);
        }
        let barred = self
            .no_tag_back
            .is_some_and(|(player, until)| player == target && self.last_tick < until);
        !(from_it && barred)
    }

    /// A hit of whoever is it on another player they may tag, as of the last tick, as
    /// `allows_hit` judges.
    fn counts_hit(&self, attacker: PlayerId, target: PlayerId) -> bool {
        self.phase == TagPhase::Tagging
            && self.is_it(attacker)
            && self.may_tag(target, self.last_tick)
    }

    /// A hit of whoever is it that lands on another player tags them, as a touch does.
    fn hit_landed(
        &mut self,
        attacker: PlayerId,
        target: PlayerId,
        now: Instant,
        said: &mut Said,
    ) -> Going {
        if self.phase == TagPhase::Tagging && self.is_it(attacker) && self.may_tag(target, now) {
            self.tag(attacker, target, now, said);
        }
        self.going(now, said)
    }
}

#[cfg(test)]
mod tests;
