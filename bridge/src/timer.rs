//! The session's timer and each player's stars since it was last reset, as the game shows
//! them (`b3313_protocol::Timer`, which the server sends whole): the time in the player's own
//! row of the list of players, after their name and their own stars, and each other player's
//! stars after their name, over their Mario and in the list. Both are text the game already
//! draws, so no change to the game was needed. `/timer show` and `/timer hide` in the chat,
//! which the bridge keeps for itself, show and hide all of it; the rest of `/timer` is the
//! server's.

use crate::layout::len::PING_BYTES;
use crate::layout::{LIST_NAME_LEFT, LIST_PING_RIGHT};
use crate::text;
use b3313_protocol::{PlayerId, Timer, clock};
use std::time::{Duration, Instant};

/// How wide the player's own row of the list may have its name and what follows it drawn: the
/// list (`draw_list_row` and `draw_list` in `Multiplayer/people.c`) draws the name
/// `LIST_NAME_LEFT` pixels into the row and the player's round trip, of up to three digits,
/// ending `LIST_PING_RIGHT` pixels in, and two pixels are kept between them.
fn own_row_pixels() -> u32 {
    (LIST_PING_RIGHT - LIST_NAME_LEFT - 2).saturating_sub(text::widest(PING_BYTES - 1))
}

/// Whether `line` is `/timer show` or `/timer hide`, in any case, and which: the bridge's own,
/// never sent to the server.
pub(crate) fn shown_by(line: &str) -> Option<bool> {
    let mut words = line.split_whitespace();
    let command = words.next()?;
    let asked = words.next()?;
    if !command.eq_ignore_ascii_case("/timer") || words.next().is_some() {
        return None;
    }
    if asked.eq_ignore_ascii_case("show") {
        Some(true)
    } else if asked.eq_ignore_ascii_case("hide") {
        Some(false)
    } else {
        None
    }
}

/// The timer and the stars as the server last told them, and whether the player wants them.
#[derive(Debug)]
pub(crate) struct TimerShown {
    shown: bool,
    /// What the server last said, and when it arrived, which a running timer counts on from.
    told: Option<(Timer, Instant)>,
    /// The own row last made, kept as it is asked for on every pass of the session's loop and
    /// changes at most once a second.
    row: Option<OwnRow>,
}

/// The player's own row, and all it was made from.
#[derive(Debug)]
struct OwnRow {
    name: String,
    me: PlayerId,
    /// The timer's whole seconds, which is all `clock` shows; none while there is no timer.
    second: Option<u64>,
    stars: Option<u16>,
    text: String,
}

impl TimerShown {
    pub(crate) const fn new(shown: bool) -> Self {
        Self {
            shown,
            told: None,
            row: None,
        }
    }

    /// Takes the timer the server sent, arrived at `now`, and says whether the stars the game
    /// shows changed with it. The time is drawn anew as each second passes: see `own_row`.
    pub(crate) fn take(&mut self, timer: Timer, now: Instant) -> bool {
        let before = self.told.map(|(told, _)| told.stars);
        self.told = Some((timer, now));
        self.shown && before != Some(timer.stars)
    }

    /// Shows or hides it all, as the player asked.
    pub(crate) fn show(&mut self, shown: bool) {
        self.shown = shown;
    }

    /// What the timer reads at `now`, if the server told one and the player wants it.
    fn reads(&self, now: Instant) -> Option<Duration> {
        let (timer, arrived) = self.told.filter(|_| self.shown)?;
        let since = now.saturating_duration_since(arrived);
        Some(timer.counted + if timer.running { since } else { Duration::ZERO })
    }

    /// What follows the player's own name, `me`, in a list a recompiled game draws: their
    /// stars and what the timer reads, as " 3* 12:34", or nothing while neither is shown.
    pub(crate) fn own_after(&self, me: PlayerId, now: Instant) -> String {
        let stars = self.after_name(me);
        match self.reads(now) {
            Some(time) => format!("{stars} {}", clock(time)),
            None => stars,
        }
    }

