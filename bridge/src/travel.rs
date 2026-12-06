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

use crate::game::{self, Area, Mario, PAINTING_ENTRY_NODE};
use crate::mailbox::{HeldPad, Mailbox};
use crate::ram::ProcessMemory;
use b3313_protocol::PlayerId;
use std::f32::consts::TAU;
use std::io;
use std::ops::RangeInclusive;
use std::time::{Duration, Instant};

/// The level numbers the game's table of levels has room for.
pub const LEVELS: RangeInclusive<i16> = 1..=38;
/// The level numbers of that range that are no level Mario plays in, with what each is.
/// Warped to, the game stopped at each of these, or at 25, Super Mario 64's ending, would end
/// the game: found by warping a game to every number in turn (`logs/level_probe.py`,
/// 2026-11-27), 1 to 3 in A2AE and 1.0.2, the rest in A2AE. Levels 6 to 31 were not each tried
/// that way; 6, 9 and 26 were warped to in play.
const MENUS: [(i16, &str); 8] = [
    (1, "the title screen"),
    (2, "a screen that stops the game"),
    (3, "a screen that stops the game"),
    (25, "the game's ending"),
    (32, "a screen that stops the game"),
    (35, "a screen that stops the game"),
    (37, "a screen that stops the game"),
    (38, "a screen that stops the game"),
];

/// The levels a warp may go to in the game numbered `game`: those of `LEVELS` that are not
/// `MENUS`, and that the game can start (`STARTS_NOWHERE`).
#[must_use]
pub fn warp_levels(game: u8) -> Vec<i16> {
    LEVELS
        .filter(|level| MENUS.iter().all(|(menu, _)| menu != level))
        .filter(|&level| cannot_start(game, level).is_none())
        .collect()
}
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

/// Where to send Mario.
#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    /// To `area` of `level`, or to where the level starts if none is named.
    Warp { level: i16, area: Option<u8> },
    /// To the area another player is in now, and beside them, by their name.
    Goto(String),
    /// After another player, by their name, until stopped.
    Follow(String),
    /// On foot to a point of the area he is in.
    Go([f32; 3]),
    /// Out of the area he is in by its warp node of this id, to wherever that leads, as the
    /// game takes him when he walks through the door or into the painting that has it.
    Exit(u8),
    /// Nowhere: whatever he was sent to do ends, and the controller is the player's again.
    Stop,
}

impl Order {
    /// Whether it sends Mario elsewhere as no player could walk, which a session that turned
    /// warps off (`b3313_protocol::Rule::Warps`) forbids: all but walking, and stopping. A
    /// follow walks while its player is near, and warps after them when they are not.
    #[must_use]
    pub const fn warps(&self) -> bool {
        matches!(
            self,
            Self::Warp { .. } | Self::Goto(_) | Self::Follow(_) | Self::Exit(_)
        )
    }
}

/// What a player or a bot is told of a warp asked for while the session has warps turned off.
pub const WARPS_TURNED_OFF: &str = "Warps are turned off in this session: /warp, /goto and \
                                    /follow, and a bot's warp, goto, follow, exit and teleport, \
                                    do nothing until they are allowed again.";

/// What the sender of a warp under way is told as warps are turned off.
pub const STOPPED_FOR_WARPS: &str = "Stopped: warps were turned off in this session.";

/// What a player or a bot is told of a warp, and the sender of one under way as it stops,
/// while a game the session plays holds warps off, which it does until it ends.
pub const WARPS_OFF_FOR_GAME: &str = "Warps are off until the game ends.";
pub const STOPPED_FOR_GAME: &str = "Stopped: warps are off until the game ends.";

/// What a line typed for the chat asks of this player's own game, if it is one of the
/// commands the bridge carries out itself: None for any other line, which goes to the server.
/// A command with something wrong in it is the words that say what.
#[must_use]
pub fn command(line: &str) -> Option<Result<Order, String>> {
    let mut words = line.split_whitespace();
    let name = words.next()?.to_ascii_lowercase();
    let rest: Vec<&str> = words.collect();
    let player = rest.join(" ");
    let order = match name.as_str() {
        "/warp" => warp_command(&rest),
        "/goto" | "/follow" if player.is_empty() => Err(format!("Usage: {name} <player>")),
        "/goto" => Ok(Order::Goto(player)),
        "/follow" => Ok(Order::Follow(player)),
        "/stop" => Ok(Order::Stop),
        _ => return None,
    };
    Some(order)
}

/// The chat's help for these commands, `/map` (`crate::people`) and `/track`
/// (`crate::tracking`), which the server's own `/help` does not know of.
pub const COMMANDS_HELP: &str = "In your own game: /warp <level> [area], /goto <player>, \
                                 /follow <player>, /stop, /map (shows or hides the minimap), \
                                 /track <player> (marks them out on it), /health (shows or \
                                 hides the others' health after their names), /timer show \
                                 or /timer hide (the timer and everyone's stars).";

fn warp_command(words: &[&str]) -> Result<Order, String> {
    const USAGE: &str = "Usage: /warp <level> [area], as /warp 9 or /warp 9 2.";
    let (level, area) = match words {
        [level] => (*level, None),
        [level, area] => (*level, Some(*area)),
        _ => return Err(USAGE.to_owned()),
    };
    let level = level.parse().map_err(|_| USAGE.to_owned())?;
    let area = area
        .map(|area| area.parse().map_err(|_| USAGE.to_owned()))
        .transpose()?;
    check_place(level, area)?;
    Ok(Order::Warp { level, area })
}

/// Whether a level and area are ones a warp may name.
pub(crate) fn check_place(level: i16, area: Option<u8>) -> Result<(), String> {
    if !LEVELS.contains(&level) {
        return Err(format!(
            "There is no level {level}: levels go from {} to {}.",
            LEVELS.start(),
            LEVELS.end()
        ));
    }
    if let Some((_, menu)) = MENUS.iter().find(|(menu, _)| *menu == level) {
        return Err(format!("Level {level} is {menu}, not a level to play in."));
    }
    if area.is_some_and(|area| area >= game::AREA_SLOTS) {
        return Err(format!(
            "There is no such area: areas go from 0 to {}.",
            game::AREA_SLOTS - 1
        ));
    }
    Ok(())
}

/// Who sent an order, to be told how it went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The player, with a command in the chat.
    Chat,
    /// A bot, by the ticket its request was given.
    Bot(u32),
    /// The player, with a hunter's `/goto` to a runner, which a hunt lets through though warps
    /// are held off (`b3313_protocol::Hunt::may_stalk`).
    Stalk,
    /// The game the session plays, which sends the player somewhere though warps are held off
    /// (`b3313_protocol::WhereAmI`).
    Game,
}

impl Origin {
    /// Whether an order of this sender's goes on though the session has warps turned off: a
    /// hunter's to a runner, and the game's own.
    #[must_use]
    pub const fn passes_warps_off(self) -> bool {
        matches!(self, Self::Stalk | Self::Game)
    }
}

