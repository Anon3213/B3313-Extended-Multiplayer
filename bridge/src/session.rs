//! One multiplayer session: attaches to a running game, joins a server, and moves players,
//! hits, objects and progress between them until the session ends. The command-line bridge and
//! the panel's Play page both run it, each showing what it reports in its own way.
//!
//! Here is the session's loop; what it is given and what it says are in `api`, finding the
//! game in the emulator's memory, at first and again, in `finding`, and joining the server
//! again in `rejoin`.

mod api;
mod finding;
mod rejoin;

pub(crate) use api::check_host_password;
pub use api::{
    End, Event, GAME_FOUND, HEADLINE_MOST, Input, LOOKING_FOR_GAME, Options, describe_wrong_rom,
};
use finding::{LOOK_ELSEWHERE_AFTER, Lookout, attach_when_running, see_to_game};
use rejoin::{Faults, Link, rejoin};

use crate::assist::Assist;
use crate::client::{Connection, JOIN_TIMEOUT, Received, player_for, slot_for};
use crate::game_menu::Personal;
use crate::interpolation::Interpolator;
use crate::keyboard::{Keyboard, SystemKeys};
use crate::mailbox::{Mailbox, RemoteSlot};
use crate::minimap_turn::Minimap;
use crate::mod_link::{ModLink, menu_lists_frame, menu_state_frame};
use crate::objects::ObjectSync;
use crate::pacing::{FRAME_INTERVAL, SEND_INTERVAL, Schedule};
use crate::people::People;
use crate::pointer::SystemPointer;
use crate::process::Process;
use crate::progress::ProgressSync;
use crate::ram::ProcessMemory;
use crate::shown::{NamesTold, PingTold, ShownPlayers, apply_snapshot, clear_all, name_order};
use crate::stars::StarWatch;
use crate::text::{self, ChatSize};
use crate::vitals::OwnVitals;
use b3313_protocol::{
    HitKind, Hurt, PlayerId, PlayerState, RemoveReason, Vitals, Whereabouts, WorldInputs,
};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

/// How often a bridge without the session's world offers its own; the load test's clients do
/// as a bridge does.
pub const WORLD_OFFER_INTERVAL: Duration = Duration::from_secs(1);
/// A game that has not published its Mario for this many send slots, half a second, has
/// stopped running its objects. It publishes once a frame, about once a slot, so a slot or
/// two without is nothing.
const STALLED_AFTER: u32 = 15;
/// A game that has not run a frame for this long is taken for stopped, and its player for
/// away. Long enough for the emulator's menu to be opened and closed, or a hitch as a level
/// loads, without the player's Mario going from the others' games and coming back.
const STOPPED_AFTER: Duration = Duration::from_secs(10);
/// A game that has not marked its mailbox for this long is not about to: it starts within a
/// few seconds, and one being started again is back sooner.
const WRONG_ROM_AFTER: Duration = Duration::from_secs(10);

