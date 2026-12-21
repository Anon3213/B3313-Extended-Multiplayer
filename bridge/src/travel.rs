//! Where the local Mario goes when he is sent: to a level and an area, to another player, after
//! another player, or on foot to a point. A bot sends him through the bridge's bot API
//! (`bots`), and a player with a command in the chat (`command`): `/warp`, `/goto`, `/follow`
//! and `/stop`, which this player's own bridge carries out and the server never sees.
//!
//! A warp is the game's own: the bridge writes where to, as a painting or a pipe would, and the
//! game goes there (`game::warp`). A level is started afresh, as from the file select, because a
//! warp to a node an area lacks stops the game, and only the level loaded now can be asked
//! which nodes its areas have; within it, the area is then reached by one of its own nodes.
//!
//! On foot, Mario is steered by the stick, which the game turns by the camera's angle, as a
//! player's would be (`stick_toward`); he jumps when he is stuck or the way goes up. Following
//! a player who leaves the area, he goes to where they were last seen and jumps there, which
//! takes him through a painting or a door as it took them, and warps after them if that does
//! not take him there soon.

mod moves;
mod orders;
mod places;
mod steer;
#[cfg(test)]
mod tests;
mod warping;

pub use moves::{GameMoves, Moves};
pub use orders::{
    BRIDGE_COMMANDS, COMMANDS_HELP, Order, Origin, Report, STOPPED_FOR_GAME, STOPPED_FOR_WARPS,
    WARPS_OFF_FOR_GAME, WARPS_TURNED_OFF, command,
};
pub(crate) use places::check_place;
pub use places::{LEVELS, warp_levels};
pub use steer::{flat_distance, stick_toward, stick_value};

use crate::game::{GamePosition, Mario};
use crate::mailbox::HeldPad;
use crate::named::{self, Unnamed};
use b3313_protocol::PlayerId;
use places::{cannot_enter, cannot_start};
use std::f32::consts::TAU;
use std::io;
use std::time::{Duration, Instant};
use steer::Steer;
use warping::{WarpStep, Warping};

/// The controller's A button, which jumps.
pub const A_BUTTON: u16 = 0x8000;
/// The controller's Start button, which goes on from the title screen and the file select.
pub const START_BUTTON: u16 = 0x1000;
/// How often a button is pressed to get into a level from the game's menus: long enough for a
/// menu or a text box to act on one press before the next, as the test scripts press them.
const ENTER_PRESS_EVERY: Duration = Duration::from_secs(1);
/// How long pressing through the menus is kept at before it is given up.
const ENTER_LIMIT: Duration = Duration::from_secs(180);
/// How far the stick is pushed, of the 80 or so a real one reaches: Mario runs.
pub const STICK_EDGE: f32 = 80.0;
/// How many of the game's frames each hold lasts: more than pass between two of the bridge's
/// turns in the test emulators, which run the game at 2.6 times its speed, so Mario is never
/// let go between them, and few enough that he stops soon after the bridge does.
const HOLD_FRAMES: u16 = 8;
/// How long a jump holds A, and how long after one before the next.
const JUMP_FOR: Duration = Duration::from_millis(250);
const JUMP_EVERY: Duration = Duration::from_millis(700);
/// Mario is stuck when he has moved less than this in `STUCK_AFTER` with the stick held.
const STUCK_DISTANCE: f32 = 40.0;
const STUCK_AFTER: Duration = Duration::from_secs(1);
/// A point higher than him by this, within the next distance, is jumped up to.
const CLIMB_HEIGHT: f32 = 150.0;
const CLIMB_REACH: f32 = 600.0;
/// Near enough to a point gone to, and to a player followed.
const ARRIVED_WITHIN: f32 = 100.0;
const FOLLOW_NEAR: f32 = 300.0;
/// Near enough to where a followed player left to jump there, as into a painting.
const EXIT_REACH: f32 = 150.0;
/// How long a follower tries to leave by where the player left, before warping after them.
const EXIT_PATIENCE: Duration = Duration::from_secs(15);
/// A walk that comes no nearer by `PROGRESS` in `GIVE_UP_AFTER` is not getting there: going to
/// a point fails, and following puts Mario beside the player.
const PROGRESS: f32 = 200.0;
const GIVE_UP_AFTER: Duration = Duration::from_secs(20);
/// How long a warp may take before it is written again, as the game does not take one while
/// it is busy with another thing, and before it is given up.
const WARP_AGAIN_AFTER: Duration = Duration::from_secs(5);
const WARP_LIMIT: Duration = Duration::from_secs(30);
/// How long Mario is left to come out of a warp before he is put beside a player gone to.
const SETTLE_FOR: Duration = Duration::from_millis(1500);
/// How long a followed player may be out of sight, at a menu or gone, before following ends.
const LOST_AFTER: Duration = Duration::from_secs(20);
/// How high above a player Mario is put beside them, so he lands on their floor, and how far
/// behind them.
const PLACE_ABOVE: f32 = 50.0;
const BEHIND: f32 = 100.0;

