//! A hunt, a game a session plays (`crate::mode`), as the host starts it with `/hunt`: a few
//! players run, and collect stars together, while everyone else hunts them. The runners win
//! once they have collected the stars asked for between them; the hunters win when no runner is
//! left, or when time is up.
//!
//! For a head start each hunter's own bridge holds their controller still. A runner loses a
//! life each time they die, by the deaths their own states count (`b3313_protocol::Vitals`),
//! and each time a hunter's hit lands on them, which the server took as it takes every hit; for
//! a moment after losing one nothing costs another, and a death soon after a hit cost a life is
//! taken for that hit's, so a hit that kills costs one life, not two. A runner who loses a life
//! with none left is caught, and hunts from then on.
//!
//! A star counts once, by its level, area and parameters, whoever of the runners collected it,
//! had before or not: as the race judges a star (`crate::race`), the server must have the
//! runner's Mario in the star's area and within reach of where it is, where it knew the star
//! as the hunt began by where it was then, and else by where the runner's bridge says it was.
//! Of stars it did not know then, such as one a box gives, one counts in each area in a hunt.
//! A star reported since, seen or collected, is a bridge's word alone, as a changed one could
//! report a star seen where its Mario stands and then collect it; and a flood of such reports
//! may push real stars out of the session's record, which is bounded.
//!
//! While it runs every hunter wears `seekers_outfit` and nobody else may, warps are held off,
//! and no hit lands between two hunters or two runners, nor any during the head start. A
//! hunter's bridge lets them `/goto` a runner all the same, and holds them still a while after
//! (`bridge/src/game_mode.rs`): so a hunter can always reach the hunt, and a runner sees them
//! come.
//!
//! What a changed bridge could do. Nothing is hidden in a hunt, so there is nothing to read. A
//! bridge changed not to hold its hunter still gains the head start's seconds; one changed to
//! `/goto` without the wait gains those. One changed to claim stars needs its Mario beside each
//! where the server knows it, and beside a place of its own choosing for a star the server has
//! never been told of: so it could claim one star that is not there in each area it reaches,
//! which a race could not be won with, as a race is for a star known.

use crate::mode::{
    Attendance, Collected, Ends, Entrants, Game, Going, Judged, NOT_LISTED, Present, Said, choose,
    clock, dress_marked, fitting, listed, may_choose_marked, minutes, number_of, packed,
    seconds_left, two_in_a_level,
};
use crate::people::Target;
use crate::race::is_within_reach;
use crate::stars::KnownStar;
use b3313_protocol::secure::Token;
use b3313_protocol::{Hunt as Told, HuntPhase, Mode, Outfit, PlayerId, Rule, Rules};
use std::time::{Duration, Instant};

/// How long the hunters' bridges hold them still as the hunt begins.
pub const HEAD_START: Duration = Duration::from_secs(10);
/// How long after losing a life nothing costs a runner another.
const SPARED_FOR: Duration = Duration::from_secs(3);
/// How long after a hunter's hit cost a runner a life their death is taken for that hit's, and
/// costs nothing more. A runner's game counts a death once Mario's lives drop, which is at the
/// end of the death animation, as the game warps him out (`bridge/src/vitals.rs`): seconds
/// after the hit that killed him, longer than `SPARED_FOR`. Ten seconds covers that with room;
/// a death of another cause so soon after a hit is forgiven with it.
const DEATH_AFTER_HIT: Duration = Duration::from_secs(10);
/// How long a hunt lasts unless the host says, and the least and most a host may give.
const DEFAULT_LENGTH: Duration = Duration::from_mins(20);
const LENGTHS: (Duration, Duration) = (Duration::from_mins(5), Duration::from_mins(60));
/// How many stars the runners collect to win unless the host says, and the most a host may
/// ask.
const DEFAULT_STARS: u8 = 3;
const MOST_STARS: u8 = 50;
/// How many lives a runner has beyond the one that ends their run unless the host says, and
/// the most a host may give.
const DEFAULT_LIVES: u8 = 1;
const MOST_LIVES: u8 = 9;
/// Up to so many players with a Mario in a level, one runs unless the host says; past it, a
/// quarter of them, rounded down.
const ONE_RUNNER_UP_TO: usize = 4;