/// Runs a session until it ends or `stop` is set, reporting to `events` as it goes. What the
/// player types for the chat, and the outfits they choose, come in on `input`.
///
/// # Errors
/// Fails before joining: the options cannot be played with, the emulator cannot be opened, the
/// game is not found in it in time, or the server cannot be joined, as with a wrong password.
pub fn run(
    options: &Options,
    stop: &AtomicBool,
    input: &Receiver<Input>,
    mut events: impl FnMut(Event),
) -> io::Result<End> {
    options.check()?;
    let process = Process::open(options.pid)?;
    let Some(ram) = attach_when_running(&process, &options.rom, stop, &mut events)? else {
        return Ok(End::Left);
    };
    let mut mailbox = Mailbox::new(ram);
    events(Event::Joining);
    // The version the session plays, which a game found again must be.
    let game = mailbox.game()?;
    let Some(mut connection) = join_first(options, stop, game, &mut events)? else {
        return Ok(End::Left);
    };
    let mut session = Session::new(Instant::now());
    session.game = game;
    session.mods = (options.mod_link.clone()).map(|link| ModLink::new(link, Instant::now()));
    let mut people = People::new(options);
    let (mut keyboard, mut pointer) = player_devices(options.pid, Personal::of(options));
    let mut assist = assist_for(options, &mut events);
    let mut minimap = Minimap::new(options.minimap);
    let mut faults = Faults::default();
    let mut lookout = Lookout::default();
    let end = loop {
        if stop.load(Ordering::Relaxed) {
            break End::Left;
        }
        let now = Instant::now();
        let over_chat = take_player_input(
            (keyboard.as_mut(), pointer.as_mut()),
            &mut people,
            &mut connection,
            session.play.is_playing(),
            now,
        );
        people.send(&mut connection, input, now);
        let devices = (&mut keyboard, &mut pointer);
        heed_personal(options.pid, devices, &mut people, &mut events);
        let stepped = session
            .step(
                &mailbox,
                &mut connection,
                now,
                &mut people,
                &mut events,
                over_chat,
            )
            .and_then(|removed| {
                // They have nothing to do without the game, which is looked for meanwhile.
                if removed.is_none() && lookout.can_read_game() {
                    let link = (&mailbox, &mut connection, &mut people);
                    helpers_turn(&session, (&mut assist, &mut minimap), link, &mut events)?;
                }
                Ok(removed)
            });
        let is_lost = match stepped {
            Err(error) if is_other_game(&error) => break End::OtherGame,
            // The game's memory or the network failed. With the game still there to read, it
            // was the network, as when Wi-Fi drops: the way back is to join again. With the
            // game gone from where it was, `see_to_game` sees to it.
            Err(_) if mailbox.is_ready().is_err() => false,
            // Unless it fails again as soon as it has joined again, over and over: that is
            // no network coming back. The game is still there, and is told the session is over.
            Err(error) if faults.is_one_too_many(now) => break End::NetworkFailing(error),
            Err(_) | Ok(Some(RemoveReason::Restarting)) => true,
            Ok(Some(reason)) => break End::Removed(reason),
            Ok(None) => !connection.is_server_alive(now),
        };
        if let Err(end) = see_to_game(
            &process,
            (&options.rom, game),
            &mut mailbox,
            (&mut session, &mut lookout),
            now,
            &mut events,
        ) {
            break end;
        }
        if is_lost {
            let mut link = Link {
                connection: &mut connection,
                session: &mut session,
                people: &mut people,
            };
            let game_kept = (&mut mailbox, &mut lookout);
            if let Err(end) = rejoin(options, stop, game_kept, &mut link, &mut events) {
                break end;
            }
            // A key tapped meanwhile must not open the chat now.
            if let Some(keyboard) = &mut keyboard {
                keyboard.look_afresh();
            }
            continue;
        }
        if let Some(report) = connection.report_if_due(now) {
            events(Event::Link(Box::new(report)));
        }
    };
    connection.leave();
    // A game that closed has nothing left to clear, nor has the memory where one was before
    // the emulator started another.
    if !matches!(end, End::GameClosed(_) | End::OtherGame) {
        let size = people.chat_size();
        let _ = leave_game(
            &mailbox,
            &mut session.shown,
            &end,
            people.holds_keys(),
            size,
        );
    }
    Ok(end)
}

/// Joins the server as at first, with the game the version numbered `game`, and says who the
/// player is there and which server it is. None if asked to stop before it answered.
fn join_first(
    options: &Options,
    stop: &AtomicBool,
    game: u8,
    events: &mut impl FnMut(Event),
) -> io::Result<Option<Connection>> {
    let joined = Connection::join_unless(
        (options.server, options.server_key),
        &options.password,
        options.playing(game),
        JOIN_TIMEOUT,
        &mut || !stop.load(Ordering::Relaxed),
    );
    match joined {
        Ok(connection) => {
            events(Event::Joined(connection.player()));
            events(Event::Server(connection.server_key()));
            Ok(Some(connection))
        }
        Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(None),
        Err(error) => Err(error),
    }
}

/// The player's travels and bot, with the bot API open if they let one play, and a bot's
/// pictures refused where the game's program keeps none to read.
fn assist_for(options: &Options, events: &mut impl FnMut(Event)) -> Assist {
    Assist::new(options.bot_port, &mut |notice| events(Event::Bot(notice)))
        .keeping_no_picture(crate::recomp::runs_as(options.pid))
}

/// What the session reads of the player at the PC.
type Devices = (Option<Keyboard<SystemKeys>>, Option<SystemPointer>);

/// Reads the player at the PC by their settings as they now are, if they changed any in the
/// recompiled game's menu, which whoever keeps the settings is told of.
fn heed_personal(
    pid: u32,
    (keyboard, pointer): (
        &mut Option<Keyboard<SystemKeys>>,
        &mut Option<SystemPointer>,
    ),
    people: &mut People,
    events: &mut impl FnMut(Event),
) {
    let Some((personal, before)) = people.take_personal() else {
        return;
    };
    // Opened anew only for what they read by: opening may fail, and leave the chat's key dead.
    let read_by =
        |settings: Personal| (settings.chat_key, settings.map_key, settings.chat_on_hover);
    if read_by(personal) != read_by(before) {
        (*keyboard, *pointer) = player_devices(pid, personal);
    }
    events(Event::Personal {
        now: personal,
        before,
    });
}