/// How an order went, once it has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub origin: Origin,
    pub done: bool,
    pub words: String,
}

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
    /// over, and not on the very spot, where each would hide the other.
    fn beside(&self) -> [f32; 3] {
        let [x, y, z] = self.position;
        let facing = f32::from(self.yaw) * TAU / 65536.0;
        [
            x - BEHIND * facing.sin(),
            y + PLACE_ABOVE,
            z - BEHIND * facing.cos(),
        ]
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

/// The levels a version of B3313 cannot start afresh, by the version's number: started as the
/// file select starts a level, the game stops, as the level's script has Mario begin in an
/// area the level lacks (`load_mario_area` reads the area unchecked). Found by the level
/// sweep, and each with one game alone: 11 in the A2 Anniversary Edition, which the 1.0.2
/// versions start well, and 14 in both of those, which it starts well. Such a level is still
/// reached in play, by its painting.
const STARTS_NOWHERE: [(u8, i16); 3] = [(1, 11), (2, 14), (3, 14)];

/// The areas that stop a version of B3313 when Mario arrives in them, by the version's
/// number, level and area. Area 7 of level 15 stops 1.0.2 hotfix 3 as it draws an object whose
/// animation is no animation, with one game alone, arriving by the paintings' node; the same
/// warp is well in the version with the Unabandoned team's changes, and in the A2 Anniversary
/// Edition. Area 7 of level 8 stops every version, alone too: its sound thread runs into what
/// is no code. And two areas of the 1.0.2 versions stop the game as Mario arrives by B3313's
/// own design, which a warp need not walk a player into: 17-11, where a 1-up that stops the
/// game comes to him, and 30-10, which stops it with every register reading `0x33133313`.
/// All found by the level sweep and seen again with one game alone and nothing pressed.
const STOPPING_AREAS: [(u8, i16, u8); 8] = [
    (1, 8, 7),
    (2, 8, 7),
    (3, 8, 7),
    (2, 15, 7),
    (2, 17, 11),
    (3, 17, 11),
    (2, 30, 10),
    (3, 30, 10),
];

/// Why area `area` of level `level` cannot be warped to in the game numbered `game`, if it
/// cannot.
fn cannot_enter(game: u8, level: i16, area: u8) -> Option<String> {
    STOPPING_AREAS
        .contains(&(game, level, area))
        .then(|| format!("Area {area} of level {level} stops the game in this version of B3313."))
}

/// Why level `level` cannot be warped into from another level in the game numbered `game`, if
/// it cannot.
fn cannot_start(game: u8, level: i16) -> Option<String> {
    STARTS_NOWHERE.contains(&(game, level)).then(|| {
        format!(
            "Level {level} cannot be warped into in this version of B3313: starting it stops \
             the game. Go in by its painting."
        )
    })
}

/// What travel does to the game: the game's own state and controller, in tests a record.
pub trait Moves {
    /// # Errors
    /// Fails if the game's memory cannot be read.
    fn areas(&mut self) -> io::Result<Vec<Area>>;
    /// # Errors
    /// Fails if the game's memory cannot be written.
    fn start_level(&mut self, level: i16) -> io::Result<()>;
    /// # Errors
    /// Fails if the game's memory cannot be written.
    fn warp(&mut self, level: u8, area: u8, node: u8) -> io::Result<()>;
    /// # Errors
    /// Fails if the game's memory cannot be written.
    fn teleport(&mut self, to: [f32; 3]) -> io::Result<()>;
    /// # Errors
    /// Fails if the game's memory cannot be written.
    fn hold(&mut self, pad: HeldPad) -> io::Result<()>;
}

/// The stick that sends Mario from `from` toward `to`, with the camera at `camera_yaw`.
///
/// The game turns the stick into the way Mario is to go as `atan2s(-y, x)` plus the camera's
/// angle, in its angle units, where 0 is toward +Z and a quarter turn toward +X (`mario.c`,
/// `update_mario_joystick_inputs`). So the stick for a way is that way less the camera's angle:
/// pushed up, Mario goes away from the camera.
#[must_use]
pub fn stick_toward(from: [f32; 3], to: [f32; 3], camera_yaw: i16) -> [i8; 2] {
    let (dx, dz) = (to[0] - from[0], to[2] - from[2]);
    if dx == 0.0 && dz == 0.0 {
        return [0, 0];
    }
    let turn = dx.atan2(dz) - f32::from(camera_yaw) * TAU / 65536.0;
    [stick_value(turn.sin()), stick_value(-turn.cos())]
}

/// A stick's push, from -1 to 1 of the way to its edge, as the controller reports it.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "clamped to the stick's range first, so the value fits an i8; there is no checked \
              conversion from a float"
)]
#[must_use]
pub fn stick_value(share: f32) -> i8 {
    (share.clamp(-1.0, 1.0) * STICK_EDGE).round() as i8
}

/// How far apart two points are, seen from above.
#[must_use]
pub fn flat_distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[2] - b[2])
}

/// Steering on foot: the stick toward a point, and A now and then to jump.
#[derive(Debug, Default)]
struct Steer {
    /// Where Mario was when last checked for being stuck, and when.
    checked: Option<(Instant, [f32; 3])>,
    stuck: bool,
    /// Until when A is held for a jump, and when the next may begin.
    jump_until: Option<Instant>,
    next_jump: Option<Instant>,
}

impl Steer {
    /// The controller that takes `mario` toward `to`; `eager` jumps whenever it may, as into
    /// a painting.
    fn toward(&mut self, mario: &Mario, to: [f32; 3], now: Instant, eager: bool) -> HeldPad {
        self.note_progress(mario.position, now);
        let climb = to[1] - mario.position[1] > CLIMB_HEIGHT
            && flat_distance(mario.position, to) < CLIMB_REACH;
        let may_jump = self.next_jump.is_none_or(|next| now >= next);
        if may_jump && (eager || climb || self.stuck) {
            self.jump_until = Some(now + JUMP_FOR);
            self.next_jump = Some(now + JUMP_EVERY);
            self.stuck = false;
        }
        let jumping = self.jump_until.is_some_and(|until| now < until);
        HeldPad {
            buttons: if jumping { A_BUTTON } else { 0 },
            stick: stick_toward(mario.position, to, mario.camera_yaw.unwrap_or(0)),
            frames: HOLD_FRAMES,
        }
    }

    fn note_progress(&mut self, position: [f32; 3], now: Instant) {
        match self.checked {
            Some((at, from)) if now.saturating_duration_since(at) >= STUCK_AFTER => {
                self.stuck = flat_distance(from, position) < STUCK_DISTANCE;
                self.checked = Some((now, position));
            }
            Some(_) => {}
            None => self.checked = Some((now, position)),
        }
    }

    /// Mario stands: the next walk starts its checks afresh.
    fn rest(&mut self) {
        *self = Self::default();
    }
}

/// A warp under way: to the level, started afresh, and then to the area in it.
#[derive(Debug)]
struct Warping {
    level: i16,
    area: Option<u8>,
    /// The node to arrive by, for a warp through one of the game's own exits, which names
    /// it; None for a warp that is to find a node of the area itself.
    node: Option<u8>,
    /// Whether the level is reached and the area is being gone to.
    in_level: bool,
    /// When the warp began, when it was last written, and the game's count of areas loaded
    /// then.
    began: Option<Instant>,
    written: Option<(Instant, u32)>,
    /// When A is next pressed, while the game waits on the player after a warp was written.
    next_press: Option<Instant>,
}

/// How long after a warp is written the game is given to arrive by itself before A is pressed
/// for it: a level's loading, which takes no button.
const CHOICE_AFTER: Duration = Duration::from_secs(3);

/// Where a warp stands after a turn.
enum WarpStep {
    Underway,
    Arrived,
    Failed(String),
}

impl Warping {
    fn to(level: i16, area: Option<u8>, place: (i16, u8)) -> Self {
        Self {
            level,
            area,
            node: None,
            // Within the level loaded now, its areas can be asked about at once.
            in_level: area.is_some() && place.0 == level,
            began: None,
            written: None,
            next_press: None,
        }
    }