    /// What follows `player`'s name for their stars, as " 3*", if they collected any since
    /// the reset and the player wants it shown; nothing otherwise.
    pub(crate) fn after_name(&self, player: PlayerId) -> String {
        self.stars_of(player)
            .filter(|&stars| stars > 0)
            .map_or_else(String::new, |stars| format!(" {stars}*"))
    }

    /// The stars `player` collected since the reset, if the server told them and the player
    /// wants them shown.
    fn stars_of(&self, player: PlayerId) -> Option<u16> {
        let (timer, _) = self.told.filter(|_| self.shown)?;
        timer.stars.get(usize::from(player.get())).copied()
    }

    /// The player's own row of the list, `me` named `name`: the name, their stars, and what
    /// the timer reads, as "Mario 3* 12:34", the name cut short as the room left needs; the
    /// name alone while there is no timer to show. Made anew only when any of that changed.
    pub(crate) fn own_row(&mut self, name: &str, me: PlayerId, now: Instant) -> &str {
        let reads = self.reads(now);
        let second = reads.map(|time| time.as_secs());
        let stars = self.stars_of(me);
        let is_kept = self.row.as_ref().is_some_and(|row| {
            row.name == name && row.me == me && row.second == second && row.stars == stars
        });
        if !is_kept {
            let text = match reads {
                Some(time) => {
                    let after = format!("{} {}", self.after_name(me), clock(time));
                    crate::people::name_within(name, &after, own_row_pixels())
                }
                None => name.to_owned(),
            };
            self.row = Some(OwnRow {
                name: name.to_owned(),
                me,
                second,
                stars,
                text,
            });
        }
        self.row.as_ref().map_or("", |row| row.text.as_str())
    }

    /// Forgets what the server said, as when the bridge has lost it: a running timer would
    /// count on with nobody to correct it, and the stars are by the players' numbers, which
    /// may be others' once the bridge joins again. Nothing is shown until the server says.
    pub(crate) fn forget(&mut self) {
        self.told = None;
    }
}

#[cfg(test)]
mod tests {
    use super::{TimerShown, own_row_pixels};
    use crate::text;
    use b3313_protocol::{PlayerId, SESSION_SIZE, Timer};
    use std::time::{Duration, Instant};

    fn id(number: u8) -> PlayerId {
        PlayerId::new(number).unwrap_or_else(|| unreachable!("a player's number"))
    }

    fn timer(running: bool, seconds: u64, stars: &[(usize, u16)]) -> Timer {
        let mut counts = [0; SESSION_SIZE];
        for &(number, count) in stars {
            if let Some(slot) = counts.get_mut(number) {
                *slot = count;
            }
        }
        Timer {
            running,
            counted: Duration::from_secs(seconds),
            stars: counts,
        }
    }

    /// A running timer counts on from what the server said; a stopped one stays; and the row
    /// with it fits the room the player's round trip leaves, the name cut short for it.
    #[test]
    fn the_own_row_counts_on_while_the_timer_runs_and_fits_before_the_round_trip() {
        let now = Instant::now();
        let mut shown = TimerShown::new(true);
        assert_eq!(
            shown.own_row("Mario", id(0), now),
            "Mario",
            "nothing told yet"
        );
        shown.take(timer(true, 754, &[(0, 3)]), now);
        let later = now + Duration::from_millis(2500);
        assert_eq!(shown.own_row("Mario", id(0), later), "Mario 3* 12:36");
        shown.take(timer(false, 754, &[]), now);
        assert_eq!(shown.own_row("Mario", id(0), later), "Mario 12:34");
        // The widest name there is, and a time of hours: cut, and the time whole.
        shown.take(timer(true, 3600, &[(0, 12)]), now);
        let row = shown.own_row(&"M".repeat(16), id(0), now);
        assert!(row.ends_with("M 12* 1:00:00"), "{row}");
        assert!(text::width(row) <= own_row_pixels(), "{row}");
        assert!(text::width(&format!("M{row}")) > own_row_pixels(), "{row}");
    }