/// What the session reads of the player at the PC: the keyboard, for a player who types in the
/// game or has a key for the minimap, and the mouse, for one who asked for the chat to show
/// under it.
fn player_devices(pid: u32, personal: Personal) -> Devices {
    // On Linux, none without an X server to ask, as on a Wayland desktop without XWayland:
    // the panel's or the console's chat is all there is then.
    let keyboard = (personal.chat_key.is_some() || personal.map_key.is_some())
        .then(|| SystemKeys::open(pid))
        .flatten()
        .map(|keys| Keyboard::new(keys, personal.chat_key).with_map_key(personal.map_key));
    let pointer = personal
        .chat_on_hover
        .then(|| SystemPointer::open(pid))
        .flatten();
    (keyboard, pointer)
}

/// Gives the player's travels and bot, and the minimap, their turn after the session's.
fn helpers_turn<M: ProcessMemory>(
    session: &Session,
    (assist, minimap): (&mut Assist, &mut Minimap),
    (mailbox, connection, people): (&Mailbox<M>, &mut Connection, &mut People),
    events: &mut impl FnMut(Event),
) -> io::Result<()> {
    let mut notices = |notice| events(Event::Bot(notice));
    // Travel steers and warps only a game that runs: not one paused, where a warp would leave
    // the pause menu over the next level.
    let running = (&session.interpolator, session.play == Play::Running);
    assist.turn(mailbox, connection, people, running, &mut notices)?;
    let drawn = (&session.interpolator, session.play.is_playing());
    minimap.turn(mailbox, people, connection.player(), drawn)
}

/// Takes what the player does at the PC for the game: the keys typed into its chat, if the
/// keyboard is read, and whether the pointer rests on its chat, if that is looked at, which is
/// returned.
fn take_player_input(
    (keyboard, pointer): (
        Option<&mut Keyboard<SystemKeys>>,
        Option<&mut SystemPointer>,
    ),
    people: &mut People,
    connection: &mut Connection,
    playing: bool,
    now: Instant,
) -> bool {
    if people.is_menu_open() {
        // What is typed there is the menu's, and so is the mouse. A line left open is closed,
        // and a key still down as the menu closes opens nothing.
        if let Some(keyboard) = keyboard {
            keyboard.look_afresh();
        }
        people.take_keys(None, false, playing, connection, now);
        return false;
    }
    if let Some(keyboard) = keyboard {
        let keys = keyboard.poll(people.is_typing(), now);
        let keys = keyboard.has_keyboard().then_some(keys.as_slice());
        let held = keyboard.is_settling(now);
        people.take_keys(keys, held, playing, connection, now);
    }
    pointer.is_some_and(|pointer| pointer.is_over_chat(people.drawn_chat(), now))
}

/// Why a session's step stopped short: the game was started again where it was as another
/// version of B3313 than the session plays, as from the emulator's menu, and nothing of the
/// session is to be written into it.
#[derive(Debug)]
struct OtherGameStarted;

impl std::fmt::Display for OtherGameStarted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the emulator started another version of B3313 than the session plays")
    }
}

impl std::error::Error for OtherGameStarted {}

fn other_game_started() -> io::Error {
    io::Error::other(OtherGameStarted)
}

fn is_other_game(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(<dyn std::error::Error + Send + Sync>::is::<OtherGameStarted>)
}

/// Takes the session out of a game that goes on without it: other players must not stay frozen
/// there, nor its chat on the screen, nor its objects waiting on games that no longer say what
/// they do. A player who did not choose to leave is told in the game why the others are gone.
/// `keys_held` says the keys were the chat's as the session ended, and may still be down, and
/// `size` is the chat text's.
fn leave_game<M: ProcessMemory>(
    mailbox: &Mailbox<M>,
    shown: &mut ShownPlayers,
    end: &End,
    keys_held: bool,
    size: ChatSize,
) -> io::Result<()> {
    if !mailbox.is_ready()? {
        return Ok(());
    }
    clear_all(mailbox, shown)?;
    let parting = match end {
        End::Left | End::GameClosed(_) | End::OtherGame => Vec::new(),
        End::ServerSilent | End::Removed(_) | End::Refused(_) | End::NetworkFailing(_) => {
            text::rows(&format!("- {}", end.describe()), size)
        }
    };
    mailbox.end_session(&parting, keys_held, size)
}

