//! A warp under way, and the node of an area it arrives by.

use super::places::{cannot_enter, cannot_start, check_place};
use super::{A_BUTTON, ENTER_PRESS_EVERY, HOLD_FRAMES, Moves, Seen, WARP_AGAIN_AFTER, WARP_LIMIT};
use crate::game::{Area, PAINTING_ENTRY_NODE};
use crate::mailbox::HeldPad;
use std::io;
use std::time::{Duration, Instant};

/// A warp under way: to the level, started afresh, and then to the area in it.
#[derive(Debug)]
pub(super) struct Warping {
    pub(super) level: i16,
    pub(super) area: Option<u8>,
    /// The node to arrive by, for a warp through one of the game's own exits, which names
    /// it; None for a warp that is to find a node of the area itself.
    pub(super) node: Option<u8>,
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
pub(super) enum WarpStep {
    Underway,
    Arrived,
    Failed(String),
}

impl Warping {
    pub(super) fn to(level: i16, area: Option<u8>, place: (i16, u8)) -> Self {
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
    pub(super) fn through(areas: &[Area], seen: &Seen<'_>, node: u8) -> Result<Self, String> {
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
    pub(super) fn arrival(&self, (level, area): (i16, u8)) -> String {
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

    pub(super) fn advance(
        &mut self,
        seen: &Seen<'_>,
        moves: &mut impl Moves,
    ) -> io::Result<WarpStep> {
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
pub(super) fn node_into(areas: &[Area], level: i16, area: u8) -> Result<u8, String> {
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
