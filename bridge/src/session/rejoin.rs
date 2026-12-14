//! Joining the server again after it went silent, while the game plays on alone, and how often
//! failures may come before joining again is given up.

use super::api::{End, Event, Options};
use super::finding::{Lookout, see_to_game};
use super::{Session, is_other_game};
use crate::client::{Connection, JOIN_TIMEOUT, is_no_network, is_session_full, resolve_within};
use crate::mailbox::Mailbox;
use crate::people::People;
use crate::ram::ProcessMemory;
use crate::shown::clear_all;
use b3313_protocol::PlayerId;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// How long a bridge whose server has gone silent keeps trying to join it again: long enough
/// for a server to be started again, or a connection to come back, and not for ever. The
/// server keeps a lost player's seat for as long, so it is the protocol's.
pub(super) const REJOIN_FOR: Duration = b3313_protocol::REJOIN_WINDOW;
/// How long one try to join again waits for the server: as long as the first join does, so a
/// link slow enough for a join to take seconds, as over a satellite, joins again too. The
/// game is kept going while it waits (`play_alone`).
const REJOIN_ATTEMPT: Duration = JOIN_TIMEOUT;
/// The longest the game goes without its bridge between two tries to join again: a lookup of
/// the server's name, or the wait before the next try with no network to try over. Well
/// within the bridge's lease, which the game counts down meanwhile.
const REJOIN_PAUSE: Duration = Duration::from_secs(1);
/// A failure this soon after the last is one of a run, and a run longer than `MOST_FAULTS`
/// ends the session: joining again does not mend whatever fails that often.
const FAULT_WINDOW: Duration = Duration::from_secs(10);
const MOST_FAULTS: u32 = 3;
/// The game's chat says how long is left to join again in, in steps of this many seconds.
const COUNTDOWN_STEP: u64 = 10;

/// The session's failures that were taken for the network's and answered by joining again.
#[derive(Debug, Default)]
pub(super) struct Faults {
    /// How many came each within `FAULT_WINDOW` of the one before, and when the last did.
    running: u32,
    last: Option<Instant>,
}

impl Faults {
    /// Notes a failure at `now`, and says whether it is one more than joining again is
    /// tried for: the fourth in a row, each soon after the last.
    pub(super) fn is_one_too_many(&mut self, now: Instant) -> bool {
        let is_soon = self
            .last
            .is_some_and(|last| now.saturating_duration_since(last) < FAULT_WINDOW);
        self.running = if is_soon { self.running + 1 } else { 1 };
        self.last = Some(now);
        self.running > MOST_FAULTS
    }
}

/// A session's hold on its server, and what it keeps of it, for `rejoin` to make anew.
pub(super) struct Link<'a> {
    pub(super) connection: &'a mut Connection,
    pub(super) session: &'a mut Session,
    pub(super) people: &'a mut People,
}