/// Where the bridge is in the game's two hit rings. Both start from the game's counts when the
/// bridge first finds the mailbox ready, so hits from before it attached are not replayed.
#[derive(Default)]
struct HitRings {
    out_seen: Option<u32>,
    in_count: Option<u32>,
}

/// How the game was when the local player was last sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Play {
    /// With no Mario, at a menu.
    Away,
    /// With a Mario, and the chat on its screen, who has not moved on since: paused, or
    /// stopped. His last state stays published, as it does after the game goes to a menu.
    Still,
    /// With a Mario who published anew.
    Running,
}

impl Play {
    /// Whether the game has a Mario, and with him the chat on its screen.
    fn is_playing(self) -> bool {
        self != Self::Away
    }
}

/// What a session keeps from one step to the next.
struct Session {
    /// The version of B3313 the session plays, as `b3313_protocol::game` numbers them, or 0
    /// if it is not known: a game started again as another is none of the session's.
    game: u8,
    /// Whether the game was ready to be written into, as this turn's step read it, for
    /// `see_to_game` to take rather than read it again.
    readiness: Option<io::Result<bool>>,
    shown: ShownPlayers,
    interpolator: Interpolator,
    has_session_world: bool,
    /// The world the session last gave this game, which every game in it was made with. A
    /// bridge that joins again offers it, so a server that started again takes up the same.
    world: Option<Box<WorldInputs>>,
    last_offer: Option<Instant>,
    sends: Schedule,
    frames: Schedule,
    rings: HitRings,
    objects: ObjectSync,
    progress: ProgressSync,
    stars: StarWatch,
    /// How the game was when the local player was last sent.
    play: Play,
    /// The count of its Mario's publishings the game last showed, and for how many send
    /// slots it has stood still: see `is_game_running`.
    published: Option<u32>,
    slots_unpublished: u32,
    /// The game's count of frames run as last read, and since when it has been that: see
    /// `is_game_stopped`.
    frames_run: Option<(u32, Instant)>,
    /// Since when the game has not been one to write into, and whether the player has been
    /// told that it is the wrong game.
    unready_since: Option<Instant>,
    said_wrong_rom: bool,
    /// The level and area the player was last said to be in.
    place: Option<(i16, u8)>,
    /// The local Mario as the game last published him, from whom the names over the others go
    /// to the nearest, the order of them the game was last given, and the round trip.
    here: Option<PlayerState>,
    names_told: NamesTold,
    ping_told: PingTold,
    /// The local Mario's health and the deaths counted of him, which each state sent carries.
    vitals: OwnVitals,
    /// The link to a recompiled game's Lua mods, if the session started one.
    mods: Option<ModLink>,
}

/// The level and area `state` is in, if that is not where the player was last said to be,
/// which is then remembered in `said`: what `Event::Place` is made of, once for each change.
fn place_if_new(said: &mut Option<(i16, u8)>, state: &PlayerState) -> Option<(i16, u8)> {
    let Whereabouts { level, area, .. } = Whereabouts::of(state);
    let place = Some((level, area));
    (*said != place).then(|| {
        *said = place;
        (level, area)
    })
}

impl Session {
    fn new(now: Instant) -> Self {
        Self {
            game: 0,
            readiness: None,
            world: None,
            play: Play::Away,
            published: None,
            slots_unpublished: 0,
            frames_run: None,
            unready_since: None,
            said_wrong_rom: false,
            place: None,
            here: None,
            names_told: NamesTold::default(),
            ping_told: PingTold::default(),
            vitals: OwnVitals::default(),
            shown: ShownPlayers::default(),
            interpolator: Interpolator::default(),
            has_session_world: false,
            last_offer: None,
            sends: Schedule::new(now, SEND_INTERVAL),
            frames: Schedule::new(now, FRAME_INTERVAL),
            rings: HitRings::default(),
            objects: ObjectSync::default(),
            progress: ProgressSync::default(),
            stars: StarWatch::default(),
            mods: None,
        }
    }