/// A `/hunt`: who runs, if the host named any, how many run, how many stars they collect to
/// win, how many lives each has, and how long it lasts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    pub runners: Vec<Target>,
    pub count: Option<u8>,
    pub stars: u8,
    pub lives: u8,
    pub length: Duration,
}

impl Start {
    /// Reads what follows `/hunt`: players, by name or number with commas between, a number
    /// of runners, stars and lives as `2 runners`, `5 stars` and `0 lives`, and a length in
    /// minutes as `20m`, in any order.
    ///
    /// # Errors
    /// Fails, with a line for whoever typed it, on a setting out of its range or given twice.
    pub fn parse(words: &str) -> Result<Self, String> {
        let (mut count, mut stars, mut lives, mut length) = (None, None, None, None);
        let mut named = Vec::new();
        let mut words = words.split_whitespace().peekable();
        while let Some(word) = words.next() {
            let lower = word.to_ascii_lowercase();
            if let Some(number) = number_of(&lower) {
                let what = words.peek().map(|next| next.to_ascii_lowercase());
                let slot = match what.as_deref() {
                    Some("runner" | "runners") => &mut count,
                    Some("star" | "stars") => &mut stars,
                    Some("life" | "lives") => &mut lives,
                    // A number alone is a player's.
                    _ => {
                        named.push(word);
                        continue;
                    }
                };
                if slot.replace(number).is_some() {
                    let what = what.unwrap_or_default();
                    return Err(format!("/hunt takes one number of {what}."));
                }
                words.next();
            } else if let Some(minutes) = minutes(&lower) {
                if length.replace(minutes).is_some() {
                    return Err("/hunt takes one length.".to_owned());
                }
            } else {
                named.push(word);
            }
        }
        let length = length.unwrap_or(DEFAULT_LENGTH);
        if !(LENGTHS.0..=LENGTHS.1).contains(&length) {
            return Err(format!(
                "A hunt is {} to {} minutes long, as 20m.",
                LENGTHS.0.as_secs() / 60,
                LENGTHS.1.as_secs() / 60
            ));
        }
        let in_range = |number: Option<u64>, default: u8, (least, most): (u8, u8)| {
            let number = number.unwrap_or(u64::from(default));
            u8::try_from(number)
                .ok()
                .filter(|number| (least..=most).contains(number))
        };
        let stars = in_range(stars, DEFAULT_STARS, (1, MOST_STARS))
            .ok_or_else(|| format!("Runners collect 1 to {MOST_STARS} stars, as 3 stars."))?;
        let lives = in_range(lives, DEFAULT_LIVES, (0, MOST_LIVES))
            .ok_or_else(|| format!("Runners have 0 to {MOST_LIVES} lives, as 1 life."))?;
        let count = match count {
            None => None,
            Some(count) => Some(
                in_range(Some(count), 1, (1, 15))
                    .ok_or_else(|| "A hunt has 1 to 15 runners, as 2 runners.".to_owned())?,
            ),
        };
        let named = named.join(" ");
        let runners = (named.split(','))
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(|name| {
                name.parse()
                    .map_or_else(|_| Target::Name(name.to_owned()), Target::Number)
            })
            .collect();
        Ok(Self {
            runners,
            count,
            stars,
            lives,
            length,
        })
    }
}