    /// The warp out of the area Mario is in by its exit `node`, of the loaded level's `areas`:
    /// to the level, area and node the exit names, as the game would take him. Why not, if
    /// the area has no such exit, or it leads where a warp may not go.
    fn through(areas: &[Area], seen: &Seen<'_>, node: u8) -> Result<Self, String> {
        let (level, area) = seen.place;
        let exits = areas
            .iter()
            .find(|found| found.index == area)
            .map_or(&[][..], |found| &found.nodes);
        let Some(exit) = exits.iter().find(|found| found.id == node) else {
            let have: Vec<String> = exits.iter().map(|found| found.id.to_string()).collect();
            return Err(format!(
                "Area {area} of level {level} has no exit {node}; it has {}.",
                have.join(", ")
            ));
        };
        let (to_level, to_area) = (i16::from(exit.to_level), exit.to_area);
        check_place(to_level, Some(to_area))?;
        if let Some(why) = cannot_enter(seen.game, to_level, to_area) {
            return Err(why);
        }
        // Within the level loaded, it is known whether Mario can arrive by the node; in
        // another level it is the game's own word, as good as for a player who walks in.
        let arrives = areas
            .iter()
            .find(|found| found.index == to_area)
            .and_then(|found| found.nodes.iter().find(|found| found.id == exit.to_node))
            .is_some_and(|found| found.arrives);
        if to_level == level && !arrives {
            return Err(format!(
                "Exit {node} leads to node {} of area {to_area}, where Mario cannot arrive: \
                 taking it would stop the game.",
                exit.to_node
            ));
        }
        Ok(Self {
            level: to_level,
            area: Some(to_area),
            node: Some(exit.to_node),
            in_level: true,
            began: None,
            written: None,
            next_press: None,
        })
    }

    /// Where the warp came out, in words. An exit is taken to wherever it leads, which may
    /// not be where it names: some of B3313's areas send Mario on at once.
    fn arrival(&self, (level, area): (i16, u8)) -> String {
        if self.node.is_some() && (level, Some(area)) != (self.level, self.area) {
            return format!(
                "At {level}-{area}: the exit names {}-{}, and the game took Mario on from there.",
                self.level,
                self.area.unwrap_or_default()
            );
        }
        format!("At {level}-{area}.")
    }

    /// Presses A, if it is due, while a warp that was written waits in a level where Mario
    /// does not run yet: a level started afresh may show its act's choice first, or a text
    /// box, and nobody may be at the controller, as in a bot game sent after its player. The
    /// press lasts a few frames and ends by itself.
    fn press_through(&mut self, seen: &Seen<'_>, moves: &mut impl Moves) -> io::Result<()> {
        let Some((written, _)) = self.written else {
            return Ok(());
        };
        if seen.playing || !seen.in_level {
            return Ok(());
        }
        if seen.now >= self.next_press.unwrap_or(written + CHOICE_AFTER) {
            self.next_press = Some(seen.now + ENTER_PRESS_EVERY);
            moves.hold(HeldPad {
                buttons: A_BUTTON,
                stick: [0, 0],
                frames: HOLD_FRAMES,
            })?;
        }
        Ok(())
    }

    fn advance(&mut self, seen: &Seen<'_>, moves: &mut impl Moves) -> io::Result<WarpStep> {
        if seen.paused {
            // The player has the game, and nothing goes on until they let it: the warp is
            // timed afresh once it does. An act's choice is no pause, and is waited out.
            self.began = None;
            return Ok(WarpStep::Underway);
        }
        let began = *self.began.get_or_insert(seen.now);
        if let Some((_, loads)) = self.written
            && loads != seen.area_loads
            && seen.playing
        {
            // The warp landed, here.
            let (level, area) = seen.place;
            if self.node.is_some() {
                // By the game's own exit: wherever it came out is where the exit leads.
                return Ok(WarpStep::Arrived);
            }
            if level != self.level {
                return Ok(WarpStep::Failed(format!(
                    "The game went to {level}-{area} and not to level {}.",
                    self.level
                )));
            }
            if self.area.is_none_or(|wanted| wanted == area) {
                return Ok(WarpStep::Arrived);
            }
            if self.in_level {
                return Ok(WarpStep::Failed(format!(
                    "The game went to {level}-{area} and not to area {}.",
                    self.area.unwrap_or(area)
                )));
            }
            // In the level, which can now be asked about its areas: on to the one wanted.
            self.in_level = true;
            self.written = None;
        }
        if seen.now.saturating_duration_since(began) >= WARP_LIMIT {
            return Ok(WarpStep::Failed("The game did not go there.".to_owned()));
        }
        let is_due = self.written.is_none_or(|(at, loads)| {
            loads == seen.area_loads && seen.now.saturating_duration_since(at) >= WARP_AGAIN_AFTER
        });
        if !is_due || !seen.playing {
            self.press_through(seen, moves)?;
            return Ok(WarpStep::Underway);
        }
        if let (true, Some(area)) = (self.in_level, self.area) {
            if let Some(why) = cannot_enter(seen.game, self.level, area) {
                return Ok(WarpStep::Failed(why));
            }
            let node = match self.node {
                Some(node) => node,
                None => match node_into(&moves.areas()?, self.level, area) {
                    Ok(node) => node,
                    Err(why) => return Ok(WarpStep::Failed(why)),
                },
            };
            moves.warp(u8::try_from(self.level).unwrap_or(0), area, node)?;
        } else {
            // Here, and not only where a warp is ordered: `/goto` and `/follow` start a level
            // too, after a player who walked into it.
            if let Some(why) = cannot_start(seen.game, self.level) {
                return Ok(WarpStep::Failed(why));
            }
            moves.start_level(self.level)?;
        }
        self.written = Some((seen.now, seen.area_loads));
        self.next_press = None;
        Ok(WarpStep::Underway)
    }
}

/// The warp node of `area` to arrive by, of the areas of `level`, which is loaded: the one
/// paintings enter by, which most areas have, or else the first, and only one Mario can arrive
/// by (`WarpNode::arrives`). A node without an object stops the game as he arrives: the
/// level script's ways out after a star or a death have none, and nor has the paintings'
/// node in a few areas, as in two of A2AE's level 6.
fn node_into(areas: &[Area], level: i16, area: u8) -> Result<u8, String> {
    let Some(found) = areas.iter().find(|found| found.index == area) else {
        let have: Vec<String> = areas.iter().map(|found| found.index.to_string()).collect();
        return Err(format!(
            "Level {level} has no area {area}; it has {}.",
            have.join(", ")
        ));
    };
    let mut ways_in = found.nodes.iter().filter(|node| node.arrives);
    let entry = ways_in.clone().find(|node| node.id == PAINTING_ENTRY_NODE);
    entry
        .or_else(|| ways_in.next())
        .map(|node| node.id)
        .ok_or_else(|| format!("Area {area} of level {level} has no way in to warp to."))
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

/// The player named `name` of those in a level: the one whose name it is, whatever the case,
/// or the only one whose name begins with it.
pub(crate) fn find<'a>(others: &'a [Other], name: &str) -> Result<&'a Other, String> {
    let wanted = name.trim().to_ascii_lowercase();
    if let Some(exact) = others
        .iter()
        .find(|other| other.name.to_ascii_lowercase() == wanted)
    {
        return Ok(exact);
    }
    let begun: Vec<&Other> = others
        .iter()
        .filter(|other| other.name.to_ascii_lowercase().starts_with(&wanted))
        .collect();
    match begun.as_slice() {
        [only] => Ok(only),
        [] => Err(format!("Nobody in a level is called {name}.")),
        several => {
            let names: Vec<&str> = several.iter().map(|other| other.name.as_str()).collect();
            Err(format!("{name} could be {}.", names.join(" or ")))
        }
    }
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
                moves.teleport(other.beside())?;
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
                moves.teleport(other.beside())?;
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