    /// Draws the other players and their objects in the game as they are `now`, the order of
    /// the names over them, and the player's round trip.
    fn draw<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        connection: &Connection,
        people: &mut People,
        now: Instant,
    ) -> io::Result<()> {
        let me = connection.player();
        let players = self.interpolator.sample(now);
        // For the popups of a game that draws the chat: who went where.
        let others = crate::assist::named(people, me, &players);
        people.note_places(&others, self.place);
        apply_snapshot(mailbox, me, &players, &mut self.shown)?;
        let order = name_order(me, self.here.as_ref(), &players);
        self.names_told.tell(mailbox, order, now)?;
        self.ping_told.tell(mailbox, connection.round_trip())?;
        self.objects.draw(mailbox, &self.interpolator, now)
    }

    /// Takes the players' states that arrived: to draw them from, and their deaths for the
    /// popups.
    fn take_snapshots(&mut self, received: &mut Received, people: &mut People) {
        for snapshot in received.snapshots.drain(..) {
            for update in &snapshot.players {
                people.note_vitals(update.player, Vitals::of(&update.state));
            }
            self.interpolator
                .receive(snapshot.arrived, snapshot.present, &snapshot.players);
        }
    }

    /// Begins anew with a server joined again, which may know nothing of what went before:
    /// all is as at first, but for the version the session plays, who is drawn in the game,
    /// the world the session had, whether the game is in play, since when it has not been
    /// ready, so that one started again meanwhile is taken for that, whether the player was
    /// told it is the wrong game, what the player had before the session, which is what its
    /// progress is told apart from, which coins the game was told were collected before it
    /// came, and the lives its Mario had, so that a death meanwhile is counted. The link to the
    /// game's mods stays connected, and has them shared anew.
    fn start_again(&mut self, now: Instant) {
        let mut progress = std::mem::take(&mut self.progress);
        progress.start_again();
        *self = Self {
            mods: self.mods.take().map(ModLink::joined_again),
            game: self.game,
            objects: self.objects.for_server_joined_again(),
            shown: std::mem::take(&mut self.shown),
            world: self.world.take(),
            play: self.play,
            unready_since: self.unready_since,
            said_wrong_rom: self.said_wrong_rom,
            progress,
            vitals: std::mem::take(&mut self.vitals),
            ..Self::new(now)
        };
    }

    /// Fails, as `is_other_game` tells, if the game, ready, is another version of B3313 than
    /// the session plays.
    ///
    /// # Errors
    /// Fails so, or if the game's memory cannot be read.
    fn refuse_other_game<M: ProcessMemory>(&self, mailbox: &Mailbox<M>) -> io::Result<()> {
        if self.game != 0 && mailbox.game()? != self.game {
            return Err(other_game_started());
        }
        Ok(())
    }

    /// Whether the game has not run a frame for `STOPPED_AFTER`: it crashed, or its emulator
    /// is held. A paused game runs on, and is not this. Call it once per send slot while the
    /// game is ready.
    fn is_game_stopped<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        now: Instant,
    ) -> io::Result<bool> {
        let frames = mailbox.frames_run()?;
        if self.frames_run.is_none_or(|(seen, _)| seen != frames) {
            self.frames_run = Some((frames, now));
        }
        Ok(self
            .frames_run
            .is_some_and(|(_, since)| now.saturating_duration_since(since) >= STOPPED_AFTER))
    }

    /// Whether the game may have gone from where it was found: unmarked there for longer than
    /// a reset leaves it so, or its frames standing still for as long as it takes its player
    /// to be taken for away. The emulator's menu holds a game still too, and may be open for
    /// minutes, each of which would have it looked for elsewhere a dozen times.
    fn may_have_moved(&self, now: Instant) -> bool {
        let for_as_long = |since: Option<Instant>, long| {
            since.is_some_and(|since| now.saturating_duration_since(since) >= long)
        };
        for_as_long(self.unready_since, LOOK_ELSEWHERE_AFTER)
            || for_as_long(self.frames_run.map(|(_, since)| since), STOPPED_AFTER)
    }

    /// Takes in that the game runs elsewhere in the emulator's memory now, where the mailbox
    /// was moved to: started again there, as after a reset, which the next step sees to.
    fn game_moved(&mut self, now: Instant) {
        self.unready_since.get_or_insert(now);
        self.frames_run = None;
    }

    /// Whether the game has published its Mario again within the last `STALLED_AFTER` send
    /// slots, which it does in every frame in which it runs its objects, given its count of
    /// publishings now (`Mailbox::read_local_published`). Call it once per send slot.
    fn is_game_running(&mut self, published: u32) -> bool {
        if self.published == Some(published) {
            self.slots_unpublished = self.slots_unpublished.saturating_add(1);
        } else {
            self.published = Some(published);
            self.slots_unpublished = 0;
        }
        self.slots_unpublished < STALLED_AFTER
    }

    /// Takes the session's world, which the server sends again every few seconds for the
    /// whole session, into a ready game. It is written when it is news, or when the game's
    /// copy is not it, as after a save state from before the session, or from another, is
    /// loaded: the game makes its levels from that copy and nothing else puts it right. It is
    /// not written otherwise: the game reads it once for each step of making a level, with no
    /// second try, and a read that fell in the middle of a write made that step from the
    /// player's own world, unlike everyone else's.
    fn take_world<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        world: Box<WorldInputs>,
    ) -> io::Result<()> {
        let is_news = !self.has_session_world || self.world.as_ref() != Some(&world);
        if is_news || mailbox.read_session_world()? != Some(*world) {
            mailbox.write_session_world(&world)?;
        }
        self.has_session_world = true;
        self.world = Some(world);
        Ok(())
    }

    /// Until the session has a world, offers one now and then; the server keeps the world
    /// owner's, the player longest in the session. This game's own, or, joining again, the
    /// one the session had.
    fn offer_world_if_due<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        connection: &mut Connection,
        now: Instant,
    ) -> io::Result<()> {
        let offer_due = self
            .last_offer
            .is_none_or(|sent| now.saturating_duration_since(sent) >= WORLD_OFFER_INTERVAL);
        if self.has_session_world || !offer_due {
            return Ok(());
        }
        let world = match &self.world {
            Some(world) => Some(world.clone()),
            None => mailbox.read_local_world()?.map(Box::new),
        };
        if let Some(world) = world {
            connection.offer_world(&world);
            self.last_offer = Some(now);
        }
        Ok(())
    }

    /// Queues for the server the stars the game shows now (`StarWatch::look`): `published` is
    /// the state the game published its Mario in, if he runs.
    fn look_for_stars<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        connection: &mut Connection,
        published: Option<&PlayerState>,
        now: Instant,
    ) -> io::Result<()> {
        let here = published.map(|state| {
            let here = Whereabouts::of(state);
            (here.level, here.area)
        });
        let loads = mailbox.area_loads()?;
        for (sighting, star) in self.stars.look(mailbox.ram(), here, loads, now)? {
            connection.queue_star(sighting, star);
        }
        Ok(())
    }

    /// Takes in a game found ready that was not when last seen: reset, it has started again.
    /// Its rings count from nothing and nobody is shown in it, so what is kept of the game that
    /// was would be wrong for this one. Nothing if it was ready when last seen.
    ///
    /// # Errors
    /// Fails, as `is_other_game` tells, if it started again as another version, as from the
    /// emulator's menu, with the same mailbox: nothing of this session is written into it. Or
    /// fails if its memory cannot be read or written.
    fn take_ready_again<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        people: &mut People,
    ) -> io::Result<()> {
        if self.unready_since.take().is_none() {
            return Ok(());
        }
        self.refuse_other_game(mailbox)?;
        self.rings = HitRings::default();
        self.shown = ShownPlayers::default();
        self.names_told = NamesTold::default();
        self.ping_told = PingTold::default();
        self.frames_run = None;
        self.objects.game_started_again();
        self.stars = StarWatch::default();
        self.vitals.game_started_again();
        people.game_started_again();
        // The session's world again, before the game makes its first level: the server sends
        // it only now and then, and a level made from the game's own world numbers its objects
        // unlike everyone else's.
        if let Some(world) = &self.world {
            mailbox.write_session_world(world)?;
        }
        Ok(())
    }

    /// One turn of the session: sends what is due, draws the others, and takes in what arrived.
    /// `over_chat` says the mouse rests on the game's chat, which then shows. Returns why the
    /// server removed this player, if it did.
    fn step<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        connection: &mut Connection,
        now: Instant,
        people: &mut People,
        events: &mut impl FnMut(Event),
        over_chat: bool,
    ) -> io::Result<Option<RemoveReason>> {
        // Memory that cannot be read is no game's to write into either: the emulator closed
        // the game, or loaded it again elsewhere. The session goes on as with a game not
        // ready, and `see_to_game` sees to it.
        let readable = self.readiness.insert(mailbox.is_ready());
        let ready = readable.as_ref().is_ok_and(|&ready| ready);
        let can_read = readable.is_ok();
        if ready {
            self.take_ready_again(mailbox, people)?;
        } else {
            let since = *self.unready_since.get_or_insert(now);
            let is_long = now.saturating_duration_since(since) >= WRONG_ROM_AFTER;
            if can_read && !self.said_wrong_rom && is_long {
                // Without this the player is in the session, sees nobody, and is told nothing.
                self.said_wrong_rom = true;
                events(Event::WrongRom(mailbox.mailbox_version()?));
            }
        }
        if self.sends.is_due(now) {
            // Once a slot is far more often than the lease, of seconds of the game, needs.
            let published = if ready {
                mailbox.renew_lease()?;
                mailbox.read_local_published()?
            } else {
                None
            };
            self.here = published.map(|(state, _)| state);
            let playing = published.is_some();
            // A game that is paused, or has stopped for anything else, runs no objects: its
            // state is not sent, so the server has others run the ones it had, where they
            // would stand still for everyone until it went on.
            let running = published.is_some_and(|(_, count)| self.is_game_running(count));
            let state = published.map(|(state, _)| state);
            // Noted in every slot, so that how long the game has stood still is known
            // whatever it shows (`may_have_moved`).
            let stopped = ready && self.is_game_stopped(mailbox, now)?;
            self.play = match (playing, running) {
                (_, true) => Play::Running,
                (true, false) => Play::Still,
                (false, false) => Play::Away,
            };
            // Asked after the state was read: an area the state is in was loaded before it.
            let state = match state.filter(|_| running) {
                Some(state) if self.objects.state_may_go(mailbox)? => Some(state),
                _ => None,
            };
            if let Some(mut state) = state {
                if let Some((level, area)) = place_if_new(&mut self.place, &state) {
                    events(Event::Place { level, area });
                }
                let (lives, health) = crate::game::lives_and_health(mailbox.ram())?;
                self.vitals.note(lives, health).write(&mut state);
                connection.send_state(state);
            } else {
                // The player stays in the session all the same. A game that is only paused
                // has its Mario stand where he was for the others; one with no Mario to
                // show, at a menu or stopped for good, is said to be away, and they stop
                // showing him.
                self.objects.no_state_went();
                connection.keep_alive(!playing || stopped);
            }
            if ready {
                collect_hits(mailbox, connection, &mut self.rings, events)?;
            }
            connection.send_hits();
            connection.send_says();
            if ready {
                self.objects.send(mailbox, connection, now, running)?;
                self.progress.send(mailbox, connection, now)?;
                // Only while he runs: his last state stays published at the menus and while
                // paused.
                let here = published.filter(|_| running).map(|(state, _)| state);
                self.look_for_stars(mailbox, connection, here.as_ref(), now)?;
            }
            connection.send_stars();
        }
        if ready {
            self.offer_world_if_due(mailbox, connection, now)?;
        }
        connection.ping_if_due(now);
        // Only into a game that has marked its mailbox: any other uses that RAM as its own.
        // The frames are counted off either way: their next is how long `poll` waits, and one
        // left in the past would have the loop spin while the game is not ready.
        let frame_due = self.frames.is_due(now);
        if ready && frame_due {
            self.draw(mailbox, connection, people, now)?;
        }
        // Waiting in `poll` paces the loop, and times pongs as they arrive.
        let mut received = connection.poll(self.sends.next().min(self.frames.next()))?;
        // Whether or not the game is ready: the mods' link is no memory of the game's.
        if let Some(mods) = &mut self.mods {
            mods.turn(connection, std::mem::take(&mut received.mods), now);
        }
        self.take_snapshots(&mut received, people);
        if ready && let Some(world) = received.world.take() {
            self.take_world(mailbox, world)?;
        }
        people.receive(connection.player(), &mut received, events);
        // A recompiled game linked to the bridge draws the chat and the players itself, from
        // the lines whole and the roster.
        let mods = self.mods.as_mut().filter(|mods| mods.draws_chat());
        tell_game_chat(mods, people, over_chat, (connection, self.game), now);
        if ready {
            people.show(mailbox, connection.player(), now, over_chat)?;
        }
        if ready {
            deliver_hurts(
                mailbox,
                connection.player(),
                &received.hurts,
                &mut self.rings,
                events,
            )?;
            self.objects
                .receive(mailbox, &received, &self.interpolator, now)?;
            self.progress.receive(mailbox, &received)?;
        }
        Ok(received.removed)
    }
}