    /// Asked again within the same second, the row is the one already made, not made anew;
    /// the next second, or other stars, make another.
    #[test]
    fn the_own_row_is_made_anew_only_when_what_it_shows_changes() {
        let now = Instant::now();
        let mut shown = TimerShown::new(true);
        shown.take(timer(true, 5, &[(0, 1)]), now);
        let first = shown.own_row("Mario", id(0), now).as_ptr();
        let again = shown.own_row("Mario", id(0), now + Duration::from_millis(400));
        assert_eq!((again, again.as_ptr()), ("Mario 1* 0:05", first));
        let later = now + Duration::from_millis(1000);
        assert_eq!(shown.own_row("Mario", id(0), later), "Mario 1* 0:06");
        shown.take(timer(true, 6, &[(0, 2)]), later);
        assert_eq!(shown.own_row("Mario", id(0), later), "Mario 2* 0:06");
        assert_eq!(shown.own_row("Luigi", id(0), later), "Luigi 2* 0:06");
    }

    /// A name of narrow letters fits the pixels long before the characters run out: it is
    /// cut to what the game's field for a name holds, the time whole after it.
    #[test]
    fn the_own_row_fits_the_names_field_as_well_as_its_pixels() {
        let now = Instant::now();
        let mut shown = TimerShown::new(true);
        shown.take(timer(true, 5, &[]), now);
        let narrow = "i".repeat(16);
        assert!(text::width(&format!("{narrow} 0:05")) <= own_row_pixels());
        let row = shown.own_row(&narrow, id(0), now);
        assert_eq!(row, format!("{} 0:05", "i".repeat(14)));
        assert_eq!(row.len(), crate::layout::len::NAME_BYTES - 1);
    }

    /// Forgotten, as when the server is lost, nothing is shown until it says again.
    #[test]
    fn nothing_is_shown_once_what_the_server_said_is_forgotten() {
        let now = Instant::now();
        let mut shown = TimerShown::new(true);
        shown.take(timer(true, 5, &[(2, 1)]), now);
        shown.forget();
        assert_eq!(shown.own_row("Mario", id(0), now), "Mario");
        assert_eq!(shown.after_name(id(2)), "");
    }

    /// `/timer show` and `/timer hide` are the bridge's; anything else of `/timer` the server's.
    #[test]
    fn only_show_and_hide_of_the_timer_are_the_bridges() {
        assert_eq!(super::shown_by("/timer show"), Some(true));
        assert_eq!(super::shown_by(" /TIMER  Hide "), Some(false));
        for line in [
            "/timer",
            "/timer stop",
            "/timer show me",
            "/timers hide",
            "timer hide",
        ] {
            assert_eq!(super::shown_by(line), None, "{line}");
        }
    }

    /// Stars follow a name only from the first, and nothing at all is shown while the player
    /// hid it; a change of stars is the game's to be told, and only while shown.
    #[test]
    fn stars_follow_names_once_there_are_any_and_nothing_shows_while_hidden() {
        let now = Instant::now();
        let mut shown = TimerShown::new(true);
        assert!(shown.take(timer(true, 0, &[(2, 1)]), now), "the first word");
        assert!(
            !shown.take(timer(true, 5, &[(2, 1)]), now),
            "only the time moved on"
        );
        assert_eq!(shown.after_name(id(2)), " 1*");
        assert_eq!(shown.after_name(id(1)), "", "none yet");
        shown.show(false);
        assert_eq!(shown.after_name(id(2)), "");
        assert_eq!(shown.own_row("Mario", id(0), now), "Mario");
        assert!(
            !shown.take(timer(true, 6, &[(2, 2)]), now),
            "nothing shown changes"
        );
        shown.show(true);
        assert_eq!(shown.after_name(id(2)), " 2*");
    }
}