/// `Moves` on the game itself, through its RAM.
#[derive(Debug)]
pub struct GameMoves<'r, 'a, M> {
    pub mailbox: &'r Mailbox<'a, M>,
}

impl<M: ProcessMemory> Moves for GameMoves<'_, '_, M> {
    fn areas(&mut self) -> io::Result<Vec<Area>> {
        game::areas(self.mailbox.ram())
    }

    fn start_level(&mut self, level: i16) -> io::Result<()> {
        game::start_level(self.mailbox.ram(), level)
    }

    fn warp(&mut self, level: u8, area: u8, node: u8) -> io::Result<()> {
        game::warp(self.mailbox.ram(), level, area, node)
    }

    fn teleport(&mut self, to: [f32; 3]) -> io::Result<()> {
        game::teleport(self.mailbox.ram(), to)
    }

    fn hold(&mut self, pad: HeldPad) -> io::Result<()> {
        self.mailbox.hold_pad(&pad)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        A_BUTTON, ENTER_LIMIT, ENTER_PRESS_EVERY, EXIT_PATIENCE, GIVE_UP_AFTER, Moves, Order,
        Origin, Other, Report, START_BUTTON, Seen, Travel, WARP_AGAIN_AFTER, WARP_LIMIT, command,
        find_again, node_into, stick_toward,
    };
    use crate::game::{Area, Mario, PAINTING_ENTRY_NODE, WarpNode};
    use crate::mailbox::HeldPad;
    use b3313_protocol::PlayerId;
    use std::io;
    use std::time::{Duration, Instant};

    /// What travel did to a game, and the areas that game's level has.
    #[derive(Default)]
    struct Record {
        areas: Vec<Area>,
        done: Vec<String>,
        held: Vec<HeldPad>,
    }

    impl Moves for Record {
        fn areas(&mut self) -> io::Result<Vec<Area>> {
            Ok(self.areas.clone())
        }

        fn start_level(&mut self, level: i16) -> io::Result<()> {
            self.done.push(format!("start {level}"));
            Ok(())
        }

        fn warp(&mut self, level: u8, area: u8, node: u8) -> io::Result<()> {
            self.done
                .push(format!("warp {level}-{area} node {node:#x}"));
            Ok(())
        }

        fn teleport(&mut self, to: [f32; 3]) -> io::Result<()> {
            self.done
                .push(format!("teleport {:.0} {:.0} {:.0}", to[0], to[1], to[2]));
            Ok(())
        }

        fn hold(&mut self, pad: HeldPad) -> io::Result<()> {
            self.held.push(pad);
            Ok(())
        }
    }

    /// Gives `travel` an order it must take.
    fn send(
        travel: &mut Travel,
        order: Order,
        origin: Origin,
        seen: &Seen<'_>,
        record: &mut Record,
    ) -> io::Result<()> {
        let (started, _) = travel.order(order, origin, seen, record)?;
        assert!(started.is_ok(), "{started:?}");
        Ok(())
    }

    fn mario_at(position: [f32; 3]) -> Mario {
        Mario {
            position,
            velocity: [0.0; 3],
            forward_speed: 0.0,
            yaw: 0,
            action: 0,
            health: 0x880,
            coins: 0,
            stars: 0,
            lives: 4,
            camera_yaw: Some(0),
            floor: None,
        }
    }