/// How many run unless the host says, among `playing` with a Mario in a level.
const fn default_runners(playing: usize) -> usize {
    if playing <= ONE_RUNNER_UP_TO {
        1
    } else {
        playing / 4
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Runner,
    Hunter,
}

/// What the game keeps of each entrant.
#[derive(Debug)]
struct Standing {
    side: Side,
    /// Lives left beyond the one that ends their run.
    lives: u8,
    /// Until when nothing costs them a life, having just lost one.
    spared_until: Option<Instant>,
    /// When a hunter's hit last cost them a life, until their death after it is taken.
    hit_at: Option<Instant>,
    /// How many stars they collected that counted.
    stars: u32,
}

impl Standing {
    const fn new(side: Side, lives: u8) -> Self {
        Self {
            side,
            lives,
            spared_until: None,
            hit_at: None,
            stars: 0,
        }
    }
}

/// A runner caught: who, by whom if a hunter's hit did it, and how long after the hunt began.
#[derive(Debug)]
struct Caught {
    runner: String,
    by: Option<String>,
    after: Duration,
}

/// Why a hunt ended.
pub(crate) enum Ending {
    StarsCollected,
    AllCaught,
    NoRunners,
    NoHunters,
    TimeUp,
    Stopped(String),
}

/// A hunt under way.
#[derive(Debug)]
pub(crate) struct Hunt {
    entrants: Entrants<Standing>,
    phase: HuntPhase,
    began: Instant,
    loose_at: Instant,
    ends_at: Instant,
    /// How many stars the runners collect to win, and those that counted, by level, area and
    /// parameters.
    goal: u8,
    collected: Vec<(i16, u8, u32)>,
    /// The stars the session knew of as the hunt began, where it knew them.
    known: Vec<KnownStar>,
    /// The areas where a star not among `known` counted: one counts in each, as where such a
    /// star was is the runner's bridge's word alone.
    unknown_counted: Vec<(i16, u8)>,
    caught: Vec<Caught>,
    /// Whether the last runner to stop running left the game, and was not caught.
    runner_left_last: bool,
    version: u64,
}

/// "1 runner" or "3 runners", for so many.
fn runners(count: usize) -> String {
    match count {
        1 => "1 runner".to_owned(),
        count => format!("{count} runners"),
    }
}

/// "1 life" or "no lives", for so many.
fn lives(count: u8) -> String {
    match count {
        0 => "no lives".to_owned(),
        1 => "1 life".to_owned(),
        count => format!("{count} lives"),
    }
}

impl Hunt {
    /// A hunt begun at `now` as `start` asks, by the players on `roll`, with `named` among
    /// those who run, and as many more as asked chosen by `random` among those with a Mario
    /// in a level, for the stars the session knows of, `known`, and others. What everyone and
    /// each side is told goes into `said`.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, while fewer than two players have a Mario in a
    /// level, if a runner named is not listed, or if so many would run that nobody in a level
    /// is left to hunt.
    pub(crate) fn new(
        start: &Start,
        roll: &[Present],
        named: &[PlayerId],
        known: &[KnownStar],
        (random, now): (u64, Instant),
        said: &mut Said,
    ) -> Result<Self, String> {
        let playing = two_in_a_level("A hunt", roll)?;
        let mut chosen: Vec<PlayerId> = Vec::new();
        for &player in named {
            if !roll.iter().any(|present| present.player == player) {
                return Err(NOT_LISTED.to_owned());
            }
            if !chosen.contains(&player) {
                chosen.push(player);
            }
        }
        let asked = start.count.map(usize::from);
        let wanted = asked.unwrap_or_else(|| default_runners(playing.len()));
        let wanted = wanted.max(chosen.len());
        // Those in a level not named: the rest of the runners are chosen among them, and one
        // at the least must be left to hunt. A runner named may be at a menu.
        let others: Vec<&&Present> = (playing.iter())
            .filter(|present| !chosen.contains(&present.player))
            .collect();
        let more = wanted.saturating_sub(chosen.len());
        if more >= others.len() {
            // Counted by those who could hunt, as a runner named may be at a menu.
            let most = (chosen.len() + others.len()).saturating_sub(1);
            let left = match others.len() {
                0 => "Nobody in a level would be left to hunt".to_owned(),
                1 => "Only 1 player in a level could hunt, and someone must".to_owned(),
                count => format!("{count} players in a level could hunt, and someone must"),
            };
            return Err(format!("{left}: at most {most} can run."));
        }
        for index in choose(random, others.len(), more) {
            chosen.extend(others.get(index).map(|present| present.player));
        }
        let mut entrants = Entrants::default();
        for present in roll {
            let side = if chosen.contains(&present.player) {
                Side::Runner
            } else {
                Side::Hunter
            };
            entrants.enter(present, Standing::new(side, start.lives));
        }
        let loose_at = now + HEAD_START;
        let game = Self {
            entrants,
            phase: HuntPhase::HeadStart,
            began: now,
            loose_at,
            ends_at: loose_at + start.length,
            goal: start.stars,
            collected: Vec::new(),
            known: known.to_vec(),
            unknown_counted: Vec::new(),
            caught: Vec::new(),
            runner_left_last: false,
            version: 0,
        };
        game.announce(start, said);
        Ok(game)
    }

    /// Says what the hunt is to everyone, and to each side what it does.
    fn announce(&self, start: &Start, said: &mut Said) {
        let names: Vec<String> = (self.entrants.iter())
            .filter(|entrant| entrant.part.side == Side::Runner)
            .map(|entrant| entrant.name.clone())
            .collect();
        let run = if names.len() == 1 { "runs" } else { "run" };
        let line = format!(
            "Hunt! {} {run}; everyone else hunts, in orange.",
            listed(&names)
        );
        said.everyone.extend(fitting(line, || {
            let mut lines = packed("Hunt! Running:", &names);
            lines.push("Everyone else hunts, in orange.".to_owned());
            lines
        }));
        let goal = match start.stars {
            1 => "1 star".to_owned(),
            count => format!("{count} stars"),
        };
        let each = if names.len() == 1 { "" } else { " each" };
        said.all(format!(
            "Runners: collect {goal} in {} min. {} to spare{each}.",
            start.length.as_secs() / 60,
            capitalized(&lives(start.lives))
        ));
        let head_start = HEAD_START.as_secs();
        for entrant in self.entrants.iter() {
            let Some(player) = entrant.player else {
                continue;
            };
            match entrant.part.side {
                Side::Hunter => said.one(
                    player,
                    format!(
                        "You hunt: your Mario is held still for {head_start} s. Hit a runner; \
                         /goto one to catch up."
                    ),
                ),
                Side::Runner => said.one(
                    player,
                    "You run! Each death, and each hunter's hit, costs a life.",
                ),
            }
        }
    }

    fn side(&self, player: PlayerId) -> Option<Side> {
        self.entrants.of(player).map(|entrant| entrant.part.side)
    }

    fn count(&self, side: Side) -> usize {
        self.entrants.count(|part| part.side == side)
    }

    /// Follows the players on `roll`: their names, who died, who is gone for good, and who
    /// joined, who hunts.
    fn follow_roll(
        &mut self,
        roll: &[Present],
        may_come_back: &dyn Fn(Token) -> bool,
        now: Instant,
        said: &mut Said,
    ) {
        for (player, _) in self.entrants.follow(roll) {
            self.lose_life(player, None, now, said);
        }
        for gone in self.entrants.drop_gone(may_come_back, now) {
            said.all(format!("{} is out of the game: they left.", gone.name));
            if gone.part.side == Side::Runner {
                self.runner_left_last = true;
            }
        }
        for present in self.entrants.newcomers(roll) {
            self.entrants.enter(present, Standing::new(Side::Hunter, 0));
            said.all(format!("{} joins the hunt as a hunter.", present.name));
            let left = runners(self.count(Side::Runner));
            said.one(
                present.player,
                format!("A hunt is on: you hunt, in orange. {left} left to catch."),
            );
        }
    }

    /// The runner `player` loses a life, to a hit of the hunter called `by` or to a death,
    /// unless they lost one a moment ago, or it is the death a hit that cost one brought; with
    /// none left, they are caught.
    fn lose_life(&mut self, player: PlayerId, by: Option<&str>, now: Instant, said: &mut Said) {
        let Some(entrant) = self.entrants.of_mut(player) else {
            return;
        };
        if entrant.part.side != Side::Runner {
            return;
        }
        if by.is_none() {
            // Only the first death after a hit is taken for it.
            let hit_at = entrant.part.hit_at.take();
            if hit_at.is_some_and(|at| now < at + DEATH_AFTER_HIT) {
                return;
            }
        }
        if entrant.part.spared_until.is_some_and(|until| now < until) {
            return;
        }
        entrant.part.spared_until = Some(now + SPARED_FOR);
        if by.is_some() {
            entrant.part.hit_at = Some(now);
        }
        let name = entrant.name.clone();
        if let Some(left) = entrant.part.lives.checked_sub(1) {
            entrant.part.lives = left;
            let left = if left == 0 {
                "none".to_owned()
            } else {
                left.to_string()
            };
            said.all(match by {
                Some(hunter) => format!("{hunter} hit {name}, who lost a life: {left} left."),
                None => format!("{name} died and lost a life: {left} left."),
            });
            return;
        }
        entrant.part.side = Side::Hunter;
        self.version += 1;
        self.runner_left_last = false;
        let left = match self.count(Side::Runner) {
            0 => "no runner".to_owned(),
            count => runners(count),
        };
        said.all(match by {
            Some(hunter) => format!("{hunter} caught {name}, who hunts now; {left} left."),
            None => format!("{name} died with no lives left and hunts now; {left} left."),
        });
        self.caught.push(Caught {
            runner: name,
            by: by.map(str::to_owned),
            after: now.saturating_duration_since(self.began),
        });
    }
}

impl Ends for Hunt {
    type Ending = Ending;

    fn ending(&self, now: Instant) -> Option<Ending> {
        if self.collected.len() >= usize::from(self.goal) {
            return Some(Ending::StarsCollected);
        }
        if self.count(Side::Runner) == 0 {
            return Some(if self.runner_left_last {
                Ending::NoRunners
            } else {
                Ending::AllCaught
            });
        }
        if self.count(Side::Hunter) == 0 {
            return Some(Ending::NoHunters);
        }
        (self.phase == HuntPhase::Hunting && now >= self.ends_at).then_some(Ending::TimeUp)
    }

    /// Says how the hunt ended: why, who won, the stars each runner collected, and who was
    /// caught, in order.
    fn finish(&self, ending: &Ending, said: &mut Said) {
        let count = self.collected.len();
        let stars = |count: usize| match count {
            1 => "1 star".to_owned(),
            count => format!("{count} stars"),
        };
        said.all(match ending {
            Ending::StarsCollected => {
                format!("The runners collected {}: the runners win!", stars(count))
            }
            Ending::AllCaught => "Every runner was caught: the hunters win!".to_owned(),
            Ending::NoRunners => "No runner is left: the hunters win.".to_owned(),
            Ending::NoHunters => "No hunter is left: the hunt is over.".to_owned(),
            Ending::TimeUp => format!(
                "Time is up, {count} of {} stars collected: the hunters win!",
                self.goal
            ),
            Ending::Stopped(by) => format!("{by} ended the hunt."),
        });
        let collected: Vec<String> = (self.entrants.iter())
            .filter(|entrant| entrant.part.stars > 0)
            .map(|entrant| format!("{} {}", entrant.name, entrant.part.stars))
            .collect();
        if !collected.is_empty() {
            let lead = format!("Stars, {count} of {}:", self.goal);
            said.everyone.extend(packed(&lead, &collected));
        }
        if !self.caught.is_empty() {
            let caught: Vec<String> = (self.caught.iter())
                .map(|one| match &one.by {
                    Some(by) => format!("{} by {by} at {}", one.runner, clock(one.after)),
                    None => format!("{} at {}", one.runner, clock(one.after)),
                })
                .collect();
            said.everyone.extend(packed("Caught:", &caught));
        }
        said.all("Everyone wears their own colors again.");
    }
}

/// `text` with its first letter a capital.
fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

impl Game for Hunt {
    fn tick(
        &mut self,
        roll: &[Present],
        may_come_back: &dyn Fn(Token) -> bool,
        now: Instant,
        said: &mut Said,
    ) -> Going {
        self.follow_roll(roll, may_come_back, now, said);
        if self.phase == HuntPhase::HeadStart && now >= self.loose_at {
            self.phase = HuntPhase::Hunting;
            self.version += 1;
            let minutes = self.ends_at.saturating_duration_since(now).as_secs() / 60;
            said.all(format!("The hunters are loose! {minutes} min left."));
        }
        self.going(now, said)
    }

    fn entrants(&mut self) -> &mut dyn Attendance {
        &mut self.entrants
    }

    fn stop(&mut self, by: &str, _now: Instant, said: &mut Said) {
        self.finish(&Ending::Stopped(by.to_owned()), said);
    }

    fn told(&self, now: Instant) -> Mode {
        let until = match self.phase {
            HuntPhase::HeadStart => self.loose_at,
            HuntPhase::Hunting => self.ends_at,
        };
        Mode::Hunt(Told {
            phase: self.phase,
            seconds_left: seconds_left(until, now),
            runners: self.entrants.players(|part| part.side == Side::Runner),
            hunters: self.entrants.players(|part| part.side == Side::Hunter),
        })
    }

    fn version(&self) -> u64 {
        self.version + self.entrants.renumbered()
    }

    fn holds_off(&self) -> Rules {
        Rules::ALLOWED.with(Rule::Warps, false)
    }

    fn dress(&self, player: PlayerId, own: Outfit, others: &[Outfit]) -> Option<Outfit> {
        dress_marked(self.side(player)? == Side::Hunter, own, others)
    }

    fn may_choose(&self, player: PlayerId, outfit: Outfit) -> Result<Option<String>, String> {
        let hunts = self.side(player).map(|side| side == Side::Hunter);
        may_choose_marked(hunts, outfit, "Hunters")
    }

    fn allows_hit(&self, attacker: PlayerId, target: PlayerId) -> bool {
        match (self.side(attacker), self.side(target)) {
            (Some(one), Some(other)) if one == other => false,
            (Some(_), Some(_)) => self.phase == HuntPhase::Hunting,
            _ => true,
        }
    }

    /// A hunter's hit on a runner, which costs a life; `allows_hit` keeps it to the hunting.
    fn counts_hit(&self, attacker: PlayerId, target: PlayerId) -> bool {
        let sides = (self.side(attacker), self.side(target));
        sides == (Some(Side::Hunter), Some(Side::Runner))
    }

    /// A hunter's hit that lands on a runner costs them a life.
    fn hit_landed(
        &mut self,
        attacker: PlayerId,
        target: PlayerId,
        now: Instant,
        said: &mut Said,
    ) -> Going {
        if self.counts_hit(attacker, target) {
            let hunter = (self.entrants.of(attacker)).map_or_else(String::new, |e| e.name.clone());
            self.lose_life(target, Some(&hunter), now, said);
        }
        self.going(now, said)
    }

    /// A star a runner collected counts once toward the runners' goal, where the server has
    /// them beside it; of those the session did not know of as the hunt began, one in each
    /// area.
    fn star_collected(
        &mut self,
        collected: &Collected<'_>,
        now: Instant,
        said: &mut Said,
    ) -> Judged {
        let star = collected.star;
        let key = (star.level, star.area, star.parameters);
        if self.side(collected.player) != Some(Side::Runner) || self.collected.contains(&key) {
            return Judged::Nothing;
        }
        match self.known.iter().find(|known| known.is(star)) {
            Some(known) if !is_within_reach(known.position, &collected.at) => {
                return Judged::Refused;
            }
            Some(_) => {}
            None => {
                let area = (star.level, star.area);
                if self.unknown_counted.contains(&area) {
                    said.one(
                        collected.player,
                        "Of stars the server never saw, one counts in each area: not this one.",
                    );
                    return Judged::Refused;
                }
                self.unknown_counted.push(area);
            }
        }
        self.collected.push(key);
        if let Some(entrant) = self.entrants.of_mut(collected.player) {
            entrant.part.stars += 1;
        }
        said.all(format!(
            "{} collected a star: {} of {}.",
            collected.name,
            self.collected.len(),
            self.goal
        ));
        match self.going(now, said) {
            Going::On => Judged::Counted,
            Going::Over => Judged::Won,
        }
    }
}

#[cfg(test)]
mod tests;