/// Gives the people and the linked game, `mods`, what they have of each other's for the chat:
/// the mods' commands to the people, if the game's link has them, and the lines typed for those
/// commands, and what is new of the chat, the players and the session its menu shows to the
/// game, the version of B3313 numbered `game`; and what the player did in that menu to the
/// people.
fn tell_game_chat(
    mods: Option<&mut ModLink>,
    people: &mut People,
    over_chat: bool,
    (connection, game): (&mut Connection, u8),
    now: Instant,
) {
    let me = connection.player();
    people.set_game_draws(mods.is_some());
    let commands = mods.as_deref().filter(|mods| mods.knows_commands());
    people.set_game_commands(commands.map(ModLink::commands));
    let for_mods = people.take_for_mods();
    if let Some(mods) = mods {
        for line in for_mods {
            mods.send_chat_command(&line);
        }
        let whole = mods.take_chat_owed();
        if whole {
            people.game_linked_anew();
        }
        people.take_from_menu(mods.take_from_menu(), connection);
        let mut frames = people.game_frames(whole, over_chat, me, now);
        if mods.knows_menu() {
            if whole {
                frames.push(menu_lists_frame(game));
            }
            frames.extend(people.menu_state(whole, me).map(menu_state_frame));
        }
        mods.tell_chat(&frames);
    }
}