/// Another player as this bridge last drew them.
#[derive(Clone, Debug, PartialEq)]
pub struct Other {
    pub player: PlayerId,
    pub name: String,
    pub place: (i16, u8),
    pub position: [f32; 3],
    /// The way they face, in the game's angle units.
    pub yaw: i16,
}

impl Other {
    /// Where Mario is put to be beside them: a little behind them, on the floor they came
    /// over, and not on the very spot, where each would hide the other. None if the game can
    /// hold no Mario there.
    fn beside(&self) -> Option<GamePosition> {
        let [x, y, z] = self.position;
        let facing = f32::from(self.yaw) * TAU / 65536.0;
        GamePosition::new([
            x - BEHIND * facing.sin(),
            y + PLACE_ABOVE,
            z - BEHIND * facing.cos(),
        ])
    }
}

/// What the bridge sees of the game at one of its turns.
#[derive(Clone, Copy, Debug)]
pub struct Seen<'a> {
    pub now: Instant,
    /// Whether the game is in a level with its Mario running: not at a menu, paused or between
    /// areas.
    pub playing: bool,
    /// Whether the game is in a level at all, Mario running or not: not at the title screen
    /// or another of its menus.
    pub in_level: bool,
    /// Whether the game is paused, its pause menu up, where pressing A would choose for the
    /// player, as to leave the course.
    pub paused: bool,
    pub place: (i16, u8),
    /// How many areas the game has loaded since it started, which rises when a warp lands.
    pub area_loads: u32,
    pub mario: Mario,
    pub others: &'a [Other],
    /// Which version of B3313 the game is, by the number its ROM marks itself with
    /// (`b3313_protocol::game`); 0 if it is not known.
    pub game: u8,
}

/// The player an order is after, by their name, taking the number they have now. Joining again
/// after a server restarts gives players new numbers, and an order kept through it would
/// otherwise go after whoever has the old one. The number alone is no sign of the player: they
/// may be at a menu, or not back yet, while someone else has it; and one who renames is lost,
/// as one who leaves is.
fn find_again<'a>(others: &'a [Other], player: &mut PlayerId, name: &str) -> Option<&'a Other> {
    let other = others.iter().find(|other| other.name == name)?;
    *player = other.player;
    Some(other)
}

/// The player `name` names of those in a level, as `named::find` finds one.
pub(crate) fn find<'a>(others: &'a [Other], name: &str) -> Result<&'a Other, String> {
    named::find(
        others,
        name,
        |other| other.player,
        |other| other.name.as_str(),
    )
    .map_err(|unnamed| match unnamed {
        Unnamed::NoNumber(number) => format!("Player {number} is in no level."),
        Unnamed::NoName => format!("Nobody in a level is called {name}."),
        Unnamed::Several(names) => format!("{name} could be {}.", names.join(" or ")),
    })
}

/// A walk that is not getting nearer, by its best distance so far and when that was.
#[derive(Debug, Default)]
struct Progress {
    best: Option<(f32, Instant)>,
}

impl Progress {
    /// Notes the distance left; whether it has come no nearer by `PROGRESS` for too long.
    fn is_stalled(&mut self, distance: f32, now: Instant) -> bool {
        match self.best {
            Some((best, _)) if distance < best - PROGRESS => self.best = Some((distance, now)),
            Some((_, since)) => return now.saturating_duration_since(since) >= GIVE_UP_AFTER,
            None => self.best = Some((distance, now)),
        }
        false
    }
}