/// Joins the server again, after it went silent or said it is being started again, for as
/// long as `REJOIN_FOR`. Meanwhile the game plays on alone: the other players fade out of it,
/// its objects run as they would without a session, and a row of chat says why.
///
/// The player may come back under another number, and the server may be a new one that knows
/// nothing of the session: so the bridge introduces its player again, and offers the world
/// the session had, which every game in it was made with.
///
/// The game is the session's, where `mailbox` was last found, and `lookout` what is kept of it
/// while it is looked for elsewhere: the emulator may load it again while the server is away.
///
/// Fails with how the session ended instead, if it did.
pub(super) fn rejoin<M: ProcessMemory>(
    options: &Options,
    stop: &AtomicBool,
    (mailbox, lookout): (&mut Mailbox<'_, M>, &mut Lookout),
    link: &mut Link<'_>,
    events: &mut impl FnMut(Event),
) -> Result<(), End> {
    events(Event::Reconnecting(REJOIN_FOR));
    events(Event::Roster(Vec::new()));
    let me = link.connection.player();
    // Only the server that was joined is joined again: what answers at its address now may
    // be another, and the session's world and progress would not be this one's.
    let server_key = link.connection.server_key();
    // And as the version the session plays: a game started again as another ends it.
    let game = link.session.game;
    let mut server = options.server;
    link.people.lose_link();
    let deadline = Instant::now() + REJOIN_FOR;
    // The session found full, to say why if the time runs out.
    let mut refused = None;
    let mut said_full = false;
    let joined = loop {
        if stop.load(Ordering::Relaxed) {
            return Err(End::Left);
        }
        let now = Instant::now();
        tend_alone(&options.rom, (mailbox, lookout), link, me, deadline, events)?;
        // To a server that is there again but still has this player down as here: so their
        // place is free, and their name and role kept for them, when they ask again. One that
        // started again ignores it.
        link.connection.leave_to_return();
        // The name may lead elsewhere by now, as when the server's router started again
        // with a new address. Following it unasked is safe because the key is checked. A
        // lookup that fails or takes too long leaves the address last known.
        if let Some(name) = &options.server_name {
            server = resolve_within(name, REJOIN_PAUSE).unwrap_or(server);
        }
        // The game goes on alone while the server is waited for, and is seen to as it is
        // between two tries.
        let mut ended = None;
        let attempt = Connection::join_unless(
            (server, Some(server_key)),
            &options.password,
            options.playing(game),
            REJOIN_ATTEMPT.min(deadline.saturating_duration_since(Instant::now())),
            &mut || {
                if stop.load(Ordering::Relaxed) {
                    return false;
                }
                let game_kept = (&mut *mailbox, &mut *lookout);
                match tend_alone(&options.rom, game_kept, link, me, deadline, events) {
                    Ok(()) => true,
                    Err(end) => {
                        ended = Some(end);
                        false
                    }
                }
            },
        );
        if let Some(end) = ended {
            return Err(end);
        }
        match attempt {
            Ok(joined) => break joined,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return Err(End::Left),
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {}
            // No network to ask over, which may come back: said at once, where a silent
            // server is waited out, so the wait between two tries is made here.
            Err(error) if is_no_network(&error) => {
                thread::sleep(REJOIN_PAUSE.saturating_sub(now.elapsed()));
            }
            // Most often the player's own place, still taken until the server hears they have
            // gone, which the next try tells it.
            Err(error) if is_session_full(&error) => {
                if !std::mem::replace(&mut said_full, true) {
                    link.people
                        .say_here("The session is full for now: trying to join again.");
                }
                refused = Some(error);
                thread::sleep(REJOIN_PAUSE.saturating_sub(now.elapsed()));
            }
            // Another server at the address, one that now wants another save played, a session
            // that now plays another game, or a server of another version or password. A
            // refusal said outside the handshake was waited on within the try for an Accept
            // that says otherwise (`REFUSAL_SETTLES`), so one that stands is the server's own:
            // trying again would only show the server a wrong password more, and it stops
            // answering an address that showed it a few.
            Err(error) => return Err(End::Refused(error)),
        }
        if Instant::now() >= deadline {
            return Err(refused.map_or(End::ServerSilent, End::Refused));
        }
    };
    let mut joined = joined;
    // The coins collected as the server went silent, which it never had.
    joined.carry_coins_from(link.connection);
    // Who the player was there, which only this bridge can show: a server that still keeps
    // their name and role gives them back. A server started again knows nobody, and the
    // player joins it as anyone does.
    joined.come_back_from(link.connection);
    *link.connection = joined;
    link.session.start_again(Instant::now());
    link.people.rejoined();
    events(Event::Joined(link.connection.player()));
    Ok(())
}

/// The seconds left until `deadline` at `now`, as the game's chat says them: rounded up to
/// the ten seconds, often enough to be believed, and not a row a second.
fn time_left(deadline: Instant, now: Instant) -> u64 {
    let left = deadline.saturating_duration_since(now).as_secs();
    left.div_ceil(COUNTDOWN_STEP) * COUNTDOWN_STEP
}

/// Keeps the game going alone while its server is joined again (`play_alone`), and sees to it
/// as the session's own loop does when it is no longer where it was (`see_to_game`): the
/// emulator may be loading it again, which may take longer than a try to join.
fn tend_alone<M: ProcessMemory>(
    rom: &[u8],
    (mailbox, lookout): (&mut Mailbox<'_, M>, &mut Lookout),
    link: &mut Link<'_>,
    me: PlayerId,
    deadline: Instant,
    events: &mut impl FnMut(Event),
) -> Result<(), End> {
    let now = Instant::now();
    match play_alone(mailbox, link, me, time_left(deadline, now), now) {
        Err(error) if is_other_game(&error) => return Err(End::OtherGame),
        // Memory that can no longer be read or written is seen to next, as an emulator that
        // closed, or a game to look for elsewhere.
        Ok(()) | Err(_) => {}
    }
    let memory = mailbox.ram().memory();
    let game = link.session.game;
    see_to_game(
        memory,
        (rom, game),
        mailbox,
        (link.session, lookout),
        now,
        events,
    )
}

/// Keeps a game going with no server: nobody else in it, every object its own to run, the
/// coins its Mario collects kept for the server, the bridge's lease kept up, and the chat's
/// rows shown, among them the one that says why and the one that says how many seconds are
/// `left` to join again in.
pub(super) fn play_alone<M: ProcessMemory>(
    mailbox: &Mailbox<M>,
    link: &mut Link<'_>,
    me: PlayerId,
    left: u64,
    now: Instant,
) -> io::Result<()> {
    let ready = mailbox.is_ready();
    if !ready.as_ref().is_ok_and(|&ready| ready) {
        // Started again, or gone from where it was: taken for a game started again once it
        // is back.
        link.session.unready_since.get_or_insert(now);
        return ready.map(|_| ());
    }
    // As the session's step takes it: until then the game would be taken for one that may
    // have moved, and looked for elsewhere in the emulator's memory.
    link.session.take_ready_again(mailbox, link.people)?;
    link.session.refuse_other_game(mailbox)?;
    // Noted as the session's step notes them, so that a game that runs on is not looked for
    // elsewhere (`Session::may_have_moved`).
    link.session.is_game_stopped(mailbox, now)?;
    link.people.tell_time_left(mailbox, left, now)?;
    clear_all(mailbox, &mut link.session.shown)?;
    mailbox.run_every_object()?;
    // The game's ring holds only its last few coins: those beyond would be lost by the time
    // the server is back (`Connection::carry_coins_from`).
    link.session
        .objects
        .collect_coins(mailbox, link.connection)?;
    mailbox.renew_lease()?;
    link.people.show(mailbox, me, now, false)
}
