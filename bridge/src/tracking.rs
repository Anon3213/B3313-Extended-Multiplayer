//! `/track <player>`: the minimap marks one other player out, ringed where it has them, or an
//! arrow at its edge pointing the way to them (`crate::minimap`), and the player is told in the
//! chat which level and area they are in whenever that, or the player's own, changes. Like
//! `/map`, it is the player's own bridge's: it never reaches the server, which knows no such
//! command. `/track` alone, or naming the same player again, stops it, and it stops by itself
//! when the roster no longer has them.

use crate::travel::Other;
use b3313_protocol::{PlayerId, RosterEntry};

/// A `/track` the player sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Track {
    /// With the player it names, by name or number.
    Player(String),
    /// Alone, which stops tracking.
    Alone,
}

/// What a line typed for the chat asks, if it is `/track`.
pub(crate) fn command(line: &str) -> Option<Track> {
    let mut words = line.split_whitespace();
    if !words.next()?.eq_ignore_ascii_case("/track") {
        return None;
    }
    let player = words.collect::<Vec<_>>().join(" ");
    Some(if player.is_empty() {
        Track::Alone
    } else {
        Track::Player(player)
    })
}

/// The player `wanted` names in the roster: by the number `/list` shows, as the server's own
/// commands take one, else by name whatever the case, or the only one whose name begins so.
fn find<'a>(roster: &'a [RosterEntry], wanted: &str) -> Result<&'a RosterEntry, String> {
    if let Ok(number) = wanted.parse::<u8>() {
        return roster
            .iter()
            .find(|entry| entry.player.get() == number)
            .ok_or_else(|| format!("There is no player {number}; /list shows who is here."));
    }
    let lower = wanted.to_ascii_lowercase();
    let is_called = |entry: &&RosterEntry| entry.name.as_str().eq_ignore_ascii_case(wanted);
    if let Some(exact) = roster.iter().find(is_called) {
        return Ok(exact);
    }
    let begun: Vec<&RosterEntry> = roster
        .iter()
        .filter(|entry| entry.name.as_str().to_ascii_lowercase().starts_with(&lower))
        .collect();
    match begun.as_slice() {
        [only] => Ok(only),
        [] => Err(format!(
            "Nobody here is called {wanted}; /list shows who is."
        )),
        several => {
            let names: Vec<&str> = several.iter().map(|entry| entry.name.as_str()).collect();
            Err(format!("{wanted} could be {}.", names.join(" or ")))
        }
    }
}

/// The player the minimap tracks, if any.
#[derive(Debug, Default)]
pub(crate) struct Tracking {
    tracked: Option<Tracked>,
}

#[derive(Debug)]
struct Tracked {
    player: PlayerId,
    /// Their name, which finds them again under another number after joining again.
    name: String,
    /// What the player was last told: the tracked player's place and their own, or the
    /// tracked player in no level, as they were when tracking began.
    told: Option<Told>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Told {
    Places { theirs: (i16, u8), ours: (i16, u8) },
    InNoLevel,
}

impl Tracking {
    /// The player tracked now.
    pub(crate) fn player(&self) -> Option<PlayerId> {
        self.tracked.as_ref().map(|tracked| tracked.player)
    }

    /// Carries out a `/track`: what to tell the player. Nobody `hidden` says the game being
    /// played hides from them is tracked.
    pub(crate) fn ask(
        &mut self,
        asked: &Track,
        roster: &[RosterEntry],
        (me, hidden): (PlayerId, &dyn Fn(PlayerId) -> bool),
    ) -> String {
        let found = match asked {
            Track::Alone => None,
            Track::Player(wanted) => match find(roster, wanted) {
                Ok(found) => Some(found),
                Err(why) => return why,
            },
        };
        if let Some(found) = found {
            if found.player == me {
                return "That is you: the white arrow in the middle of the minimap.".to_owned();
            }
            if hidden(found.player) {
                return format!(
                    "{} hides from you: the minimap cannot track them.",
                    found.name.as_str()
                );
            }
            if self.player() != Some(found.player) {
                let name = found.name.as_str().to_owned();
                let words = format!("The minimap tracks {name}: /track again stops.");
                self.tracked = Some(Tracked {
                    player: found.player,
                    name,
                    told: None,
                });
                return words;
            }
        }
        // Alone, or naming the player tracked already.
        match self.tracked.take() {
            Some(stopped) => format!("The minimap no longer tracks {}.", stopped.name),
            None => "Usage: /track <player>, a name or a number from /list; /track alone stops."
                .to_owned(),
        }
    }