/// Following a player.
#[derive(Debug)]
struct Following {
    player: PlayerId,
    name: String,
    /// Where the player was last seen, and when: first as the order was given, so that one
    /// gone before the next look is given up on in time too.
    last: Option<((i16, u8), [f32; 3], Instant)>,
    /// Where they left an area, which, and since when Mario has tried to leave by it: an exit
    /// of an area Mario is no longer in is none.
    exit: Option<((i16, u8), [f32; 3], Instant)>,
    warping: Option<Warping>,
    progress: Progress,
}

/// What Mario was sent to do.
#[derive(Debug)]
enum Kind {
    Warp(Warping),
    Goto {
        player: PlayerId,
        name: String,
        warping: Option<Warping>,
        /// Until when Mario is left to come out of a warp before he is put beside them.
        settle_until: Option<Instant>,
    },
    Follow(Following),
    Go {
        to: [f32; 3],
        progress: Progress,
    },
    /// Into a level from the game's menus first, for an order given there.
    Enter(Entering),
}

/// Pressing through the game's menus into a level, to carry out an order then.
#[derive(Debug)]
struct Entering {
    then: Order,
    /// Whether Start is pressed next at a menu, where Start and A are pressed in turn.
    start_next: bool,
    next_press: Instant,
    until: Instant,
}

impl Entering {
    fn new(then: Order, now: Instant) -> Self {
        Self {
            then,
            start_next: true,
            next_press: now,
            until: now + ENTER_LIMIT,
        }
    }

    /// The button to press now, if one is due: in a level, as at an act's choice or in a text
    /// box, A; at a menu, Start and A in turn, which take the title screen and the file select.
    fn press(&mut self, seen: &Seen<'_>) -> Option<u16> {
        if seen.now < self.next_press {
            return None;
        }
        self.next_press = seen.now + ENTER_PRESS_EVERY;
        let start = !seen.in_level && self.start_next;
        self.start_next = !start;
        Some(if start { START_BUTTON } else { A_BUTTON })
    }
}

impl Kind {
    /// What it is, in a few words.
    fn describe(&self) -> String {
        match self {
            Self::Enter(entering) => match &entering.then {
                Order::Warp {
                    level,
                    area: Some(area),
                } => format!("getting into the game to warp to {level}-{area}"),
                Order::Warp { level, area: None } => {
                    format!("getting into the game to warp to level {level}")
                }
                Order::Goto(name) => format!("getting into the game to go to {name}"),
                Order::Follow(name) => format!("getting into the game to follow {name}"),
                Order::Go(_) | Order::Exit(_) | Order::Stop => "getting into the game".to_owned(),
            },
            Self::Warp(warping) => match (warping.area, warping.node) {
                (Some(area), Some(_)) => format!("leaving by an exit to {}-{area}", warping.level),
                (Some(area), None) => format!("warping to {}-{area}", warping.level),
                (None, _) => format!("warping to level {}", warping.level),
            },
            Self::Goto { name, .. } => format!("going to {name}"),
            Self::Follow(following) => format!("following {}", following.name),
            Self::Go { to, .. } => format!("going to {:.0} {:.0} {:.0}", to[0], to[1], to[2]),
        }
    }
}

#[derive(Debug)]
struct Task {
    kind: Kind,
    origin: Origin,
}

/// What a turn of a task came to.
enum Turn {
    Going,
    Done(String),
    Failed(String),
}

/// `words` with its first letter a capital.
fn sentence(words: &str) -> String {
    let mut characters = words.chars();
    characters
        .next()
        .map_or_default(|first| first.to_uppercase().chain(characters).collect())
}

/// Mario's travels: the order he is carrying out, if any.
#[derive(Debug, Default)]
pub struct Travel {
    task: Option<Task>,
    steer: Steer,
    /// Whether the controller is held now, and must be let go when nothing needs it.
    holding: bool,
    /// The level and area a warp that found its own way in last arrived in, until taken.
    reached: Option<(i16, u8)>,
}

impl Travel {
    /// What Mario is doing, in a few words, if anything.
    #[must_use]
    pub fn doing(&self) -> Option<String> {
        Some(self.task.as_ref()?.kind.describe())
    }

    /// Who sent Mario on what he is doing, if anything.
    #[must_use]
    pub fn origin(&self) -> Option<Origin> {
        Some(self.task.as_ref()?.origin)
    }

