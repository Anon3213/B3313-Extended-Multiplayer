//! The minimap's turn in the session (`crate::minimap` draws it): reads the loaded area's walls
//! and warps when the game loads one, and draws the map again for the game to show while Mario
//! runs in a level and the player wants it, which `/map` and the map's key turn. It also
//! carries out `/track` (`crate::tracking`), whose player the map marks out, and marks the
//! places others pinged for `PING_SHOWN` from when each came.

use crate::assist;
use crate::game::{self, Area};
use crate::interpolation::Interpolator;
use crate::mailbox::Mailbox;
use crate::minimap::{Mark, Terrain, View, draw};
use crate::people::{MapToggle, People};
use crate::ram::ProcessMemory;
use crate::tracking::Tracking;
use b3313_protocol::{PING_SHOWN, Ping, PlayerId, Whereabouts};
use std::io;
use std::time::{Duration, Instant};

/// How often the map is drawn again: often enough that the marks move smoothly.
const DRAW_EVERY: Duration = Duration::from_millis(50);
/// How long one ring of a ping takes to grow, before the next begins.
const PING_PULSE: Duration = Duration::from_millis(800);

/// A place another player marked, and since when this bridge has had it.
#[derive(Debug)]
struct Pinged {
    ping: Ping,
    since: Instant,
}

/// The pings to mark at `now`: those `kept` already, those `arrived` since that are new, by
/// their ids, each player's newest alone, and none older than `PING_SHOWN`.
fn take_in_pings(kept: &mut Vec<Pinged>, arrived: Vec<Ping>, now: Instant) {
    for ping in arrived {
        if kept.iter().any(|pinged| pinged.ping == ping) {
            continue;
        }
        kept.retain(|pinged| pinged.ping.from != ping.from);
        kept.push(Pinged { ping, since: now });
    }
    kept.retain(|pinged| now.saturating_duration_since(pinged.since) < PING_SHOWN);
}

/// How far through its growing a ping's ring is, `shown_for` after it came.
fn pulse(shown_for: Duration) -> f32 {
    let period = PING_PULSE.as_secs_f32();
    (shown_for.as_secs_f32() % period) / period
}

/// The minimap from one turn of the session to the next: the loaded area's terrain and warps,
/// read again only when the game loads another area, and whether the game shows the map.
#[derive(Debug, Default)]
pub(crate) struct Minimap {
    /// Whether the player wants the map: as the session's options began it, then as `/map`
    /// and the map's key have turned it.
    wanted: bool,
    /// The area the terrain is of, by its place and the game's count of areas loaded.
    area: Option<((i16, u8), u32)>,
    terrain: Terrain,
    warps: Vec<Area>,
    drawn: Option<Instant>,
    shown: bool,
    /// The player `/track` marks out on the map.
    tracking: Tracking,
    /// The places others marked, for as long as they are marked: taken in whether the map is
    /// shown or not, so that one shown again has those still marked.
    pings: Vec<Pinged>,
}

impl Minimap {
    pub(crate) fn new(wanted: bool) -> Self {
        Self {
            wanted,
            // Not known: a bridge before this one, closed or killed, may have left the map
            // shown, which the game would go on drawing under this one's lease.
            shown: true,
            ..Self::default()
        }
    }