    fn seen(
        now: Instant,
        place: (i16, u8),
        loads: u32,
        at: [f32; 3],
        others: &[Other],
    ) -> Seen<'_> {
        Seen {
            now,
            playing: true,
            in_level: true,
            paused: false,
            place,
            area_loads: loads,
            mario: mario_at(at),
            others,
            game: 1,
        }
    }

    /// Another player, facing +Z, so that behind them is toward -Z.
    fn other(name: &str, place: (i16, u8), position: [f32; 3]) -> Other {
        Other {
            player: PlayerId::new(2).unwrap_or_else(|| unreachable!()),
            name: name.to_owned(),
            place,
            position,
            yaw: 0,
        }
    }

    fn numbered(number: u8, name: &str) -> Other {
        Other {
            player: PlayerId::new(number).unwrap_or_else(|| unreachable!()),
            ..other(name, (9, 1), [0.0; 3])
        }
    }

    /// Paused, pressing A would choose in the pause menu for the player, as to leave the course.
    #[test]
    fn an_order_in_a_paused_game_is_refused_and_stop_is_not() -> io::Result<()> {
        let now = Instant::now();
        let paused = Seen {
            playing: false,
            paused: true,
            ..seen(now, (9, 1), 3, [0.0; 3], &[])
        };
        let mut record = Record::default();
        let mut travel = Travel::default();
        let warp = Order::Warp {
            level: 6,
            area: None,
        };
        let (result, _) = travel.order(warp, Origin::Chat, &paused, &mut record)?;
        assert!(result.is_err_and(|why| why.contains("paused")));
        assert_eq!(travel.doing(), None);
        let (stopped, _) = travel.order(Order::Stop, Origin::Chat, &paused, &mut record)?;
        assert!(stopped.is_ok());
        Ok(())
    }

    /// The bridge carries these out itself and never sends them on, so a command the server
    /// came to have by one of these names would never reach it from any game.
    #[test]
    fn the_bridges_own_commands_are_none_of_the_servers() {
        for line in [
            "/warp 9 1",
            "/goto Luigi",
            "/follow Luigi",
            "/stop",
            "/map",
            "/track Luigi",
            "/track",
        ] {
            let answer = b3313_server::commands::read(line);
            assert!(
                answer.is_err_and(|why| why.contains("is not a command")),
                "{line}"
            );
        }
        assert!(command("/stop").is_some());
    }

    #[test]
    fn an_order_goes_after_its_player_by_name_once_their_number_is_another_s() {
        let number = |n| PlayerId::new(n).unwrap_or_else(|| unreachable!());
        let mut player = number(2);
        // Back after the server restarted, Wario first: he has 2, and Luigi is not here yet.
        let others = [numbered(2, "Wario")];
        assert!(find_again(&others, &mut player, "Luigi").is_none());

        // Luigi is back, as 5.
        let others = [numbered(2, "Wario"), numbered(5, "Luigi")];
        let found = find_again(&others, &mut player, "Luigi").map(|other| other.player);
        assert_eq!(found, Some(number(5)));
        assert_eq!(player, number(5), "and kept for the turns after");
    }

    /// An area with these warp nodes, each of which Mario can arrive by unless it is one of
    /// the level script's ways out, which have no object.
    fn area(index: u8, nodes: &[u8]) -> Area {
        Area {
            index,
            nodes: nodes
                .iter()
                .map(|&id| WarpNode {
                    id,
                    to_level: 6,
                    to_area: 1,
                    to_node: 0x0A,
                    position: None,
                    arrives: id < 0xF0,
                })
                .collect(),
            instant: Vec::new(),
        }
    }

    /// The paintings' node is in an area's list whether or not the level places anything for
    /// it; Mario arriving by one with no object stops the game.
    #[test]
    fn a_warp_never_arrives_by_a_node_without_an_object() {
        let mut bare = area(6, &[0xF0, 0x05, 0x03, PAINTING_ENTRY_NODE]);
        for node in &mut bare.nodes {
            node.arrives = node.id == 0x03;
        }
        let whole = area(1, &[0xF0, 0x05, PAINTING_ENTRY_NODE]);
        let mut none = area(11, &[0xF0, PAINTING_ENTRY_NODE]);
        for node in &mut none.nodes {
            node.arrives = false;
        }
        let areas = [whole, bare, none];
        assert_eq!(node_into(&areas, 6, 1), Ok(PAINTING_ENTRY_NODE));
        assert_eq!(node_into(&areas, 6, 6), Ok(0x03));
        let refused = node_into(&areas, 6, 11);
        assert!(
            refused.as_ref().is_err_and(|why| why.contains("no way in")),
            "{refused:?}"
        );
    }

    #[test]
    fn the_chat_commands_are_taken_and_others_left_for_the_server() {
        assert_eq!(
            command("/warp 9"),
            Some(Ok(Order::Warp {
                level: 9,
                area: None
            }))
        );
        assert_eq!(
            command("/WARP 9 2"),
            Some(Ok(Order::Warp {
                level: 9,
                area: Some(2)
            }))
        );
        assert_eq!(
            command("/goto Big Luigi"),
            Some(Ok(Order::Goto("Big Luigi".into())))
        );
        assert_eq!(command("/follow lu"), Some(Ok(Order::Follow("lu".into()))));
        assert_eq!(command("/stop"), Some(Ok(Order::Stop)));
        for wrong in [
            "/warp",
            "/warp nine",
            "/warp 9 2 3",
            "/warp 40",
            "/warp 9 16",
            "/goto",
        ] {
            assert!(matches!(command(wrong), Some(Err(_))), "{wrong}");
        }
        // The title screen is a level by its number, and no level to play in.
        assert_eq!(
            command("/warp 1"),
            Some(Err(
                "Level 1 is the title screen, not a level to play in.".into()
            ))
        );
        assert!(!super::warp_levels(1).contains(&1));
        assert!(super::warp_levels(1).contains(&9));
        // A bot is not told of a level its version of the game cannot start.
        assert!(!super::warp_levels(1).contains(&11));
        assert!(super::warp_levels(2).contains(&11));
        assert!(super::warp_levels(1).contains(&14));
        assert!(!super::warp_levels(3).contains(&14));
        assert_eq!(command("/kick Wario"), None);
        assert_eq!(command("hello /warp"), None);
        assert_eq!(command(""), None);
    }

    #[test]
    fn the_stick_turns_with_the_camera() {
        let here = [0.0; 3];
        // The camera south of Mario looks north: away from it is up, and to its right is +X.
        assert_eq!(stick_toward(here, [0.0, 0.0, -500.0], 0), [0, 80]);
        assert_eq!(stick_toward(here, [500.0, 0.0, 0.0], 0), [80, 0]);
        assert_eq!(stick_toward(here, [0.0, 0.0, 500.0], 0), [0, -80]);
        // Turned a quarter, the camera east of Mario looks west: west is up.
        assert_eq!(stick_toward(here, [-500.0, 0.0, 0.0], 0x4000), [0, 80]);
        assert_eq!(stick_toward(here, here, 0x1234), [0, 0]);
    }

    #[test]
    fn a_warp_to_another_level_starts_it_and_then_takes_the_area_by_a_node() -> io::Result<()> {
        let start = Instant::now();
        let mut record = Record {
            areas: vec![area(1, &[0x0A]), area(2, &[0xF0, 0x0B])],
            ..Record::default()
        };
        let mut travel = Travel::default();
        let order = Order::Warp {
            level: 9,
            area: Some(2),
        };
        let here = [0.0; 3];
        let (started, _) = travel.order(
            order,
            Origin::Chat,
            &seen(start, (6, 1), 3, here, &[]),
            &mut record,
        )?;
        assert_eq!(started.as_deref(), Ok("Warping to 9-2."));
        travel.step(&seen(start, (6, 1), 3, here, &[]), &mut record)?;
        assert_eq!(record.done, ["start 9"]);
        // The game is in level 9, area 1, where it starts: area 2 has no painting's way in, so
        // its first node with an object to arrive at; 0xF0, the level's way out after a star,
        // has none, and arriving by it stops the game.
        let then = start + Duration::from_secs(2);
        assert_eq!(
            travel.step(&seen(then, (9, 1), 4, here, &[]), &mut record)?,
            []
        );
        assert_eq!(record.done, ["start 9", "warp 9-2 node 0xb"]);
        assert_eq!(travel.take_reached(), None, "not there yet");
        let reports = travel.step(&seen(then, (9, 2), 5, here, &[]), &mut record)?;
        assert_eq!(
            reports,
            [Report {
                origin: Origin::Chat,
                done: true,
                words: "At 9-2.".into()
            }]
        );
        assert!(travel.doing().is_none());
        // A place a warp can take anyone to, said once.
        assert_eq!(travel.take_reached(), Some((9, 2)));
        assert_eq!(travel.take_reached(), None);
        Ok(())
    }

    /// One version's level 11 has Mario begin in an area it lacks, and starting it stops the
    /// game; the others start it well.
    #[test]
    fn a_level_a_version_cannot_start_is_refused_in_it_and_gone_to_in_the_others() -> io::Result<()>
    {
        let start = Instant::now();
        let here = [0.0; 3];
        let order = || Order::Warp {
            level: 11,
            area: None,
        };
        let in_game = |game: u8, place: (i16, u8)| Seen {
            game,
            ..seen(start, place, 3, here, &[])
        };
        let mut record = Record::default();
        let mut travel = Travel::default();
        let (refused, _) = travel.order(order(), Origin::Chat, &in_game(1, (6, 1)), &mut record)?;
        assert!(
            refused.as_ref().is_err_and(|why| why.contains("painting")),
            "{refused:?}"
        );
        assert_eq!(record.done, [""; 0]);

        // An area that stops one version is refused in it, from inside its level too.
        let area_7 = || Order::Warp {
            level: 15,
            area: Some(7),
        };
        let (refused, _) =
            travel.order(area_7(), Origin::Chat, &in_game(2, (15, 1)), &mut record)?;
        assert!(
            refused.as_ref().is_err_and(|why| why.contains("Area 7")),
            "{refused:?}"
        );
        let (taken, _) = travel.order(area_7(), Origin::Chat, &in_game(3, (15, 1)), &mut record)?;
        assert_eq!(taken.as_deref(), Ok("Warping to 15-7."));
        let (stopped, _) =
            travel.order(Order::Stop, Origin::Chat, &in_game(3, (15, 1)), &mut record)?;
        assert!(stopped.is_ok(), "{stopped:?}");
        assert_eq!(record.done, [""; 0]);

        // Another version of the game starts it.
        let elsewhere = in_game(2, (6, 1));
        send(&mut travel, order(), Origin::Chat, &elsewhere, &mut record)?;
        travel.step(&elsewhere, &mut record)?;
        assert_eq!(record.done, ["start 11"]);

        // Following a player who walked into it would start it too: given up, with the reason.
        let mut record = Record::default();
        let mut travel = Travel::default();
        let there = [other("Luigi", (11, 1), here)];
        let follower = Seen {
            game: 1,
            ..seen(start, (6, 1), 3, here, &there)
        };
        let goto = Order::Goto("Luigi".to_owned());
        send(&mut travel, goto, Origin::Chat, &follower, &mut record)?;
        // A turn to see where Luigi is, and one to set out after him.
        let mut reports = travel.step(&follower, &mut record)?;
        reports.extend(travel.step(&follower, &mut record)?);
        assert_eq!(record.done, [""; 0], "{reports:?}");
        assert!(
            reports
                .iter()
                .any(|report| !report.done && report.words.contains("Level 11")),
            "{reports:?}"
        );
        Ok(())
    }

    /// A level started afresh may show its act's choice, where the game waits on the player:
    /// a bot game sent after its player has nobody at its controller to choose.
    #[test]
    fn a_warp_that_lands_on_an_acts_choice_presses_through_it() -> io::Result<()> {
        let start = Instant::now();
        let mut record = Record {
            areas: vec![area(1, &[0x0A])],
            ..Record::default()
        };
        let mut travel = Travel::default();
        let here = [0.0; 3];
        let order = Order::Warp {
            level: 9,
            area: None,
        };
        let playing = seen(start, (6, 1), 3, here, &[]);
        send(&mut travel, order, Origin::Chat, &playing, &mut record)?;
        travel.step(&playing, &mut record)?;
        assert_eq!(record.done, ["start 9"]);

        // The level loads, which takes no button: nothing is pressed while it may still be.
        let waiting = |after: Duration| Seen {
            playing: false,
            ..seen(start + after, (9, 1), 3, here, &[])
        };
        travel.step(&waiting(Duration::from_secs(1)), &mut record)?;
        assert_eq!(record.held, []);
        // Still no Mario running: A, and A again a second later, not at every turn.
        for after in [3000, 3100, 4100] {
            travel.step(&waiting(Duration::from_millis(after)), &mut record)?;
        }
        let pressed: Vec<u16> = record.held.iter().map(|pad| pad.buttons).collect();
        assert_eq!(pressed, [A_BUTTON, A_BUTTON]);

        // Chosen: the level loads and Mario runs, and nothing more is pressed.
        let arrived = seen(start + Duration::from_secs(6), (9, 1), 4, here, &[]);
        let reports = travel.step(&arrived, &mut record)?;
        assert!(reports.iter().any(|report| report.done), "{reports:?}");
        assert_eq!(record.held.len(), 2);
        Ok(())
    }

    #[test]
    fn a_warp_the_game_did_not_take_is_written_again_and_an_area_it_lacks_is_refused()
    -> io::Result<()> {
        let start = Instant::now();
        let mut record = Record {
            areas: vec![area(1, &[0x0A]), area(3, &[0x0A])],
            ..Record::default()
        };
        let mut travel = Travel::default();
        let here = [0.0; 3];
        let order = Order::Warp {
            level: 9,
            area: None,
        };
        send(
            &mut travel,
            order,
            Origin::Bot(7),
            &seen(start, (9, 1), 3, here, &[]),
            &mut record,
        )?;
        travel.step(&seen(start, (9, 1), 3, here, &[]), &mut record)?;
        let later = start + WARP_AGAIN_AFTER;
        travel.step(&seen(later, (9, 1), 3, here, &[]), &mut record)?;
        assert_eq!(record.done, ["start 9", "start 9"]);

        // Within the level loaded, an area it lacks is said, with those it has.
        let order = Order::Warp {
            level: 9,
            area: Some(2),
        };
        let (started, ended) = travel.order(
            order,
            Origin::Chat,
            &seen(later, (9, 1), 3, here, &[]),
            &mut record,
        )?;
        assert!(started.is_ok());
        assert_eq!(
            ended.first().map(|report| report.origin),
            Some(Origin::Bot(7))
        );
        let reports = travel.step(&seen(later, (9, 1), 3, here, &[]), &mut record)?;
        assert_eq!(
            reports.first().map(|report| report.words.as_str()),
            Some("Level 9 has no area 2; it has 1, 3.")
        );
        Ok(())
    }

    #[test]
    fn a_player_in_the_same_area_is_gone_to_at_once_and_one_elsewhere_by_a_warp() -> io::Result<()>
    {
        let start = Instant::now();
        let mut record = Record {
            areas: vec![area(1, &[0x0A]), area(4, &[0x0A])],
            ..Record::default()
        };
        let here = [0.0; 3];
        let mut travel = Travel::default();
        let luigi = [other("Luigi", (9, 1), [500.0, 20.0, 0.0])];
        send(
            &mut travel,
            Order::Goto("lu".into()),
            Origin::Chat,
            &seen(start, (9, 1), 3, here, &luigi),
            &mut record,
        )?;
        let reports = travel.step(&seen(start, (9, 1), 3, here, &luigi), &mut record)?;
        assert_eq!(record.done, ["teleport 500 70 -100"]);
        assert_eq!(
            reports.first().map(|r| r.words.as_str()),
            Some("Beside Luigi.")
        );

        record.done.clear();
        let luigi = [other("Luigi", (9, 4), [-300.0, 0.0, 10.0])];
        send(
            &mut travel,
            Order::Goto("Luigi".into()),
            Origin::Chat,
            &seen(start, (9, 1), 3, here, &luigi),
            &mut record,
        )?;
        travel.step(&seen(start, (9, 1), 3, here, &luigi), &mut record)?;
        travel.step(&seen(start, (9, 1), 3, here, &luigi), &mut record)?;
        assert_eq!(record.done, ["warp 9-4 node 0xa"]);
        // Arrived, Mario is left to come out of the warp before he is put beside Luigi.
        let landed = start + Duration::from_secs(1);
        assert_eq!(
            travel.step(&seen(landed, (9, 4), 4, here, &luigi), &mut record)?,
            []
        );
        let settled = landed + Duration::from_secs(2);
        travel.step(&seen(settled, (9, 4), 4, here, &luigi), &mut record)?;
        assert_eq!(
            record.done.last().map(String::as_str),
            Some("teleport -300 50 -90")
        );
        Ok(())
    }

    #[test]
    fn a_follower_walks_to_the_player_and_leaves_by_the_way_they_left() -> io::Result<()> {
        let start = Instant::now();
        let mut record = Record {
            areas: vec![area(1, &[0x0A]), area(2, &[0x0A])],
            ..Record::default()
        };
        let mut travel = Travel::default();
        let far = [other("Luigi", (9, 1), [0.0, 0.0, -2000.0])];
        let here = [0.0; 3];
        send(
            &mut travel,
            Order::Follow("Luigi".into()),
            Origin::Chat,
            &seen(start, (9, 1), 3, here, &far),
            &mut record,
        )?;
        travel.step(&seen(start, (9, 1), 3, here, &far), &mut record)?;
        // North, away from the camera: up.
        assert_eq!(record.held.last().map(|pad| pad.stick), Some([0, 80]));

        // Near: let go.
        let near = [other("Luigi", (9, 1), [0.0, 0.0, -200.0])];
        travel.step(&seen(start, (9, 1), 3, here, &near), &mut record)?;
        assert_eq!(record.held.last(), Some(&HeldPad::default()));

        // Luigi goes through a painting to the east: Mario goes there, jumping once he is near.
        let east = [other("Luigi", (9, 1), [1000.0, 0.0, 0.0])];
        travel.step(&seen(start, (9, 1), 3, here, &east), &mut record)?;
        let gone = [other("Luigi", (9, 2), [0.0, 0.0, 0.0])];
        travel.step(&seen(start, (9, 1), 3, here, &gone), &mut record)?;
        assert_eq!(record.held.last().map(|pad| pad.stick), Some([80, 0]));
        let at_painting = [950.0, 0.0, 0.0];
        let soon = start + Duration::from_secs(1);
        travel.step(&seen(soon, (9, 1), 3, at_painting, &gone), &mut record)?;
        assert_eq!(record.held.last().map(|pad| pad.buttons), Some(A_BUTTON));
        assert_eq!(record.done, Vec::<String>::new());

        // That does not take him there in time: he warps after Luigi.
        let late = start + EXIT_PATIENCE + Duration::from_secs(1);
        travel.step(&seen(late, (9, 1), 3, at_painting, &gone), &mut record)?;
        travel.step(&seen(late, (9, 1), 3, at_painting, &gone), &mut record)?;
        assert_eq!(record.done, ["warp 9-2 node 0xa"]);
        assert_eq!(travel.doing().as_deref(), Some("following Luigi"));
        Ok(())
    }

    /// A follower that comes to another area than the one Luigi left by an exit does not steer
    /// for that exit where it is not: it warps after him.
    #[test]
    fn a_follower_in_another_area_than_the_exit_warps_after_the_player() -> io::Result<()> {
        let start = Instant::now();
        let mut record = Record {
            areas: vec![area(1, &[0x0A]), area(2, &[0x0A]), area(3, &[0x0A])],
            ..Record::default()
        };
        let mut travel = Travel::default();
        let here = [0.0; 3];
        let east = [other("Luigi", (9, 1), [1000.0, 0.0, 0.0])];
        send(
            &mut travel,
            Order::Follow("Luigi".into()),
            Origin::Chat,
            &seen(start, (9, 1), 3, here, &east),
            &mut record,
        )?;
        travel.step(&seen(start, (9, 1), 3, here, &east), &mut record)?;
        let gone = [other("Luigi", (9, 2), [0.0; 3])];
        travel.step(&seen(start, (9, 1), 3, here, &gone), &mut record)?;
        assert_eq!(record.held.last().map(|pad| pad.stick), Some([80, 0]));

        // Mario falls into area 3 on his way, long before his patience with the exit is over.
        let soon = start + Duration::from_secs(1);
        travel.step(&seen(soon, (9, 3), 4, here, &gone), &mut record)?;
        travel.step(&seen(soon, (9, 3), 4, here, &gone), &mut record)?;
        assert_eq!(record.done, ["warp 9-2 node 0xa"]);
        Ok(())
    }

    /// A player gone from every level before the follower first looks for them is given up
    /// on in time, as one gone later is.
    #[test]
    fn a_player_gone_before_the_first_look_is_given_up_on() -> io::Result<()> {
        let start = Instant::now();
        let mut record = Record::default();
        let mut travel = Travel::default();
        let here = [0.0; 3];
        let near = [other("Luigi", (9, 1), [0.0, 0.0, -200.0])];
        send(
            &mut travel,
            Order::Follow("Luigi".into()),
            Origin::Chat,
            &seen(start, (9, 1), 3, here, &near),
            &mut record,
        )?;
        let late = start + super::LOST_AFTER + Duration::from_secs(1);
        let reports = travel.step(&seen(late, (9, 1), 3, here, &[]), &mut record)?;
        assert!(
            reports
                .iter()
                .any(|report| !report.done && report.words.contains("Lost Luigi")),
            "{reports:?}"
        );
        assert_eq!(travel.doing(), None);
        Ok(())
    }

    #[test]
    fn going_to_a_point_ends_there_or_gives_up_when_it_gets_no_nearer() -> io::Result<()> {
        let start = Instant::now();
        let mut record = Record::default();
        let mut travel = Travel::default();
        let here = [0.0; 3];
        let to = [0.0, 0.0, -1000.0];
        send(
            &mut travel,
            Order::Go(to),
            Origin::Bot(1),
            &seen(start, (9, 1), 3, here, &[]),
            &mut record,
        )?;
        travel.step(&seen(start, (9, 1), 3, here, &[]), &mut record)?;
        let reports = travel.step(
            &seen(start, (9, 1), 3, [0.0, 0.0, -950.0], &[]),
            &mut record,
        )?;
        assert_eq!(
            reports.first().map(|r| (r.done, r.origin)),
            Some((true, Origin::Bot(1)))
        );
        assert_eq!(record.held.last(), Some(&HeldPad::default()));

        send(
            &mut travel,
            Order::Go(to),
            Origin::Bot(2),
            &seen(start, (9, 1), 3, here, &[]),
            &mut record,
        )?;
        travel.step(&seen(start, (9, 1), 3, here, &[]), &mut record)?;
        // Stuck against a wall a second: he jumps.
        let second = start + Duration::from_secs(1);
        travel.step(&seen(second, (9, 1), 3, here, &[]), &mut record)?;
        assert_eq!(record.held.last().map(|pad| pad.buttons), Some(A_BUTTON));
        let stuck = start + GIVE_UP_AFTER;
        let reports = travel.step(&seen(stuck, (9, 1), 3, here, &[]), &mut record)?;
        assert_eq!(reports.first().map(|r| r.done), Some(false));
        Ok(())
    }

    #[test]
    fn a_walk_or_a_warp_is_not_given_up_for_the_time_the_game_was_paused() -> io::Result<()> {
        let start = Instant::now();
        let mut record = Record::default();
        let here = [0.0; 3];
        let paused_at = |now: Instant| Seen {
            playing: false,
            paused: true,
            ..seen(now, (9, 1), 3, here, &[])
        };
        let back = start + WARP_LIMIT + GIVE_UP_AFTER;
        let orders = [
            Order::Go([0.0, 0.0, -1000.0]),
            Order::Warp {
                level: 6,
                area: None,
            },
        ];
        for order in orders {
            let mut travel = Travel::default();
            send(
                &mut travel,
                order.clone(),
                Origin::Chat,
                &seen(start, (9, 1), 3, here, &[]),
                &mut record,
            )?;
            travel.step(&seen(start, (9, 1), 3, here, &[]), &mut record)?;
            // Paused for longer than either is given, then going on.
            let reports = travel.step(&paused_at(start + Duration::from_secs(1)), &mut record)?;
            assert_eq!(reports, [], "{order:?}");
            travel.step(&paused_at(back), &mut record)?;
            let reports = travel.step(&seen(back, (9, 1), 3, here, &[]), &mut record)?;
            assert_eq!(reports, [], "{order:?}");
            assert!(travel.doing().is_some(), "{order:?}");
        }
        Ok(())
    }

    #[test]
    fn stop_ends_what_mario_was_doing_and_a_walk_needs_a_level() -> io::Result<()> {
        let start = Instant::now();
        let mut record = Record::default();
        let mut travel = Travel::default();
        let here = [0.0; 3];
        send(
            &mut travel,
            Order::Go([0.0, 0.0, 900.0]),
            Origin::Bot(3),
            &seen(start, (9, 1), 3, here, &[]),
            &mut record,
        )?;
        travel.step(&seen(start, (9, 1), 3, here, &[]), &mut record)?;
        let (stopped, ended) = travel.order(
            Order::Stop,
            Origin::Chat,
            &seen(start, (9, 1), 3, here, &[]),
            &mut record,
        )?;
        assert_eq!(stopped.as_deref(), Ok("Stopped."));
        assert_eq!(
            ended.first().map(|report| report.origin),
            Some(Origin::Bot(3))
        );
        assert_eq!(record.held.last(), Some(&HeldPad::default()));

        let mut menu = seen(start, (9, 1), 3, here, &[]);
        menu.playing = false;
        let (refused, _) = travel.order(
            Order::Go([0.0, 0.0, 900.0]),
            Origin::Chat,
            &menu,
            &mut record,
        )?;
        assert!(refused.is_err());
        let (refused, _) = travel.order(
            Order::Goto("Nobody".into()),
            Origin::Chat,
            &seen(start, (9, 1), 3, here, &[]),
            &mut record,
        )?;
        assert_eq!(
            refused,
            Err("Nobody in a level is called Nobody.".to_owned())
        );
        Ok(())
    }

    #[test]
    fn an_order_at_the_title_screen_presses_into_a_level_and_is_then_carried_out() -> io::Result<()>
    {
        let start = Instant::now();
        let mut record = Record::default();
        let mut travel = Travel::default();
        let here = [0.0; 3];
        let at_menu = |now: Instant| {
            let mut menu = seen(now, (1, 0), 0, here, &[]);
            menu.playing = false;
            menu.in_level = false;
            menu
        };
        let order = Order::Warp {
            level: 9,
            area: None,
        };
        let (taken, _) = travel.order(order, Origin::Bot(4), &at_menu(start), &mut record)?;
        assert_eq!(
            taken.as_deref(),
            Ok("Getting into the game to warp to level 9.")
        );

        // At a menu, Start and A in turn, a press a second.
        let pressed = |record: &Record| record.held.last().map(|pad| pad.buttons);
        travel.step(&at_menu(start), &mut record)?;
        assert_eq!(pressed(&record), Some(START_BUTTON));
        let held_before = record.held.len();
        travel.step(&at_menu(start + Duration::from_millis(500)), &mut record)?;
        assert_eq!(record.held.len(), held_before);
        travel.step(&at_menu(start + ENTER_PRESS_EVERY), &mut record)?;
        assert_eq!(pressed(&record), Some(A_BUTTON));
        // In a level but not running, as at an act's choice: A alone.
        let mut choosing = at_menu(start + ENTER_PRESS_EVERY * 2);
        choosing.in_level = true;
        travel.step(&choosing, &mut record)?;
        travel.step(
            &{
                let mut again = choosing;
                again.now += ENTER_PRESS_EVERY;
                again
            },
            &mut record,
        )?;
        assert_eq!(pressed(&record), Some(A_BUTTON));

        // Running in a level: the controller is let go and the warp begins.
        let later = start + ENTER_PRESS_EVERY * 5;
        let reports = travel.step(&seen(later, (6, 1), 1, here, &[]), &mut record)?;
        assert_eq!(reports.len(), 0);
        assert_eq!(record.held.last(), Some(&HeldPad::default()));
        assert_eq!(travel.doing().as_deref(), Some("warping to level 9"));

        // One the player pauses on the way in lets go and is given up, pressing nothing more.
        let mut paused_on_way = Travel::default();
        let (_, _) = paused_on_way.order(
            Order::Follow("Luigi".into()),
            Origin::Chat,
            &at_menu(start),
            &mut record,
        )?;
        paused_on_way.step(&at_menu(start), &mut record)?;
        let mut paused = choosing;
        paused.paused = true;
        paused.now = start + ENTER_PRESS_EVERY * 3;
        let reports = paused_on_way.step(&paused, &mut record)?;
        assert!(reports.iter().any(|report| report.words.contains("paused")));
        assert_eq!(record.held.last(), Some(&HeldPad::default()));
        assert_eq!(paused_on_way.doing(), None);

        // One that never gets past the menus is given up.
        let mut stuck = Travel::default();
        let follow = Order::Follow("Luigi".into());
        let (_, _) = stuck.order(follow, Origin::Chat, &at_menu(start), &mut record)?;
        let reports = stuck.step(&at_menu(start + ENTER_LIMIT), &mut record)?;
        assert_eq!(reports.first().map(|report| report.done), Some(false));
        Ok(())
    }

    /// An area whose exits are these: each node's id, and the level, area and node it names.
    /// Mario can arrive by every one of them.
    fn exits(index: u8, to: &[(u8, (u8, u8, u8))]) -> Area {
        Area {
            index,
            nodes: to
                .iter()
                .map(|&(id, (to_level, to_area, to_node))| WarpNode {
                    id,
                    to_level,
                    to_area,
                    to_node,
                    position: None,
                    arrives: true,
                })
                .collect(),
            instant: Vec::new(),
        }
    }

    /// Level 6: in area 1, a painting to 9-2, a door to area 2 by its node 3, a door to a
    /// node area 2 lacks, a painting to an area that stops the game, and one to the title
    /// screen.
    fn level_six() -> Vec<Area> {
        vec![
            exits(
                1,
                &[
                    (25, (9, 2, 10)),
                    (17, (6, 2, 3)),
                    (18, (6, 2, 99)),
                    (19, (8, 7, 10)),
                    (20, (1, 1, 10)),
                ],
            ),
            exits(2, &[(3, (6, 1, 17))]),
        ]
    }

    #[test]
    fn an_exit_is_taken_to_the_node_it_names_wherever_that_comes_out() -> io::Result<()> {
        let start = Instant::now();
        let here = [0.0; 3];
        let mut record = Record {
            areas: level_six(),
            ..Record::default()
        };
        let mut travel = Travel::default();
        let at = seen(start, (6, 1), 5, here, &[]);
        let (taken, _) = travel.order(Order::Exit(25), Origin::Bot(7), &at, &mut record)?;
        assert_eq!(taken.as_deref(), Ok("Leaving by an exit to 9-2."));
        travel.step(&at, &mut record)?;
        // Straight to the node the exit names, in a level that is not loaded to be asked.
        assert_eq!(record.done, ["warp 9-2 node 0xa"]);
        let later = start + Duration::from_secs(2);
        let reports = travel.step(&seen(later, (9, 2), 6, here, &[]), &mut record)?;
        assert_eq!(
            reports,
            [Report {
                origin: Origin::Bot(7),
                done: true,
                words: "At 9-2.".into()
            }]
        );
        // By the exit's node, which a warp of the bridge's own might find no way to.
        assert_eq!(travel.take_reached(), None);

        // Some of B3313's areas send Mario on at once: where he came out is where the exit
        // leads, and no failure of the warp.
        send(
            &mut travel,
            Order::Exit(25),
            Origin::Bot(8),
            &at,
            &mut record,
        )?;
        travel.step(&at, &mut record)?;
        let reports = travel.step(&seen(later, (14, 3), 6, here, &[]), &mut record)?;
        let said = reports
            .first()
            .map(|report| (report.done, report.words.as_str()));
        let sent_on = "At 14-3: the exit names 9-2, and the game took Mario on from there.";
        assert_eq!(said, Some((true, sent_on)));

        // Within the level: by the node the door names, not one the bridge would pick.
        send(
            &mut travel,
            Order::Exit(17),
            Origin::Bot(9),
            &at,
            &mut record,
        )?;
        travel.step(&at, &mut record)?;
        assert_eq!(
            record.done.last().map(String::as_str),
            Some("warp 6-2 node 0x3")
        );
        Ok(())
    }

    #[test]
    fn an_exit_that_would_stop_the_game_or_is_none_is_refused() -> io::Result<()> {
        let start = Instant::now();
        let mut record = Record {
            areas: level_six(),
            ..Record::default()
        };
        let mut travel = Travel::default();
        let at = seen(start, (6, 1), 5, [0.0; 3], &[]);
        for (node, why) in [
            // Area 2 has no node 99 for Mario to arrive by.
            (18, "where Mario cannot arrive"),
            (19, "stops the game"),
            (20, "the title screen"),
            (99, "has no exit 99; it has 25, 17, 18, 19, 20."),
        ] {
            let (taken, _) = travel.order(Order::Exit(node), Origin::Chat, &at, &mut record)?;
            assert!(
                taken.as_ref().is_err_and(|said| said.contains(why)),
                "{node}: {taken:?}"
            );
        }
        // At a menu there is no area to leave.
        let menu = Seen {
            playing: false,
            in_level: false,
            ..at
        };
        let (taken, _) = travel.order(Order::Exit(25), Origin::Chat, &menu, &mut record)?;
        assert_eq!(taken, Err("Mario is not in a level now.".to_owned()));
        assert_eq!(travel.doing(), None);
        assert!(record.done.is_empty(), "nothing was written to the game");
        Ok(())
    }
}