    /// The level and area a warp arrived in since the last call, if one did by a node of the
    /// area it found itself, as `/warp` does and a game's trip will: a place a warp can take
    /// anyone to, which an exit's node, the area's own choice, does not show.
    pub fn take_reached(&mut self) -> Option<(i16, u8)> {
        self.reached.take()
    }

    /// Whether what Mario is doing warps him, or may: anything but a walk, the menus pressed
    /// through for a warp among it.
    #[must_use]
    pub fn may_warp(&self) -> bool {
        self.task
            .as_ref()
            .is_some_and(|task| !matches!(task.kind, Kind::Go { .. }))
    }

    /// Ends what Mario is doing, its sender told `words`, and lets go of the controller.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn halt(&mut self, words: &str, moves: &mut impl Moves) -> io::Result<Vec<Report>> {
        let reports = self.end(words);
        self.let_go(moves)?;
        Ok(reports)
    }

    /// Takes an order: what Mario starts doing, in words, or why he cannot. Whatever he was
    /// doing ends, and its sender is told so in the reports returned.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn order(
        &mut self,
        order: Order,
        origin: Origin,
        seen: &Seen<'_>,
        moves: &mut impl Moves,
    ) -> io::Result<(Result<String, String>, Vec<Report>)> {
        let kind = match order {
            // An exit is one of the loaded area's own, which only the game can be asked for.
            Order::Exit(node) if seen.playing && !seen.paused => {
                Warping::through(&moves.areas()?, seen, node)
                    .map(|warping| Some(Kind::Warp(warping)))
            }
            order => Self::kind_for(order, seen),
        };
        let kind = match kind {
            Ok(Some(kind)) => kind,
            Ok(None) => {
                let reports = self.end("Stopped.");
                self.let_go(moves)?;
                return Ok((Ok("Stopped.".to_owned()), reports));
            }
            Err(why) => return Ok((Err(why), Vec::new())),
        };
        let reports = self.end("Sent elsewhere.");
        self.steer.rest();
        let doing = sentence(&kind.describe());
        self.task = Some(Task { kind, origin });
        Ok((Ok(format!("{doing}.")), reports))
    }

    /// What an order sends Mario to do; none to stop.
    fn kind_for(order: Order, seen: &Seen<'_>) -> Result<Option<Kind>, String> {
        if order == Order::Stop {
            return Ok(None);
        }
        if seen.paused {
            return Err("The game is paused: go on with it first.".to_owned());
        }
        if !seen.playing {
            // From a menu, or a text box, into a level first, where the order is carried out;
            // a point to walk to means nothing until Mario is in an area.
            return match order {
                Order::Warp { level, area } => {
                    check_place(level, area)?;
                    Ok(Some(Kind::Enter(Entering::new(order, seen.now))))
                }
                Order::Goto(_) | Order::Follow(_) => {
                    Ok(Some(Kind::Enter(Entering::new(order, seen.now))))
                }
                Order::Go(_) | Order::Exit(_) => Err("Mario is not in a level now.".to_owned()),
                Order::Stop => Ok(None),
            };
        }
        Ok(Some(match order {
            Order::Stop => return Ok(None),
            Order::Warp { level, area } => {
                check_place(level, area)?;
                // Refused at once, with the reason, rather than after "Warping to ...".
                if level != seen.place.0
                    && let Some(why) = cannot_start(seen.game, level)
                {
                    return Err(why);
                }
                if let Some(why) = area.and_then(|area| cannot_enter(seen.game, level, area)) {
                    return Err(why);
                }
                Kind::Warp(Warping::to(level, area, seen.place))
            }
            Order::Goto(name) => {
                let other = find(seen.others, &name)?;
                Kind::Goto {
                    player: other.player,
                    name: other.name.clone(),
                    warping: None,
                    settle_until: None,
                }
            }
            Order::Follow(name) => {
                let other = find(seen.others, &name)?;
                Kind::Follow(Following {
                    player: other.player,
                    name: other.name.clone(),
                    last: Some((other.place, other.position, seen.now)),
                    exit: None,
                    warping: None,
                    progress: Progress::default(),
                })
            }
            Order::Go(to) if to.iter().all(|value| value.is_finite()) => Kind::Go {
                to,
                progress: Progress::default(),
            },
            Order::Go(_) => return Err("That is no point.".to_owned()),
            // Taken by `order`, which has the game to ask, before it comes here.
            Order::Exit(_) => return Err("The game cannot be asked for its exits now.".to_owned()),
        }))
    }

    /// Ends what Mario was doing, if anything, with the report for its sender.
    fn end(&mut self, words: &str) -> Vec<Report> {
        self.task
            .take()
            .map(|old| Report {
                origin: old.origin,
                done: false,
                words: words.to_owned(),
            })
            .into_iter()
            .collect()
    }

    /// One turn: Mario goes on with what he is doing, and the reports say what ended.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read or written.
    pub fn step(&mut self, seen: &Seen<'_>, moves: &mut impl Moves) -> io::Result<Vec<Report>> {
        let Some(mut task) = self.task.take() else {
            return Ok(Vec::new());
        };
        let (done, words) = match self.turn(&mut task.kind, seen, moves)? {
            Turn::Going => {
                self.task = Some(task);
                return Ok(Vec::new());
            }
            Turn::Done(words) => (true, words),
            Turn::Failed(words) => (false, words),
        };
        self.let_go(moves)?;
        Ok(vec![Report {
            origin: task.origin,
            done,
            words,
        }])
    }

    fn turn(
        &mut self,
        kind: &mut Kind,
        seen: &Seen<'_>,
        moves: &mut impl Moves,
    ) -> io::Result<Turn> {
        if let Kind::Enter(entering) = kind
            && seen.playing
        {
            // In a level now: the order it was given for begins.
            let order = entering.then.clone();
            self.let_go(moves)?;
            return Ok(match Self::kind_for(order, seen) {
                Ok(Some(next)) => {
                    *kind = next;
                    Turn::Going
                }
                Ok(None) => Turn::Done("In a level.".to_owned()),
                Err(why) => Turn::Failed(why),
            });
        }
        match kind {
            Kind::Enter(entering) => {
                // Paused, A would choose in the pause menu: the player has taken the game back.
                if seen.paused {
                    self.let_go(moves)?;
                    return Ok(Turn::Failed(
                        "The game was paused on the way into a level.".to_owned(),
                    ));
                }
                if seen.now >= entering.until {
                    return Ok(Turn::Failed(
                        "Could not get past the game's menus into a level.".to_owned(),
                    ));
                }
                if let Some(button) = entering.press(seen) {
                    let pad = HeldPad {
                        buttons: button,
                        stick: [0, 0],
                        frames: HOLD_FRAMES,
                    };
                    self.hold(moves, pad)?;
                }
                Ok(Turn::Going)
            }
            Kind::Warp(warping) => Ok(match self.advance(warping, seen, moves)? {
                WarpStep::Underway => Turn::Going,
                WarpStep::Arrived => Turn::Done(warping.arrival(seen.place)),
                WarpStep::Failed(why) => Turn::Failed(why),
            }),
            Kind::Go { to, progress } => {
                let distance = flat_distance(seen.mario.position, *to);
                if distance <= ARRIVED_WITHIN {
                    return Ok(Turn::Done("Arrived.".to_owned()));
                }
                if seen.paused {
                    // The player has the game: the walk is timed afresh once it goes on.
                    *progress = Progress::default();
                    self.let_go(moves)?;
                    return Ok(Turn::Going);
                }
                if progress.is_stalled(distance, seen.now) {
                    return Ok(Turn::Failed("Could not get there on foot.".to_owned()));
                }
                if seen.playing {
                    let pad = self.steer.toward(&seen.mario, *to, seen.now, false);
                    self.hold(moves, pad)?;
                } else {
                    self.let_go(moves)?;
                }
                Ok(Turn::Going)
            }
            Kind::Goto {
                player,
                name,
                warping,
                settle_until,
            } => {
                if let Some(going) = warping {
                    match self.advance(going, seen, moves)? {
                        WarpStep::Underway => return Ok(Turn::Going),
                        WarpStep::Failed(why) => return Ok(Turn::Failed(why)),
                        WarpStep::Arrived => {
                            *warping = None;
                            *settle_until = Some(seen.now + SETTLE_FOR);
                        }
                    }
                }
                let Some(other) = find_again(seen.others, player, name) else {
                    return Ok(Turn::Failed(format!("{name} is not in a level now.")));
                };
                if other.place != seen.place {
                    // Elsewhere, or gone elsewhere since: after them.
                    *warping = Some(Warping::to(other.place.0, Some(other.place.1), seen.place));
                    return Ok(Turn::Going);
                }
                if !seen.playing || settle_until.is_some_and(|until| seen.now < until) {
                    return Ok(Turn::Going);
                }
                let Some(beside) = other.beside() else {
                    return Ok(Turn::Failed(format!("{name} is beyond the level now.")));
                };
                moves.teleport(beside)?;
                Ok(Turn::Done(format!("Beside {name}.")))
            }
            Kind::Follow(following) => self.follow(following, seen, moves),
        }
    }

    /// A turn of `warping`, whose arrival by a node it found itself is kept for `take_reached`.
    fn advance(
        &mut self,
        warping: &mut Warping,
        seen: &Seen<'_>,
        moves: &mut impl Moves,
    ) -> io::Result<WarpStep> {
        let step = warping.advance(seen, moves)?;
        if matches!(step, WarpStep::Arrived) && warping.node.is_none() {
            self.reached = Some(seen.place);
        }
        Ok(step)
    }

    fn follow(
        &mut self,
        following: &mut Following,
        seen: &Seen<'_>,
        moves: &mut impl Moves,
    ) -> io::Result<Turn> {
        if let Some(going) = &mut following.warping {
            match self.advance(going, seen, moves)? {
                WarpStep::Underway => return Ok(Turn::Going),
                WarpStep::Failed(why) => return Ok(Turn::Failed(why)),
                WarpStep::Arrived => {
                    following.warping = None;
                    following.exit = None;
                    following.progress = Progress::default();
                }
            }
        }
        let Some(other) = find_again(seen.others, &mut following.player, &following.name) else {
            let lost_since = following.last.map_or(seen.now, |(_, _, at)| at);
            if seen.now.saturating_duration_since(lost_since) >= LOST_AFTER {
                let name = &following.name;
                return Ok(Turn::Failed(format!(
                    "Lost {name}: not in a level any more."
                )));
            }
            self.let_go(moves)?;
            return Ok(Turn::Going);
        };
        let before = following
            .last
            .replace((other.place, other.position, seen.now));
        if !seen.playing {
            self.let_go(moves)?;
            return Ok(Turn::Going);
        }
        if other.place == seen.place {
            following.exit = None;
            let distance = flat_distance(seen.mario.position, other.position);
            if distance <= FOLLOW_NEAR {
                following.progress = Progress::default();
                self.steer.rest();
                self.let_go(moves)?;
            } else if following.progress.is_stalled(distance, seen.now) {
                // Walls between, or a gap: beside them, and on from there.
                if let Some(beside) = other.beside() {
                    moves.teleport(beside)?;
                }
                following.progress = Progress::default();
            } else {
                let pad = self
                    .steer
                    .toward(&seen.mario, other.position, seen.now, false);
                self.hold(moves, pad)?;
            }
            return Ok(Turn::Going);
        }
        // They are elsewhere: by the way they left, if it was from here, or else by a warp.
        // Mario may have left the area of an exit by another way meanwhile.
        if following
            .exit
            .is_some_and(|(place, ..)| place != seen.place)
        {
            following.exit = None;
        }
        if following.exit.is_none()
            && let Some((place, position, _)) = before
            && place == seen.place
        {
            following.exit = Some((place, position, seen.now));
        }
        match following.exit {
            Some((_, at, since)) if seen.now.saturating_duration_since(since) < EXIT_PATIENCE => {
                let near = flat_distance(seen.mario.position, at) <= EXIT_REACH;
                let pad = self.steer.toward(&seen.mario, at, seen.now, near);
                self.hold(moves, pad)?;
            }
            _ => {
                self.let_go(moves)?;
                following.exit = None;
                following.warping =
                    Some(Warping::to(other.place.0, Some(other.place.1), seen.place));
            }
        }
        Ok(Turn::Going)
    }

    fn hold(&mut self, moves: &mut impl Moves, pad: HeldPad) -> io::Result<()> {
        self.holding = true;
        moves.hold(pad)
    }

    /// Gives the controller back, if travel was holding it.
    fn let_go(&mut self, moves: &mut impl Moves) -> io::Result<()> {
        if std::mem::take(&mut self.holding) {
            moves.hold(HeldPad::default())?;
        }
        Ok(())
    }
}