/// Queues the hits the local player landed since the last call.
fn collect_hits<M: ProcessMemory>(
    mailbox: &Mailbox<M>,
    connection: &mut Connection,
    rings: &mut HitRings,
    events: &mut impl FnMut(Event),
) -> io::Result<()> {
    let seen = match rings.out_seen {
        Some(seen) => seen,
        None => mailbox.hits_out_count()?,
    };
    let (hits, count) = mailbox.read_hits_out(seen)?;
    rings.out_seen = Some(count);
    let me = connection.player();
    for (slot, code) in hits {
        let target = RemoteSlot::new(slot).and_then(|slot| player_for(me, slot));
        if let (Some(target), Some(kind)) = (target, HitKind::from_code(code)) {
            events(Event::Hit(target, kind));
            connection.queue_hit(target, kind);
        }
    }
    Ok(())
}

/// Gives the game the hits on the local player that the server accepted.
fn deliver_hurts<M: ProcessMemory>(
    mailbox: &Mailbox<M>,
    me: PlayerId,
    hurts: &[Hurt],
    rings: &mut HitRings,
    events: &mut impl FnMut(Event),
) -> io::Result<()> {
    if hurts.is_empty() {
        return Ok(());
    }
    let mut count = match rings.in_count {
        Some(count) => count,
        None => mailbox.hits_in_count()?,
    };
    for hurt in hurts {
        if let Some(slot) = slot_for(me, hurt.attacker) {
            events(Event::HitBy(hurt.attacker, hurt.kind));
            count = mailbox.write_hit_in(count, slot, hurt.kind.code())?;
        }
    }
    rings.in_count = Some(count);
    Ok(())
}