    /// Shows or hides the map as the player asked since the last turn, and draws it again if
    /// it is due, for the game to show while Mario runs in a level, or hides it otherwise.
    /// `drawn` holds the other players as the session draws them.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read or written.
    pub(crate) fn turn<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        people: &mut People,
        me: PlayerId,
        (drawn, playing): (&Interpolator, bool),
    ) -> io::Result<()> {
        self.track_as_asked(people, me);
        let arrived = people.take_pings();
        if !arrived.is_empty() {
            // A new mark drawn at once, not up to a turn later.
            self.drawn = None;
        }
        take_in_pings(&mut self.pings, arrived, Instant::now());
        for toggle in people.take_map_toggles() {
            self.wanted = match toggle {
                MapToggle::Command | MapToggle::Key => !self.wanted,
                MapToggle::To(wanted) => wanted,
            };
            people.note_minimap(self.wanted);
            // The key is seen to work; the command, typed into the chat, is answered there.
            if toggle == MapToggle::Command {
                people.say_here(if self.wanted {
                    "The minimap is shown."
                } else {
                    "The minimap is hidden: /map shows it again."
                });
            }
            // Drawn at once when shown again, not up to a turn later.
            self.drawn = None;
        }
        if !self.wanted {
            return self.hide(mailbox);
        }
        let now = Instant::now();
        let is_due = self
            .drawn
            .is_none_or(|drawn| now.saturating_duration_since(drawn) >= DRAW_EVERY);
        if !is_due || !mailbox.is_ready()? {
            return Ok(());
        }
        self.drawn = Some(now);
        let ram = mailbox.ram();
        let current = game::place(ram)?;
        // As travel does, Mario is where the game published him only while he runs and the
        // place it published is the one it keeps: not while an area loads.
        let here = mailbox
            .read_local_player()?
            .map(|state| Whereabouts::of(&state))
            .filter(|here| playing && (here.level, here.area) == current);
        let Some(here) = here else {
            return self.hide(mailbox);
        };
        let area = (current, mailbox.area_loads()?);
        if self.area != Some(area) {
            let Some(surfaces) = game::static_surfaces(ram)? else {
                return self.hide(mailbox);
            };
            self.terrain = Terrain::of(&surfaces);
            self.warps = game::areas(ram)?;
            self.area = Some(area);
        }
        let mario = game::mario(ram)?;
        let view = View::new(here.position, mario.camera_yaw);
        let others = assist::named(people, me, &drawn.sample(now));
        if let Some(words) = self.tracking.tell_place(&others, current) {
            people.say_here(&words);
        }
        let mut marks = self.ping_marks(people, current, now);
        for other in others {
            let outfit = people.outfit_of(other.player);
            let tracked = self.tracking.player() == Some(other.player);
            if other.place == current {
                marks.push(Mark::Player {
                    position: other.position,
                    yaw: other.yaw,
                    outfit,
                    tracked,
                });
            } else if other.place.0 == current.0
                && let Some(position) = self.warp_toward(current.1, other.place.1)
            {
                marks.push(Mark::Through {
                    position,
                    outfit,
                    tracked,
                });
            }
        }
        marks.push(Mark::You { yaw: mario.yaw });
        mailbox.show_map(&draw(&self.terrain, &view, &marks))?;
        self.shown = true;
        Ok(())
    }

    /// Carries out each `/track` the player sent, and stops tracking a player the roster no
    /// longer has; not while this player is not listed either, as while the link is lost and
    /// nobody is.
    fn track_as_asked(&mut self, people: &mut People, me: PlayerId) {
        let game = people.game();
        let hidden = |other| game.hides(me, other);
        if let Some(words) = self.tracking.let_go_hidden(&hidden) {
            people.say_here(&words);
            self.drawn = None;
        }
        for asked in people.take_tracks() {
            let before = self.tracking.player();
            let game = people.game();
            let hidden = |other| game.hides(me, other);
            let mut words = self.tracking.ask(&asked, people.roster(), (me, &hidden));
            let began = self
                .tracking
                .player()
                .is_some_and(|now| before != Some(now));
            if began && !self.wanted {
                words.push_str(" The minimap is hidden: /map shows it.");
            }
            people.say_here(&words);
            // The mark changed: drawn at once, not up to a turn later.
            self.drawn = None;
        }
        if people.is_listed()
            && let Some(words) = self.tracking.follow_roster(people.roster())
        {
            people.say_here(&words);
            self.drawn = None;
        }
    }

    /// The marks of the pings kept, for the map of `current`, the loaded area, at `now`: each
    /// where it is in this area, or at the warp toward its area of this level if one leads
    /// straight there, and in their player's outfit. One of another level, or of an area no
    /// warp leads to, is in the chat alone.
    fn ping_marks(&self, people: &People, current: (i16, u8), now: Instant) -> Vec<Mark> {
        let mut marks = Vec::new();
        for pinged in &self.pings {
            let ping = &pinged.ping;
            let position = if (ping.level, ping.area) == current {
                Some(ping.position.get())
            } else if ping.level == current.0 {
                self.warp_toward(current.1, ping.area)
            } else {
                None
            };
            if let Some(position) = position {
                marks.push(Mark::Ping {
                    position,
                    outfit: people.outfit_of(ping.from),
                    pulse: pulse(now.saturating_duration_since(pinged.since)),
                });
            }
        }
        marks
    }

    /// Where a warp of area `from`, the loaded one, leads straight to area `to` of this level.
    fn warp_toward(&self, from: u8, to: u8) -> Option<[f32; 3]> {
        let level = self.area.map(|((level, _), _)| level)?;
        self.warps
            .iter()
            .find(|area| area.index == from)?
            .nodes
            .iter()
            .filter(|node| i16::from(node.to_level) == level && node.to_area == to)
            .find_map(|node| node.position)
    }

    fn hide<M: ProcessMemory>(&mut self, mailbox: &Mailbox<M>) -> io::Result<()> {
        // Only into a game that has marked its mailbox: any other uses that RAM as its own.
        if self.shown && mailbox.is_ready()? {
            mailbox.hide_map()?;
            self.shown = false;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Minimap, PING_PULSE, Pinged, pulse, take_in_pings};
    use b3313_protocol::{PING_SHOWN, Ping, Position};
    use std::time::{Duration, Instant};

    fn ping(from: u8, id: u16) -> Ping {
        Ping {
            from: PlayerId::new(from).unwrap_or_else(|| unreachable!("{from} is a number")),
            id,
            level: 6,
            area: 1,
            position: Position::new([0.0; 3]).unwrap_or_else(|| unreachable!("a place")),
        }
    }

    fn marked(kept: &[Pinged]) -> Vec<(u8, u16)> {
        let pings = kept.iter().map(|pinged| pinged.ping);
        pings.map(|ping| (ping.from.get(), ping.id)).collect()
    }

    /// A ping comes in a few packets, and a player's newer one replaces their older; each is
    /// marked from when it first came, for as long as `PING_SHOWN`, and gone after.
    #[test]
    fn a_ping_is_marked_once_from_when_it_came_and_gone_after_its_time() {
        let start = Instant::now();
        let mut kept = Vec::new();
        take_in_pings(&mut kept, vec![ping(1, 7), ping(1, 7), ping(2, 8)], start);
        assert_eq!(marked(&kept), [(1, 7), (2, 8)]);
        // The same again a moment later neither doubles it nor puts its time back.
        let soon = start + Duration::from_millis(100);
        take_in_pings(&mut kept, vec![ping(1, 7)], soon);
        assert_eq!(marked(&kept), [(1, 7), (2, 8)]);
        let player_1 = kept.iter().find(|pinged| pinged.ping.from.get() == 1);
        assert_eq!(player_1.map(|pinged| pinged.since), Some(start));
        // Player 1 pings again: the newer alone.
        let later = start + Duration::from_secs(2);
        take_in_pings(&mut kept, vec![ping(1, 9)], later);
        assert_eq!(marked(&kept), [(2, 8), (1, 9)]);
        take_in_pings(&mut kept, Vec::new(), start + PING_SHOWN);
        assert_eq!(marked(&kept), [(1, 9)], "the first gone after its time");
        take_in_pings(&mut kept, Vec::new(), later + PING_SHOWN);
        assert_eq!(marked(&kept), []);
    }

    #[test]
    fn a_pings_ring_grows_and_begins_again() {
        assert!(pulse(Duration::ZERO).abs() < 1e-6);
        let half = pulse(PING_PULSE / 2);
        assert!((half - 0.5).abs() < 1e-3, "{half}");
        assert!(pulse(PING_PULSE + PING_PULSE / 4) < half);
    }
    use crate::interpolation::Interpolator;
    use crate::layout;
    use crate::mailbox::Mailbox;
    use crate::mailbox::testing::{game, make_ready};
    use crate::people::People;
    use crate::ram::N64Ram;
    use crate::session::testing::options;
    use b3313_protocol::PlayerId;
    use std::io;
    use std::net::Ipv4Addr;

    #[test]
    fn a_map_an_earlier_bridge_left_shown_is_hidden_once_the_game_is_ready() -> io::Result<()> {
        let process = game();
        let ram = N64Ram::new(&process, 0);
        let shown = layout::MAP_ADDR + layout::MAP_SHOWN_OFFSET;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut people = People::new(&options((Ipv4Addr::LOCALHOST, 9).into()));
        let me = PlayerId::new(0).ok_or_else(|| io::Error::other("no player 0"))?;
        let drawn = Interpolator::default();
        // The session starts with the map hidden.
        let mut minimap = Minimap::new(false);

        // A game not marked ready: its RAM is its own, and nothing is written there.
        ram.write(shown, &1_u32.to_be_bytes())?;
        minimap.turn(&mailbox, &mut people, me, (&drawn, false))?;
        assert_eq!(ram.read_u32(shown)?, 1);

        make_ready(&process)?;
        minimap.turn(&mailbox, &mut people, me, (&drawn, false))?;
        assert_eq!(ram.read_u32(shown)?, 0);
        Ok(())
    }
}