    /// Keeps to the tracked player as the roster lists them, by name, whose number may be
    /// another after joining again; what to tell the player if the roster no longer has them.
    pub(crate) fn follow_roster(&mut self, roster: &[RosterEntry]) -> Option<String> {
        let tracked = self.tracked.as_mut()?;
        if let Some(entry) = roster
            .iter()
            .find(|entry| entry.name.as_str() == tracked.name)
        {
            tracked.player = entry.player;
            return None;
        }
        // One who renames is lost too, as `/goto` loses them: their name was all there was to
        // tell them from whoever has their number now.
        let gone = self.tracked.take()?;
        Some(format!(
            "Nobody here is called {} now: the minimap no longer tracks them.",
            gone.name
        ))
    }

    /// Stops tracking a player `hidden` says the game being played now hides, as one who hides
    /// from a seeker; what to tell the player if it did.
    pub(crate) fn let_go_hidden(&mut self, hidden: &dyn Fn(PlayerId) -> bool) -> Option<String> {
        let tracked = self.tracked.take_if(|tracked| hidden(tracked.player))?;
        Some(format!(
            "{} hides from you now: the minimap no longer tracks them.",
            tracked.name
        ))
    }

    /// What to tell the player of where the tracked player is, of `others` in levels, with the
    /// player in `ours`: said when tracking begins, and when either goes to another area.
    pub(crate) fn tell_place(&mut self, others: &[Other], ours: (i16, u8)) -> Option<String> {
        let tracked = self.tracked.as_mut()?;
        let other = others.iter().find(|other| other.player == tracked.player);
        let now = match other {
            Some(other) => Told::Places {
                theirs: other.place,
                ours,
            },
            // Between areas, or at a menu for a moment: said only when tracking begins, so
            // that a warp is not two lines.
            None if tracked.told.is_some() => return None,
            None => Told::InNoLevel,
        };
        if tracked.told == Some(now) {
            return None;
        }
        tracked.told = Some(now);
        let name = &tracked.name;
        Some(match now {
            Told::InNoLevel => {
                format!("{name} is in no level now; the minimap marks them once they are.")
            }
            Told::Places { theirs, ours } if theirs == ours => format!("{name} is in this area."),
            Told::Places {
                theirs: (level, area),
                ours: (our_level, _),
            } if level == our_level => format!(
                "{name} is in area {area} of this level; a ringed dot is the way there, \
                 if the minimap has one."
            ),
            Told::Places {
                theirs: (level, area),
                ..
            // Warps may be off, by the session's rules or for a game: `/goto` is no promise.
            } => format!("{name} is in level {level}, area {area}; /goto {name} goes there if warps are on."),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Track, Tracking, command};
    use crate::travel::Other;
    use b3313_protocol::{Name, Outfit, PlayerId, Role, RosterEntry};

    fn named(player: &str) -> Track {
        Track::Player(player.to_owned())
    }

    /// Whom no game hides.
    fn nobody(_: PlayerId) -> bool {
        false
    }

    /// A seeker tracks no hider: not when asked, and not one tracked before the game began.
    #[test]
    fn a_player_the_game_hides_is_not_tracked_and_one_tracked_is_let_go() {
        let me = id(0);
        let roster = roster();
        let mut tracking = Tracking::default();
        tracking.ask(&named("Wario"), &roster, (me, &nobody));
        assert_eq!(tracking.let_go_hidden(&nobody), None);
        let hides_wario = |player: PlayerId| player == id(3);
        let said = tracking.let_go_hidden(&hides_wario);
        assert!(said.is_some_and(|said| said.contains("Wario hides from you now")));
        assert_eq!(tracking.player(), None);
        let said = tracking.ask(&named("wario"), &roster, (me, &hides_wario));
        assert!(said.contains("cannot track"), "{said}");
        assert_eq!(tracking.player(), None);
        tracking.ask(&named("Luigi"), &roster, (me, &hides_wario));
        assert_eq!(tracking.player(), Some(id(1)), "a seeker tracks another");
    }

    fn id(number: u8) -> PlayerId {
        PlayerId::new(number).unwrap_or_else(|| unreachable!("{number} is a player's number"))
    }

    fn entry(number: u8, name: &str) -> RosterEntry {
        RosterEntry {
            player: id(number),
            role: Role::Player,
            outfit: Outfit::of_player(id(number)),
            name: Name::new(name).unwrap_or_else(|| unreachable!("{name} is a name")),
        }
    }

    fn in_level(number: u8, place: (i16, u8)) -> Other {
        Other {
            player: id(number),
            name: String::new(),
            place,
            position: [0.0; 3],
            yaw: 0,
        }
    }

    fn roster() -> Vec<RosterEntry> {
        vec![
            entry(0, "Mario"),
            entry(1, "Luigi"),
            entry(2, "Luigi Jr"),
            entry(3, "Wario"),
        ]
    }

    #[test]
    fn track_is_read_in_any_case_with_a_player_or_none() {
        assert_eq!(command("/track Big Luigi"), Some(named("Big Luigi")));
        assert_eq!(command("/TRACK  3 "), Some(named("3")));
        assert_eq!(command("/track "), Some(Track::Alone));
        assert_eq!(command("/tracking Luigi"), None);
        assert_eq!(command("track Luigi"), None);
        assert_eq!(command(""), None);
    }

    #[test]
    fn a_player_is_tracked_by_number_or_name_and_naming_them_again_stops_it() {
        let me = id(0);
        let roster = roster();
        let mut tracking = Tracking::default();
        // By number, as /list shows it.
        let said = tracking.ask(&named("3"), &roster, (me, &nobody));
        assert_eq!(tracking.player(), Some(id(3)), "{said}");
        // By name, whatever the case: another player takes the place of the first.
        tracking.ask(&named("luigi"), &roster, (me, &nobody));
        assert_eq!(tracking.player(), Some(id(1)));
        // The same again, by either, stops it, and says so.
        let said = tracking.ask(&named("1"), &roster, (me, &nobody));
        assert_eq!(tracking.player(), None);
        assert!(said.contains("no longer tracks Luigi"), "{said}");
        // By the start of a name only one has.
        tracking.ask(&named("wa"), &roster, (me, &nobody));
        assert_eq!(tracking.player(), Some(id(3)));
        // Alone, it stops.
        let said = tracking.ask(&Track::Alone, &roster, (me, &nobody));
        assert_eq!(tracking.player(), None);
        assert!(said.contains("Wario"), "{said}");
    }

    #[test]
    fn nobody_by_that_name_or_number_or_oneself_is_not_tracked_and_the_player_is_told_why() {
        let me = id(0);
        let roster = roster();
        let mut tracking = Tracking::default();
        tracking.ask(&named("Wario"), &roster, (me, &nobody));
        for (wanted, why) in [
            ("Peach", "Nobody here is called Peach"),
            ("9", "There is no player 9"),
            ("lu", "could be Luigi or Luigi Jr"),
            ("Mario", "That is you"),
        ] {
            let said = tracking.ask(&named(wanted), &roster, (me, &nobody));
            assert!(said.contains(why), "{wanted}: {said}");
            // The tracked player is as they were.
            assert_eq!(tracking.player(), Some(id(3)), "{wanted}");
        }
        let said = tracking.ask(&Track::Alone, &Vec::new(), (me, &nobody));
        assert!(said.contains("no longer tracks Wario"), "{said}");
        let said = tracking.ask(&Track::Alone, &roster, (me, &nobody));
        assert!(said.starts_with("Usage"), "{said}");
    }

    #[test]
    fn tracking_follows_the_player_to_another_number_and_stops_when_they_leave() {
        let mut tracking = Tracking::default();
        tracking.ask(&named("Luigi"), &roster(), (id(0), &nobody));
        // Joined again after a restart, as 5.
        let again = [entry(0, "Mario"), entry(5, "Luigi")];
        assert_eq!(tracking.follow_roster(&again), None);
        assert_eq!(tracking.player(), Some(id(5)));
        // Gone.
        let said = tracking.follow_roster(&[entry(0, "Mario")]);
        assert!(said.is_some_and(|said| said.contains("Luigi")));
        assert_eq!(tracking.player(), None);
        assert_eq!(tracking.follow_roster(&[entry(0, "Mario")]), None);
    }

    #[test]
    fn the_player_is_told_where_the_tracked_player_is_as_either_changes_area() {
        let mut tracking = Tracking::default();
        assert_eq!(tracking.tell_place(&[], (9, 1)), None, "nobody tracked");
        tracking.ask(&named("Luigi"), &roster(), (id(0), &nobody));
        // Not in a level as tracking begins: said once, and not again as they come and go.
        let said = tracking.tell_place(&[], (9, 1));
        assert!(said.is_some_and(|said| said.contains("no level")));
        let said = tracking.tell_place(&[in_level(1, (6, 2))], (9, 1));
        assert!(said.is_some_and(|said| said.contains("level 6, area 2")));
        assert_eq!(tracking.tell_place(&[in_level(1, (6, 2))], (9, 1)), None);
        assert_eq!(tracking.tell_place(&[], (9, 1)), None);
        assert_eq!(tracking.tell_place(&[in_level(1, (6, 2))], (9, 1)), None);
        // The player goes to that level, then to that area.
        let said = tracking.tell_place(&[in_level(1, (6, 2))], (6, 1));
        assert!(said.is_some_and(|said| said.contains("area 2 of this level")));
        let said = tracking.tell_place(&[in_level(1, (6, 2)), in_level(3, (9, 1))], (6, 2));
        assert_eq!(said.as_deref(), Some("Luigi is in this area."));
    }
}
