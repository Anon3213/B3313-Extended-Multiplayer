//! What several games share: the outfit that marks one side out, a touch between two Marios,
//! how long a player may be away from a level, and the chat's words for their settings and
//! refusals.

use super::Present;
use b3313_protocol::{Outfit, Whereabouts};
use std::time::Duration;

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
/// How long a player may have no Mario in a level, all told, while a game counts it and still
/// not lose by it: a hider still counts as having lasted when time is up, and tag counts only
/// the time beyond it as time it. A lost connection is joined again within a few seconds and a
/// game reset is back about as soon, and thirty seconds allows two of either. More would let a
/// hider out of every seeker's reach, at a menu or with the network cut, for a sixth of a
/// three-minute game.
pub const AWAY_ALLOWED: Duration = Duration::from_secs(30);
/// How long the bridges of those who chase, hunters or whoever is it first, hold them still as
/// a game begins: enough for the others to leave the room the game began in.
pub const HEAD_START: Duration = Duration::from_secs(10);

/// What a game's starting says when the player it names to take a part is not in the session.
pub const NOT_LISTED: &str = "That player is not listed yet.";

/// Whether two Marios touch: in the same level and area, within `TAG_REACH` side to side and
/// `TAG_HEIGHT` up or down. A place that is not a number touches nothing. Hide-and-seek judges
/// a find this way, and tag a tag.
pub(crate) fn touching(one: &Whereabouts, other: &Whereabouts) -> bool {
    if (one.level, one.area) != (other.level, other.area) {
        return false;
    }
    let [x, y, z] = one.position;
    let [to_x, to_y, to_z] = other.position;
    let (across, along, up) = (to_x - x, to_z - z, to_y - y);
    across.hypot(along) <= TAG_REACH && up.abs() <= TAG_HEIGHT
}

/// What the side a game marks out wears while it runs, seekers, hunters or whoever is it:
/// orange, the color hunters wear to be seen, which no other outfit is near but red, Mario's
/// own, which has blue overalls where orange has teal.
#[must_use]
pub fn seekers_outfit() -> Outfit {
    Outfit::named("orange").unwrap_or_else(|| unreachable!("orange is one of the outfits"))
}

/// What a player is to wear over `own` while a game marks out one side by `seekers_outfit`:
/// that, if they are `marked`; another if their own is it, one nobody of `others` wears where
/// there is one; and else their own.
pub(crate) fn dress_marked(marked: bool, own: Outfit, others: &[Outfit]) -> Option<Outfit> {
    let orange = seekers_outfit();
    if marked {
        return Some(orange);
    }
    if own != orange {
        return None;
    }
    let mut free = Outfit::all().filter(|outfit| *outfit != orange);
    let unworn = Outfit::all().find(|o| *o != orange && !others.contains(o));
    unworn.or_else(|| free.next())
}

/// Whether a player may choose `outfit` as their own while a game marks out one side by
/// `seekers_outfit`, as `Game::may_choose` says: not it, unless they are `marked`, who are told
/// they wear their choice once the game ends. `side` names the marked side in the chat's words,
/// as "Seekers".
///
/// # Errors
/// Fails, with a line for the player, if they are not marked and chose orange.
pub(crate) fn may_choose_marked(
    marked: Option<bool>,
    outfit: Outfit,
    side: &str,
) -> Result<Option<String>, String> {
    match marked {
        Some(false) if outfit == seekers_outfit() => Err(format!(
            "{side} wear orange while the game runs: choose another color."
        )),
        Some(true) => Ok(Some(format!(
            "You wear {} once the game ends: {} wear orange until then.",
            outfit.name(),
            side.to_ascii_lowercase()
        ))),
        _ => Ok(None),
    }
}

/// Those on `roll` with a Mario in a level, two at the least for `game` to begin.
///
/// # Errors
/// Fails, with a line for whoever asked, while fewer than two are: `game` as the line begins
/// with it, as "A hunt".
pub(crate) fn two_in_a_level<'r>(
    game: &str,
    roll: &'r [Present],
) -> Result<Vec<&'r Present>, String> {
    let playing: Vec<&Present> = roll.iter().filter(|p| p.whereabouts.is_some()).collect();
    if playing.len() < 2 {
        let now = if playing.is_empty() {
            "nobody is"
        } else {
            "1 player is"
        };
        return Err(format!(
            "{game} needs two players in a level, and {now} in one now."
        ));
    }
    Ok(playing)
}

/// The number `word` is, if it is digits alone; one too large to hold is the most there is.
pub(crate) fn number_of(word: &str) -> Option<u64> {
    let is_number = !word.is_empty() && word.bytes().all(|byte| byte.is_ascii_digit());
    is_number.then(|| word.parse().unwrap_or(u64::MAX))
}

/// The time `word` gives in minutes, as `3m`, of any case.
pub(crate) fn minutes(word: &str) -> Option<Duration> {
    let digits = word.strip_suffix(['m', 'M'])?;
    number_of(digits).map(|minutes| Duration::from_secs(minutes.saturating_mul(60)))
}

/// The unit a game's setting of time is given in, as its refusal says it.
#[derive(Clone, Copy, Debug)]
pub(crate) enum TimeUnit {
    Seconds,
    Minutes,
    /// Minutes, of a game's whole length.
    MinutesLong,
}

/// `time`, if it is from the first of `range` to the second; if not, what to say, as `what`
/// and the range in `unit`, then `example`: "A race is 1 to 30 minutes long, as 10m."
pub(crate) fn within(
    time: Duration,
    (least, most): (Duration, Duration),
    what: &str,
    unit: TimeUnit,
    example: &str,
) -> Result<Duration, String> {
    if (least..=most).contains(&time) {
        return Ok(time);
    }
    let (per, unit) = match unit {
        TimeUnit::Seconds => (1, "seconds"),
        TimeUnit::Minutes => (60, "minutes"),
        TimeUnit::MinutesLong => (60, "minutes long"),
    };
    let (least, most) = (least.as_secs() / per, most.as_secs() / per);
    Err(format!("{what} {least} to {most} {unit}, as {example}."))
}

/// The time `word` gives in seconds, as `30s`, of any case.
pub(crate) fn seconds(word: &str) -> Option<Duration> {
    let digits = word.strip_suffix(['s', 'S'])?;
    number_of(digits).map(Duration::from_secs)
}