/// What the tests of a session and of its `People` both use.
#[cfg(test)]
pub(crate) mod testing {
    use super::Options;
    use crate::layout::len;
    use crate::mailbox::testing::raw;
    use crate::text;
    use std::io;

    pub fn options(server: std::net::SocketAddr) -> Options {
        Options {
            rom: Vec::new(),
            pid: 0,
            server,
            server_name: None,
            server_key: None,
            password: String::new(),
            name: String::new(),
            outfit: None,
            host_password: String::new(),
            chat_key: Some('t'),
            chat_seconds: 8,
            chat_lines: crate::typing::DEFAULT_CHAT_LINES,
            chat_on_hover: false,
            chat_size: crate::text::ChatSize::Normal,
            minimap: true,
            map_key: Some(crate::typing::DEFAULT_MAP_KEY),
            timer: true,
            bot_port: None,
            save: None,
            mod_link: None,
        }
    }

    /// Where the game keeps the chat a session gave it, from the mailbox's start, as
    /// `TrollEngine/Multiplayer/mailbox.h` lays it out.
    pub const CHAT_COUNT: usize = len::MAILBOX_CHAT_OFFSET;
    /// The rows shown, then the frames a line is typed for.
    pub const CHAT_SHOWN: usize = CHAT_COUNT + len::CHAT_SHOWN_OFFSET;
    pub const CHAT_ROWS: usize = CHAT_COUNT + len::CHAT_ROWS_OFFSET;
    pub const CHAT_DRAFT: usize = CHAT_COUNT + len::CHAT_DRAFT_OFFSET;

    /// The text in the game's memory at `offset`, up to its end code.
    pub fn text_at(
        process: &crate::ram::testing::FakeProcess,
        offset: usize,
    ) -> io::Result<String> {
        let field = raw(process, offset, text::ROW_BYTES)?;
        let end = field.iter().position(|&byte| byte == 0);
        let text = field.get(..end.unwrap_or(field.len())).unwrap_or_default();
        Ok(String::from_utf8_lossy(text).into_owned())
    }
}

#[cfg(test)]
mod tests;
