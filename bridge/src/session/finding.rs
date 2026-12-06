//! Finding the game in the emulator's memory: at first, once it runs, and again when it is no
//! longer where it was found, as when the emulator closes it or loads it again.

use super::Session;
use super::api::{End, Event};
use super::rejoin::REJOIN_FOR;
use crate::mailbox::Mailbox;
use crate::process::Process;
use crate::ram::{N64Ram, ProcessMemory, Search, TimersSeen, attach};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const BOOT_TIMEOUT: Duration = Duration::from_secs(60);
const BOOT_POLL_INTERVAL: Duration = Duration::from_millis(250);
/// How long the game is looked for only in the memory the emulator has in use, and how long
/// between the searches of all its memory after that: see `Search`. A game boots well within
/// this, so one that starts with its bridge is found the cheap way; only a game long running
/// whose code Windows has taken out of memory waits this long and pays for a full search.
const FULL_SEARCH_EVERY: Duration = Duration::from_secs(20);
/// A game whose mailbox has been unmarked this long where it was found is looked for elsewhere
/// in the emulator's memory, where the emulator may have loaded it again: longer than a reset
/// leaves it unmarked. One whose memory there cannot be read is looked for at once, and one
/// whose frames stand still once its player is taken for away (`STOPPED_AFTER`).
pub(super) const LOOK_ELSEWHERE_AFTER: Duration = Duration::from_secs(2);
/// How often it is looked for meanwhile, as long as it is not running: each look reads all
/// the memory the emulator has in use, which holds the session up for a moment, and the
/// emulator's menu may be open for minutes. While the game is still where it was, marked and
/// standing still, as behind that menu, each wait is twice the last, up to `LOOK_AGAIN_MOST`;
/// and that is the wait for a game the player was told is the wrong ROM.
pub(super) const LOOK_AGAIN_EVERY: Duration = Duration::from_secs(5);
pub(super) const LOOK_AGAIN_MOST: Duration = Duration::from_secs(60);
/// How soon a look follows one that saw a copy of the game elsewhere for the first time, to
/// tell by its timer whether it runs: long enough for a running game's timer to move on.
pub(super) const LOOK_AGAIN_SOON: Duration = Duration::from_secs(1);
/// How long a game whose memory cannot be read is looked for, in an emulator that runs on,
/// before the session ends as for a game closed: as long as a server is waited for, and long
/// enough to load the game again from the emulator's menu.
pub(super) const FIND_AGAIN_FOR: Duration = REJOIN_FOR;

/// Attaches as soon as the game is running, so a session can start with the emulator. None if
/// asked to stop while waiting.
pub(super) fn attach_when_running<'a>(
    process: &'a Process,
    rom: &[u8],
    stop: &AtomicBool,
    events: &mut impl FnMut(Event),
) -> io::Result<Option<N64Ram<'a, Process>>> {
    let deadline = Instant::now() + BOOT_TIMEOUT;
    let mut full_search_due = Instant::now() + FULL_SEARCH_EVERY;
    let mut waiting_said = false;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        // Said at once: an emulator that has closed reads as one whose game has not started,
        // and would be waited on until the time for that ran out.
        if process.has_exited() {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the emulator closed before its game had started",
            ));
        }
        let search = if Instant::now() >= full_search_due {
            full_search_due = Instant::now() + FULL_SEARCH_EVERY;
            Search::Everything
        } else {
            Search::InUse
        };
        match attach(process, rom, search) {
            // The game's code is not in memory, or not running, until the emulator has booted it.
            Err(error) if error.kind() == io::ErrorKind::NotFound && Instant::now() < deadline => {
                // Found where the emulator works, but paused, or behind its menu: searching
                // all its memory finds nothing more, and leaves it holding 1.5 GB for good.
                if crate::ram::found_not_running(&error) {
                    full_search_due = Instant::now() + FULL_SEARCH_EVERY;
                }
                if !waiting_said {
                    events(Event::WaitingForGame);
                    waiting_said = true;
                }
                thread::sleep(BOOT_POLL_INTERVAL);
            }
            result => return result.map(Some),
        }
    }
}

/// When a game that is not running where it was found is looked for elsewhere, and what the
/// player has been told of it.
#[derive(Debug, Default)]
pub(super) struct Lookout {
    /// When it may next be looked for; none for at once.
    next: Option<Instant>,
    /// Since when its memory could not be read where it was found, and what the system said
    /// the first time: what the player is told if it is never found again.
    unreadable: Option<(Instant, io::Error)>,
    /// Whether the player was told it is being looked for.
    told: bool,
    /// What the last look read of each copy elsewhere, for the next to tell which runs.
    timers: TimersSeen,
    /// The wait after the last look, while the game it looked for stood still where it was.
    backed_off: Option<Duration>,
}

/// How a game looked for elsewhere was left where it was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Left {
    /// Its memory cannot be read: the emulator closed it, or is loading it again.
    Unreadable,
    /// Not marked as a game of this mailbox: started again, and soon marked again, or
    /// another game in its place.
    Unmarked,
    /// Not marked, for so long that the player was told it is the wrong ROM.
    WrongRom,
    /// Marked, and not running: paused, or behind the emulator's menu.
    StandingStill,
}

impl Lookout {
    /// Whether the game's memory could be read where it was found, when last tried.
    pub(super) const fn can_read_game(&self) -> bool {
        self.unreadable.is_none()
    }

    /// How long to wait after a look made now for a game `left` as it is: see
    /// `LOOK_AGAIN_EVERY`.
    pub(super) fn wait_after_look(&mut self, left: Left) -> Duration {
        let wait = match left {
            Left::StandingStill => {
                (self.backed_off).map_or(LOOK_AGAIN_EVERY, |wait| (wait * 2).min(LOOK_AGAIN_MOST))
            }
            Left::WrongRom => LOOK_AGAIN_MOST,
            Left::Unreadable | Left::Unmarked => LOOK_AGAIN_EVERY,
        };
        self.backed_off = (left == Left::StandingStill).then_some(wait);
        wait
    }
}

/// Sees to a game that has not run where it was found: ends the session for one whose emulator
/// closed, or whose memory cannot be read for `FIND_AGAIN_FOR`, and looks for it elsewhere in
/// the emulator's memory, moving `mailbox` there when it is found running as the session's
/// `game`. `rom` is the game's, to know its code by. A game found running as another ends the
/// session: it would be shown players and objects of a game it is not.
pub(super) fn see_to_game<M: ProcessMemory>(
    memory: &M,
    (rom, game): (&[u8], u8),
    mailbox: &mut Mailbox<'_, M>,
    (session, lookout): (&mut Session, &mut Lookout),
    now: Instant,
    events: &mut impl FnMut(Event),
) -> Result<(), End> {
    // As the session's step read it this turn, if it did.
    let left = match session
        .readiness
        .take()
        .unwrap_or_else(|| mailbox.is_ready())
    {
        Err(error) => {
            if memory.has_exited() {
                return Err(End::GameClosed(error));
            }
            let (since, first) = lookout.unreadable.take().unwrap_or((now, error));
            if now.saturating_duration_since(since) >= FIND_AGAIN_FOR {
                return Err(End::GameClosed(first));
            }
            lookout.unreadable = Some((since, first));
            if !lookout.told {
                lookout.told = true;
                events(Event::LookingForGame);
            }
            Left::Unreadable
        }
        Ok(ready) => {
            lookout.unreadable = None;
            match (ready, session.said_wrong_rom) {
                (true, _) => Left::StandingStill,
                (false, false) => Left::Unmarked,
                (false, true) => Left::WrongRom,
            }
        }
    };
    // Back where it was, as after a reset, or never gone.
    if lookout.can_read_game() && !session.may_have_moved(now) {
        if lookout.told {
            events(Event::GameFound);
        }
        *lookout = Lookout::default();
        return Ok(());
    }
    if lookout.next.is_some_and(|next| now < next) {
        return Ok(());
    }
    lookout.next = Some(now + lookout.wait_after_look(left));
    // The ROM was searched for once already, so it is long enough to be searched for again.
    let left_at = mailbox.ram().base();
    let found = crate::ram::find_moved(memory, rom, left_at, &mut lookout.timers);
    let Some(base) = found.ok().flatten() else {
        // A copy seen for the first time may be the game loaded again, which the next look
        // finds by its timer: made soon, not after a wait grown while the game stood still
        // where it was, and the waits begin again from the shortest.
        if lookout.timers.saw_a_new_copy() {
            lookout.next = Some(now + LOOK_AGAIN_SOON);
            lookout.backed_off = None;
        }
        return Ok(());
    };
    match Mailbox::new(N64Ram::new(memory, base)).game() {
        Ok(found) if found == game => {}
        Ok(_) => return Err(End::OtherGame),
        // Gone again as soon as it was found: looked for again at the next look.
        Err(_) => return Ok(()),
    }
    mailbox.move_to(base);
    session.game_moved(now);
    *lookout = Lookout::default();
    events(Event::GameFound);
    Ok(())
}
