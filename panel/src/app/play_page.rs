//! Joining a session as a player: the server from an invite, this PC's game, and how the
//! session goes once joined. The bridge runs on a thread of its own (`join.rs`).

use super::bots_page::BotGames;
use super::chat::{Chat, ChatBox, ChatEntry, ChatLog};
use super::messages::ToastTone;
use super::overview::{hint, label};
use super::{Page, Panel, before_dialog, dialog_answer, display_name, page_frame};
use crate::emulator::{Change, Install};
use crate::format::{self, byte_rate, clock, millis};
use crate::game_setup;
use crate::icons::{IconName, icon};
use crate::join::{Bridge, Hosting, Notice, Request, read_server};
use crate::page_layout::ArrangedPage;
use crate::preferences::{Passwords, SavedServer, server_parts};
use crate::system;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{MONO, Theme, scaled};
use crate::widgets::{
    Button, FocusRing as _, OneLine as _, Tip, Tone, card, card_header, dot, switch,
};
use b3313_bridge::assist::BotNotice;
use b3313_bridge::process::{EMULATOR, find_processes};
use b3313_bridge::session::{Event, HEADLINE_MOST};
use b3313_protocol::invite::read_invite;
use b3313_protocol::metrics::LinkReport;
use b3313_protocol::secure::{PublicKey, join_code};
use b3313_protocol::{HitKind, MAX_MESSAGE_LENGTH, Message, Outfit, PlayerId, Role, RosterEntry};
use b3313_server::hide_and_seek::seekers_outfit;
use gpui::{
    AnyElement, Context, Div, Entity, FontWeight, PathPromptOptions, SharedString, Subscription,
    Window, div, prelude::*,
};
use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
#[cfg(windows)]
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

/// How often the page looks for the emulator while not joined.
const LOOK_INTERVAL: Duration = Duration::from_secs(2);
/// Things that happened in the session, listed newest first.
const EVENTS: usize = 8;
/// What Save a report does, where its button is hovered.
const REPORT_MEANING: &str = "Saves what the panel and your session did lately to a file, to \
                              send with a problem you saw. IP addresses, server names, \
                              players' names, the chat and passwords are left out, and \
                              nothing is sent anywhere: the file is yours to pass on.";
/// Where the game comes from and what runs it, under the Game heading here and on the Overview.
pub(super) const GAME_MEANING: &str = "Built once from your own Super Mario 64 ROM and a B3313 \
                                       patch, and run in Parallel Launcher's emulator.";
/// What to do with no Parallel Launcher found, in short and in full. On Linux a game started
/// any other way cannot be read: the system lets the panel read only a game it started.
#[cfg(windows)]
const START_IT_YOURSELF: (&str, &str) = (
    "Install Parallel Launcher, or start the multiplayer ROM yourself",
    "Parallel Launcher's emulator was not found. Install Parallel Launcher and start any game \
     in it once, or start the multiplayer ROM in RetroArch yourself.",
);
#[cfg(not(windows))]
const START_IT_YOURSELF: (&str, &str) = (
    "Install Parallel Launcher, and start any game in it once",
    "Parallel Launcher's emulator was not found. Install Parallel Launcher and start any game \
     in it once; then Join starts the game for you, as it must on Linux.",
);

/// What playing the recompiled game means, said under it once it is chosen.
const RECOMP_MEANING: &str = "Join starts the recompiled game with your multiplayer ROM, \
    which must be the one it was made from. It plays with players in the emulator. A bot cannot \
    see its picture, and it cannot play a server's own save: join such a server with the \
    emulator.";

/// A file the Game card asks the player for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GameFile {
    Sm64Rom,
    B3313Patch,
    /// A multiplayer ROM the player built themself, in place of the one made here.
    OwnRom,
    /// The recompiled game, played in place of Parallel Launcher's emulator.
    Recomp,
}

/// One of the two passwords the Server card takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Secret {
    /// The session's, which lets a player in.
    Session,
    /// The host's, which makes the player who joins with it the host.
    Host,
}

impl Secret {
    /// The field's label, the id of its Show button, and what is said under it, if anything.
    const fn wording(self) -> (&'static str, &'static str, Option<&'static str>) {
        match self {
            Self::Session => ("Password", "show-play-password", None),
            Self::Host => (
                "Host password",
                "show-play-host-password",
                Some(
                    "Only if the server's owner gave you one: joining with it puts you in \
                     charge of the session, as its host. Most players leave this empty.",
                ),
            ),
        }
    }
}

/// A password's field, and whether it shows what is typed and not dots.
struct SecretField {
    input: Entity<TextInput>,
    shown: bool,
}

impl SecretField {
    /// A field holding `text`, as dots.
    fn new(text: Option<&str>, placeholder: &'static str, cx: &mut Context<Panel>) -> Self {
        let input = cx.new(|cx| {
            let mut input = TextInput::new(cx, text.unwrap_or_default(), placeholder);
            input.set_masked(true, cx);
            input
        });
        Self {
            input,
            shown: false,
        }
    }

    /// Shows what is typed, or dots again.
    fn show(&mut self, shown: bool, cx: &mut Context<Panel>) {
        self.shown = shown;
        self.input
            .update(cx, |input, cx| input.set_masked(!shown, cx));
    }
}

/// Where the session is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PlayState {
    Idle,
    WaitingForGame,
    Joining,
    Playing {
        player: PlayerId,
        since: Instant,
    },
    /// The server went silent or is starting again; the bridge is joining it again, and
    /// gives up at `until`.
    Reconnecting {
        until: Instant,
    },
    /// Ended, saying what happened in the few words the sidebar has room for, and why;
    /// `left` when the player chose to. `detail` is what the system said of it, shown on
    /// hover.
    Ended {
        headline: &'static str,
        reason: String,
        left: bool,
        detail: Option<String>,
    },
}

/// How a session stands, as the color that marks it says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Standing {
    /// In none, by choice or never having joined.
    Out,
    /// On the way in, or back in.
    Busy,
    Playing,
    /// Ended without the player's asking.
    Failed,
}

/// What a state is called wherever it is shown: its headline, in the few words the sidebar has
/// room for, and what it means, as words to go in a sentence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct StateWords {
    pub(super) headline: &'static str,
    pub(super) meaning: &'static str,
    pub(super) standing: Standing,
}

impl PlayState {
    /// Its words, for a session that plays the recompiled game if `recomp`, else the emulator.
    /// Every place that shows the state takes them from here, adding what it knows: the
    /// player's name, the server, the time.
    pub(super) const fn words(&self, recomp: bool) -> StateWords {
        let (headline, meaning, standing) = match self {
            Self::Idle => ("Not joined", "not in a session", Standing::Out),
            Self::WaitingForGame if recomp => (
                "Waiting for the game",
                "the recompiled game is starting; you join once it has",
                Standing::Busy,
            ),
            Self::WaitingForGame => (
                "Waiting for the game",
                "RetroArch is open; you join once the game has started",
                Standing::Busy,
            ),
            Self::Joining => ("Joining", "joining a session", Standing::Busy),
            Self::Reconnecting { .. } => (
                "Joining again",
                "the server went silent; joining it again",
                Standing::Busy,
            ),
            Self::Playing { .. } => ("Playing", "playing", Standing::Playing),
            Self::Ended { left: true, .. } => ("Not joined", "you left the session", Standing::Out),
            Self::Ended { .. } => ("Not joined", "the session ended", Standing::Failed),
        };
        StateWords {
            headline,
            meaning,
            standing,
        }
    }
}

/// The color that marks a session standing so.
const fn standing_color(theme: &Theme, standing: Standing) -> gpui::Hsla {
    match standing {
        Standing::Out => theme.text_faint,
        Standing::Busy => theme.warning,
        Standing::Playing => theme.success,
        Standing::Failed => theme.danger,
    }
}

/// `meaning` as a sentence of its own: begun with a capital, ended with a full stop.
fn sentence(meaning: &str) -> String {
    let mut letters = meaning.chars();
    letters.next().map_or_else(String::new, |first| {
        format!("{}{}.", first.to_uppercase(), letters.as_str())
    })
}

/// The Play page's own state.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent flags (a section open, a switch, a build under way, a look under \
              way, the session's game), not states of one thing"
)]
pub(super) struct Play {
    /// Where the server is. Its key is not shown here: it is long, tells the eye nothing,
    /// and would push the address out of the field.
    address: Entity<TextInput>,
    /// The key of the server filled in, from an invite or a recent server, and the address it
    /// came with: it stands for as long as that is the address in the field.
    key: Option<(String, PublicKey)>,
    /// The passwords to keep with the server being joined, once it is joined, if the player
    /// asked for them to be remembered: the session's, then the host's.
    kept_passwords: Option<(String, String)>,
    /// What the password fields were filled in with, from an invite or a recent server, and
    /// for which address: once another is typed, they are emptied, so that one server's
    /// passwords are never sent to another, nor kept under its name; typed back, they return.
    passwords_for: Option<Filled>,
    password: SecretField,
    /// The server's host password, which its owner gives to whoever is to be the host; most
    /// players have none. It is the field's for whatever server is joined next, so it is
    /// emptied when another server is filled in, and not sent to a server it was not for.
    host_password: SecretField,
    /// Whether the player opened "Advanced", where the host password is: see
    /// `Panel::render_advanced`.
    advanced_open: bool,
    remember_password: bool,
    /// The emulator's processes, as last looked, and when.
    emulators: Vec<u32>,
    looked: Option<Instant>,
    /// Whether a look for them is under way, off the panel's thread.
    looking: bool,
    /// The one chosen, when there are several.
    chosen: Option<u32>,
    /// Parallel Launcher's emulator, if it is installed, so Join can start the game itself.
    launcher: Option<Install>,
    /// What starting the game changes in that emulator, while the player has asked to see
    /// it: read from their settings as they asked, or why it could not be.
    changes: Option<Result<Vec<Change>, String>>,
    /// Whether the multiplayer ROM is being built from the player's files right now.
    building: bool,
    /// The bytes of the recompiled game downloaded so far, while it is being downloaded.
    #[cfg(windows)]
    downloading: Option<Arc<AtomicU64>>,
    pub(super) bridge: Option<Bridge>,
    /// Games beside the player's for bots to play in the same session (the Bots page).
    pub(super) bots: BotGames,
    pub(super) state: PlayState,
    /// Whether the session under way, or the last, plays the recompiled game: as Join chose
    /// it, whatever is chosen on the Game card since.
    pub(super) recomp: bool,
    /// The second of the session's clock that was last drawn: see `Panel::poll_play`.
    shown_second: u64,
    /// The server joined, as typed.
    server: String,
    link: Option<Box<LinkReport>>,
    /// What happened, with its time of day, newest first.
    events: VecDeque<(Duration, String)>,
    /// The name other players see.
    name: Entity<TextInput>,
    /// What the player is typing for the chat.
    say: Entity<TextInput>,
    /// The chat since joining.
    pub(super) chat: ChatLog,
    /// Everyone in the session, as the server last listed them.
    roster: Vec<RosterEntry>,
    /// Every server joined since the panel opened, as typed. What was said of one stays on
    /// screen after it is forgotten from the recent ones, and streamer mode must still know
    /// its name to hide it there.
    joined: Vec<String>,
    _subscriptions: Vec<Subscription>,
}

/// The passwords filled in for a server, and whether they were to be remembered.
#[derive(Clone)]
struct Filled {
    place: String,
    session: String,
    host: String,
    remember: bool,
    /// Whether the fields were emptied for another address, and are to be filled again if it
    /// is typed back.
    emptied: bool,
}

/// What a change of the address does to the password fields filled in for one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FieldsChange {
    Keep,
    /// Emptied, as the address leaves the one they were filled for.
    Empty,
    /// Filled again, the address being theirs again.
    Refill,
    /// Left to the player, who typed passwords of their own meanwhile.
    LetGo,
}

impl Filled {
    /// What the address now `typed` does to the fields, `any_typed` saying whether either
    /// holds something. They are emptied once, as the address leaves the one they were filled
    /// for: what the player types after that is theirs, for the server they are typing.
    fn on_address(&self, typed: &str, any_typed: bool) -> FieldsChange {
        match (self.place == typed, self.emptied) {
            (false, false) => FieldsChange::Empty,
            (true, true) if any_typed => FieldsChange::LetGo,
            (true, true) => FieldsChange::Refill,
            _ => FieldsChange::Keep,
        }
    }

    /// What `saved` fills in, if it keeps a password.
    fn from_saved(saved: &SavedServer) -> Option<Self> {
        saved.keeps_a_password().then(|| Self {
            place: server_parts(&saved.address).0.to_owned(),
            session: saved.password.clone().unwrap_or_default(),
            host: saved.host_password.clone().unwrap_or_default(),
            remember: true,
            emptied: false,
        })
    }
}

impl std::fmt::Debug for Play {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Play")
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl Play {
    /// The page as the panel opens, the last server filled in.
    pub(super) fn new(last: Option<&SavedServer>, name: &str, cx: &mut Context<Panel>) -> Self {
        let (place, key) = server_parts(last.map_or("", |server| server.address.as_str()));
        let key = key.map(|key| (place.to_owned(), key));
        let address = cx.new(|cx| TextInput::new(cx, place, "Such as 203.0.113.7:41313"));
        let password = SecretField::new(
            last.and_then(|server| server.password.as_deref()),
            "If the server has one",
            cx,
        );
        let host_password = SecretField::new(
            last.and_then(|server| server.host_password.as_deref()),
            "Most players have none",
            cx,
        );
        let name = cx.new(|cx| TextInput::new(cx, name, "Up to 16 letters; others see it"));
        let say = cx.new(|cx| TextInput::new(cx, "", "Say something, or /help"));
        // Enter in the server's and the name's fields joins, and in the chat's sends.
        let joining = [&address, &password.input, &host_password.input, &name];
        let mut subscriptions: Vec<Subscription> = joining
            .into_iter()
            .map(|input| {
                cx.subscribe(input, |this: &mut Panel, _, event, cx| {
                    if *event == InputEvent::Submitted {
                        this.join(cx);
                    }
                })
            })
            .collect();
        subscriptions.push(cx.subscribe(&say, |this: &mut Panel, _, event, cx| {
            if *event == InputEvent::Submitted {
                this.send_chat(cx);
            }
        }));
        // Whether the server's key is known is said under the field, for the address in it.
        subscriptions.push(
            cx.subscribe(&address, |this: &mut Panel, input, event, cx| {
                if *event == InputEvent::Changed {
                    let typed = input.read(cx).text().trim().to_owned();
                    this.forget_passwords_unless_for(&typed, cx);
                    cx.notify();
                }
            }),
        );
        let passwords_for = last.and_then(Filled::from_saved);
        Self {
            address,
            key,
            kept_passwords: None,
            passwords_for,
            password,
            host_password,
            advanced_open: last.is_some_and(|server| server.host_password.is_some()),
            remember_password: last.is_some_and(SavedServer::keeps_a_password),
            emulators: Vec::new(),
            looked: None,
            looking: false,
            chosen: None,
            launcher: None,
            changes: None,
            building: false,
            #[cfg(windows)]
            downloading: None,
            bridge: None,
            bots: BotGames::default(),
            state: PlayState::Idle,
            recomp: false,
            shown_second: 0,
            server: String::new(),
            link: None,
            events: VecDeque::new(),
            name,
            say,
            chat: ChatLog::default(),
            roster: Vec::new(),
            joined: Vec::new(),
            _subscriptions: subscriptions,
        }
    }

    /// The words of the session's state, for the game it plays.
    pub(super) const fn words(&self) -> StateWords {
        self.state.words(self.recomp)
    }

    /// The name and role the server listed `player` under, if it has.
    fn listed(&self, player: PlayerId) -> Option<&RosterEntry> {
        self.roster.iter().find(|entry| entry.player == player)
    }

    fn hear(&mut self, from: Option<PlayerId>, name: String, text: String) {
        crate::crash::note("chat", &crate::crash::chat_note(&text));
        let speaker = from.and_then(|from| self.listed(from));
        let role = speaker.map(|listed| listed.role);
        let at = system::local_time_of_day();
        self.chat.push(ChatEntry::new(at, from, role, name, text));
    }

    /// The emulator to join with: the chosen one, or the only one running.
    fn emulator(&self) -> Option<u32> {
        match self.emulators.as_slice() {
            [only] => Some(*only),
            _ => self.chosen.filter(|pid| self.emulators.contains(pid)),
        }
    }

    /// What `player` is called: the name the server listed them under, or their number until
    /// it has.
    pub(super) fn called(&self, player: PlayerId) -> String {
        self.listed(player).map_or_else(
            || format!("player {}", player.get()),
            |entry| entry.name.as_str().to_owned(),
        )
    }

    /// The link as last measured, in a line for a report: its round trip and what it lost.
    pub(super) fn link_in_words(&self) -> Option<String> {
        let link = self.link.as_ref()?;
        let round_trip = link
            .round_trips
            .mean()
            .map_or_else(|| "not measured".to_owned(), millis);
        Some(format!(
            "round trip {round_trip}, {:.1}% lost",
            link.losses.rate() * 100.0
        ))
    }

    /// Whether a session is under way, joined or still joining.
    pub(super) const fn in_session(&self) -> bool {
        self.bridge.is_some()
    }

    /// The server joined, or last joined, as typed.
    pub(super) fn server(&self) -> &str {
        &self.server
    }

    /// Where that server is, without its key: what to show of it.
    fn place(&self) -> &str {
        server_parts(&self.server).0
    }

    /// Every server joined since the panel opened, as typed.
    pub(super) fn servers_joined(&self) -> impl Iterator<Item = &str> {
        self.joined.iter().map(String::as_str)
    }

    /// The field that holds an address, for streamer mode to hide.
    pub(super) fn address_input(&self) -> &Entity<TextInput> {
        &self.address
    }

    /// Shows the passwords as dots again, as streamer mode keeps them.
    pub(super) fn hide_password(&mut self, cx: &mut Context<Panel>) {
        for secret in [Secret::Session, Secret::Host] {
            self.secret_mut(secret).show(false, cx);
        }
    }

    /// The field `secret` is typed in.
    const fn secret(&self, secret: Secret) -> &SecretField {
        match secret {
            Secret::Session => &self.password,
            Secret::Host => &self.host_password,
        }
    }

    const fn secret_mut(&mut self, secret: Secret) -> &mut SecretField {
        match secret {
            Secret::Session => &mut self.password,
            Secret::Host => &mut self.host_password,
        }
    }

    fn note(&mut self, text: String) {
        crate::crash::note("play", &text);
        self.show_event(text);
    }

    /// Notes a hit between this player and `other`: by their name on the page, and by their
    /// number in a crash report, which leaves players' names out.
    fn note_hit(&mut self, other: PlayerId, kind: HitKind, by_them: bool) {
        let [shown, reported] = [self.called(other), format!("player {}", other.get())]
            .map(|who| hit_text(&who, kind, by_them));
        crate::crash::note("play", &reported);
        self.show_event(shown);
    }

    fn show_event(&mut self, text: String) {
        self.events.push_front((system::local_time_of_day(), text));
        self.events.truncate(EVENTS);
    }
}

impl Panel {
    /// Takes in what the session reported, and looks for the emulator now and then while not
    /// joined. Whether anything changed, to draw again.
    pub(super) fn poll_play(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        let notices = self.play.bridge.as_ref().map_or_default(Bridge::drain);
        for notice in notices {
            changed = true;
            self.play_notice(notice);
        }
        changed |= self.play.bots.poll();
        let due = self
            .play
            .looked
            .is_none_or(|looked| looked.elapsed() >= LOOK_INTERVAL);
        // Only for the pages that show it: the look lists every process on the PC.
        let shows_emulator = matches!(self.page, Page::Play | Page::Overview);
        if self.play.bridge.is_none() && due && shows_emulator && !self.play.looking {
            self.look_for_emulator(cx);
        }
        // The time played counts up, and the time left to join again in counts down, on the
        // page and in the sidebar: drawn again as the second turns, and not at every look.
        let second = match self.play.state {
            PlayState::Playing { since, .. } => since.elapsed().as_secs(),
            PlayState::Reconnecting { until } => {
                until.saturating_duration_since(Instant::now()).as_secs()
            }
            _ => 0,
        };
        changed |= std::mem::replace(&mut self.play.shown_second, second) != second;
        changed
    }

    /// Looks for the emulator's processes and Parallel Launcher off the panel's thread, as
    /// listing every process on the PC and reading the launcher's files take a while, and
    /// shows what was found once the look is done. One look at a time.
    fn look_for_emulator(&mut self, cx: &mut Context<Self>) {
        self.play.looked = Some(Instant::now());
        self.play.looking = true;
        let look = cx.background_executor().spawn(async {
            (
                find_processes(EMULATOR).unwrap_or_default(),
                Install::find(),
            )
        });
        cx.spawn(async move |this, cx| {
            let (found, launcher) = look.await;
            let _ = this.update(cx, |this, cx| {
                this.play.looking = false;
                if found != this.play.emulators || launcher != this.play.launcher {
                    this.play.emulators = found;
                    this.play.launcher = launcher;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Takes in the key of the server joined, for the bot games and for the next join.
    fn note_server_key(&mut self, key: &PublicKey) {
        self.play.bots.server_key(key);
        // Joined by its address alone: kept with the key it has, so that the next join there
        // is to this server or to none.
        let joined = self.play.server.clone();
        if let Some(kept) = self.preferences.learn_server_key(&joined, key) {
            self.save_preferences();
            self.play.joined.push(kept.clone());
            self.play.server = kept;
            self.play.note(
                "Remembered this server's key: at this address, only this server is joined \
                 from now on"
                    .to_owned(),
            );
        }
    }

    fn play_notice(&mut self, notice: Notice) {
        // What a session reports after it was asked to leave, and before it has, is no
        // longer the player's: it would show them joined again, and then its end as a fault.
        let leaving = matches!(self.play.state, PlayState::Ended { left: true, .. });
        if leaving && matches!(notice, Notice::Event(_)) {
            return;
        }
        match notice {
            Notice::SaveNotCopied => self.play.note(
                "No save of this game was found to copy aside. A game not yet played has \
                 none; one you started yourself may keep its save elsewhere"
                    .to_owned(),
            ),
            Notice::ServerSave => self.play.note(crate::join::SERVER_SAVE.to_owned()),
            Notice::Event(Event::WaitingForGame) => self.play.state = PlayState::WaitingForGame,
            Notice::Event(Event::Joining) => self.play.state = PlayState::Joining,
            Notice::Event(Event::Reconnecting(limit)) => {
                self.play.state = PlayState::Reconnecting {
                    until: Instant::now() + limit,
                };
                self.play.link = None;
                // Who was there is not who will be: the server may be a new one, and this
                // player's number another, which an old list would name someone else by.
                self.play.roster.clear();
                self.play
                    .note("Lost the server; joining it again".to_owned());
                // Worth looking up for, from the game or another page.
                self.alert_due = true;
            }
            Notice::GameStarted(_) => self.note_game_started(),
            Notice::Event(Event::Joined(player)) => self.note_joined(player),
            Notice::Event(Event::Server(key)) => self.note_server_key(&key),
            Notice::Event(Event::WrongRom(found)) => {
                let text = b3313_bridge::session::describe_wrong_rom(found);
                self.play.note(text.clone());
                self.report_problem(text);
            }
            Notice::Event(Event::LookingForGame) => self
                .play
                .note(b3313_bridge::session::LOOKING_FOR_GAME.to_owned()),
            Notice::Event(Event::GameFound) => {
                self.play.note(b3313_bridge::session::GAME_FOUND.to_owned());
            }
            // Kept for a report alone: the game shows the player where they are.
            Notice::Event(Event::Place { level, area }) => {
                crate::crash::note("play", &format!("In level {level}, area {area}"));
            }
            Notice::Event(Event::Hit(target, kind)) => self.play.note_hit(target, kind, false),
            Notice::Event(Event::HitBy(attacker, kind)) => {
                self.play.note_hit(attacker, kind, true);
            }
            Notice::Event(Event::Link(report)) => self.play.link = Some(report),
            Notice::Event(Event::Roster(roster)) => {
                self.play.roster = roster;
                // An outfit the player chose by /color in the game is brought to the next
                // session, as one chosen here is.
                let chosen = match self.play.state {
                    PlayState::Playing { player, .. } => {
                        self.play.listed(player).and_then(|entry| {
                            outfit_chosen_in_game(
                                self.preferences.player_outfit,
                                entry.outfit,
                                player,
                            )
                        })
                    }
                    _ => None,
                };
                if let Some(chosen) = chosen {
                    self.preferences.player_outfit = Some(chosen);
                    self.save_preferences();
                }
            }
            Notice::Event(Event::Said { from, name, text }) => self.play.hear(from, name, text),
            Notice::Event(Event::Bot(notice)) => {
                let text = notice.describe().trim_end_matches('.').to_owned();
                if matches!(notice, BotNotice::Unavailable(_)) {
                    self.report_problem(text.clone());
                }
                self.play.note(text);
            }
            // The chat says who changed them; the Bots page starts no bot game while bots are
            // turned off.
            Notice::Event(Event::Rules(rules)) => self.play.bots.session_rules(rules),
            Notice::Ended {
                headline,
                reason,
                detail,
            } => {
                let left = matches!(self.play.state, PlayState::Ended { left: true, .. });
                // The thread has finished; this only collects it.
                drop(self.play.bridge.take());
                // Bot games were started for this session, and go with it.
                self.play.bots.end_session();
                self.play.link = None;
                self.play.roster.clear();
                self.play.note(reason.clone());
                if !left {
                    self.alert_due = true;
                    self.show_toast(ToastTone::Error, reason.clone());
                }
                if let Some(detail) = &detail {
                    crate::crash::note("play", detail);
                }
                self.play.state = PlayState::Ended {
                    headline,
                    reason,
                    left,
                    detail,
                };
            }
        }
    }

    /// Puts on the record that the session started the game, and with how many changes to
    /// the emulator's settings, as they are the player's; the Game panel lists them.
    fn note_game_started(&mut self) {
        let text = match self.emulator_changes() {
            _ if self.play.recomp => "Started the recompiled game".to_owned(),
            Some(Ok(changes)) => format!(
                "Started the game with {} changes to the emulator's settings, for this run only",
                changes.len()
            ),
            _ => "Started the game".to_owned(),
        };
        self.play.note(text);
    }

    /// Takes in that the session is joined, as `player`, and remembers its server: now and
    /// not when Join was pressed, as only a server that was joined is one to fill in again,
    /// and not a mistyped or a dead address. Joined again after the server went silent, it
    /// is not remembered again: the player may have forgotten it meanwhile.
    fn note_joined(&mut self, player: PlayerId) {
        let rejoined = matches!(self.play.state, PlayState::Reconnecting { .. });
        self.play.state = PlayState::Playing {
            player,
            since: Instant::now(),
        };
        if !rejoined {
            let server = self.play.server.clone();
            let passwords = self
                .play
                .kept_passwords
                .as_ref()
                .map(|(session, host)| Passwords { session, host });
            self.preferences.remember_server(&server, passwords);
            self.save_preferences();
        }
        let (place, _) = server_parts(&self.play.server);
        let text = format!("Joined {place} as player {}", player.get());
        self.play.note(text);
    }

    /// Why Join cannot go ahead yet, if it cannot.
    fn join_blocker(&self, cx: &Context<Self>) -> Option<&'static str> {
        if self.play.bridge.is_some() {
            let leaving = matches!(self.play.state, PlayState::Ended { left: true, .. });
            Some(if leaving {
                "Still leaving the last session"
            } else {
                "Already joined"
            })
        } else if self.play.building {
            Some("The game is still being built")
        } else if self.preferences.rom.is_none() {
            Some("Set up the game first: choose your Super Mario 64 ROM and a B3313 patch")
        } else if let Some(blocker) = emulator_blocker(
            self.preferences.recomp.is_some(),
            &self.play.emulators,
            self.play.emulator(),
            self.play.launcher.is_some(),
        ) {
            Some(blocker)
        } else if self.play.address.read(cx).text().trim().is_empty() {
            Some("Paste an invite, or type the server's address")
        } else {
            None
        }
    }

    /// Joins the server in the fields with the chosen ROM and emulator. The server is
    /// remembered once it is joined.
    fn join(&mut self, cx: &mut Context<Self>) {
        if let Some(blocker) = self.join_blocker(cx) {
            self.show_toast(ToastTone::Error, blocker.to_owned());
            cx.notify();
            return;
        }
        let Some(rom) = self.preferences.rom.clone() else {
            return;
        };
        // Said here, where the player is looking, and before a session is begun for it.
        let server = self.server_to_join(cx);
        if let Err(message) = read_server(&server) {
            self.show_toast(ToastTone::Error, message);
            cx.notify();
            return;
        }
        // With no emulator running, the session starts the game itself, and says so then. A
        // player who chose the recompiled game plays that, whatever RetroArch is running.
        let recomp = self.preferences.recomp.clone();
        let pid = self.play.emulator().filter(|_| recomp.is_none());
        let sources = self
            .preferences
            .sm64_rom
            .clone()
            .zip(self.preferences.b3313_patch.clone());
        let typed = |secret| self.play.secret(secret).input.read(cx).text().to_owned();
        let (password, host_password) = (typed(Secret::Session), typed(Secret::Host));
        self.play.kept_passwords = self
            .play
            .remember_password
            .then(|| (password.clone(), host_password.clone()));
        // Known to streamer mode from now, though it is not yet among the recent ones.
        if !self.play.joined.contains(&server) {
            self.play.joined.push(server.clone());
        }
        let name = self.play.name.read(cx).text().trim().to_owned();
        self.preferences.player_name.clone_from(&name);
        self.save_preferences();
        let starts_recomp = recomp.is_some();
        let request = Request {
            rom,
            sources,
            pid,
            recomp,
            outfit: self.preferences.player_outfit,
            chat_key: self.preferences.chat_key,
            chat_seconds: self.preferences.chat_seconds,
            chat_lines: self.preferences.chat_lines,
            chat_on_hover: self.preferences.chat_on_hover,
            chat_size: self.preferences.chat_size,
            minimap: self.preferences.minimap,
            map_key: self.preferences.map_key,
            health: self.preferences.health,
            timer: self.preferences.timer,
            bot_port: self.preferences.bot_port,
            server: server.clone(),
            password,
            host_password,
            name,
            hosting: self.hosting(),
            bot_of: None,
        };
        // Kept for bot games only once the session is under way: one that did not start has
        // none for them to join.
        let joined_with = request.clone();
        match Bridge::start(request) {
            Ok(bridge) => {
                self.play.bots.joining(joined_with);
                self.play.bridge = Some(bridge);
                self.play.server = server;
                self.play.recomp = starts_recomp;
                self.play.state = PlayState::Joining;
                self.play.chat.clear();
                // The fields stay editable: they apply to the next Join, and this session
                // keeps the server it joined.
                self.play.link = None;
            }
            Err(message) => self.report_problem(message),
        }
        cx.notify();
    }

    /// The server this panel runs, as a session joining it needs to know it, while it runs.
    pub(super) fn hosting(&self) -> Option<Hosting> {
        self.running.as_ref().map(|running| Hosting {
            address: running.server.address(),
            key: running.server.key(),
            host_password: running.server.host_password().to_owned(),
        })
    }

    /// Sends what is typed in the chat's field, if the session is joined, and empties the field.
    /// The line shows once the server sends it back, as everyone else's do. A line the chat
    /// would cut or drop is left in the field, saying why, as the server owner's chat does.
    fn send_chat(&mut self, cx: &mut Context<Self>) {
        let typed = self.play.say.read(cx).text().trim().to_owned();
        if typed.is_empty() || self.play.bridge.is_none() {
            return;
        }
        if let Some(why) = chat_refusal(&typed) {
            self.show_toast(ToastTone::Error, why);
            cx.notify();
            return;
        }
        let Some(bridge) = &self.play.bridge else {
            return;
        };
        bridge.say(typed);
        self.play.say.update(cx, |input, cx| input.set_text("", cx));
        cx.notify();
    }

    /// Leaves the session; the bridge reports the end, as any other.
    fn leave_session(&mut self, cx: &mut Context<Self>) {
        if let Some(bridge) = &self.play.bridge {
            // Asked, and not waited for here: a session still being joined may be building
            // the game or looking the server's name up, and the window would stand still
            // until it had. Its end comes as any other's, and is taken then.
            bridge.ask_to_leave();
            self.play.bots.end_session();
            self.play.state = PlayState::Ended {
                headline: "",
                reason: String::new(),
                left: true,
                detail: None,
            };
        }
        cx.notify();
    }

    /// Fills the fields from an invite on the clipboard.
    fn paste_invite(&mut self, cx: &mut Context<Self>) {
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default();
        let Some(invite) = read_invite(&text) else {
            self.show_toast(
                ToastTone::Error,
                "The clipboard holds no invite or server address".to_owned(),
            );
            cx.notify();
            return;
        };
        let password = invite.password.unwrap_or_default();
        self.fill_server(&invite.address, cx);
        // An invite carries no host password, and one typed for another server is not this
        // server's to be sent.
        self.fill_passwords(&password, "", cx);
        self.play.passwords_for = (!password.is_empty()).then(|| Filled {
            place: server_parts(&invite.address).0.to_owned(),
            session: password.clone(),
            host: String::new(),
            remember: self.play.remember_password,
            emptied: false,
        });
        let message = match (self.play.key.is_some(), password.is_empty()) {
            (true, true) => "Invite pasted, with the server's key",
            (true, false) => "Invite pasted, with the server's key and its password",
            (false, true) => "Invite pasted",
            (false, false) => "Invite pasted, with its password",
        };
        self.show_toast(ToastTone::Success, message.to_owned());
        cx.notify();
    }

    /// Fills the address field with where `server` is, and keeps its key, if it is written
    /// with one, beside the field and out of it.
    fn fill_server(&mut self, server: &str, cx: &mut Context<Self>) {
        let (place, key) = server_parts(server);
        self.play.key = key.map(|key| (place.to_owned(), key));
        self.play
            .address
            .update(cx, |input, cx| input.set_text(place, cx));
    }

    /// The server Join joins as the fields stand: the address in the field, and its key
    /// where that is known, so that it is that server which is joined and not whatever
    /// answers there now. The key is the one filled in with this address, from an invite
    /// or a recent server, or else the one kept from having joined there before; an invite's
    /// comes first, as it is how a server that was set up anew is joined again.
    fn server_to_join(&self, cx: &Context<Self>) -> String {
        let typed = self.play.address.read(cx).text().trim().to_owned();
        match &self.play.key {
            Some((place, key)) if *place == typed => join_code(&typed, key),
            _ => {
                let kept = self.preferences.server_with_its_key(&typed);
                kept.map(str::to_owned).unwrap_or(typed)
            }
        }
    }

    /// Puts the session's password and the host's in their fields, in place of what they held.
    fn fill_passwords(&self, session: &str, host: &str, cx: &mut Context<Self>) {
        for (secret, text) in [(Secret::Session, session), (Secret::Host, host)] {
            let input = &self.play.secret(secret).input;
            input.update(cx, |input, cx| input.set_text(text, cx));
        }
    }

    /// Forgets the passwords kept for the server in the field and the one joined, at once and
    /// not at the next join, which may never come, nor when joining again saves them anew.
    fn forget_kept_passwords(&mut self, cx: &Context<Self>) {
        self.play.kept_passwords = None;
        let typed = self.play.address.read(cx).text().trim().to_owned();
        self.preferences.forget_passwords(&typed);
        // The server of the session the player is in, not one joined before it.
        if self.play.bridge.is_some() {
            let joined = self.play.server.clone();
            self.preferences.forget_passwords(&joined);
        }
        self.save_preferences();
    }

    /// Empties the password fields if they were filled in for another server than `typed`, and
    /// fills them again when it is that server's address again, unless the player has typed
    /// passwords of their own meanwhile.
    fn forget_passwords_unless_for(&mut self, typed: &str, cx: &mut Context<Self>) {
        let Some(filled) = self.play.passwords_for.clone() else {
            return;
        };
        let typed_in =
            |this: &Self, secret| !this.play.secret(secret).input.read(cx).text().is_empty();
        let any_typed = typed_in(self, Secret::Session) || typed_in(self, Secret::Host);
        match filled.on_address(typed, any_typed) {
            FieldsChange::Keep => {}
            FieldsChange::Empty => {
                self.fill_passwords("", "", cx);
                self.play.remember_password = false;
                if let Some(kept) = &mut self.play.passwords_for {
                    kept.emptied = true;
                }
            }
            FieldsChange::Refill => {
                self.fill_passwords(&filled.session, &filled.host, cx);
                self.play.remember_password = filled.remember;
                if let Some(kept) = &mut self.play.passwords_for {
                    kept.emptied = false;
                }
            }
            FieldsChange::LetGo => self.play.passwords_for = None,
        }
    }

    /// Fills the fields from a recent server.
    fn use_saved_server(&mut self, saved: &SavedServer, cx: &mut Context<Self>) {
        self.fill_server(&saved.address, cx);
        self.fill_passwords(
            saved.password.as_deref().unwrap_or_default(),
            saved.host_password.as_deref().unwrap_or_default(),
            cx,
        );
        self.play.passwords_for = Filled::from_saved(saved);
        self.play.remember_password = saved.keeps_a_password();
        // Left open once the field is emptied by hand, so it does not fold under the cursor.
        self.play.advanced_open |= saved.host_password.is_some();
        cx.notify();
    }

    /// Asks for one of the game's files and keeps the answer. Once the Super Mario 64 ROM and
    /// the B3313 patch are both known, the multiplayer ROM is built from them.
    fn choose_game_file(file: GameFile, window: &mut Window, cx: &mut Context<Self>) {
        before_dialog(window);
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Some(paths) = dialog_answer(chosen.await, &this, cx)
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| {
                    match file {
                        GameFile::Sm64Rom => this.preferences.sm64_rom = Some(path),
                        GameFile::B3313Patch => this.preferences.b3313_patch = Some(path),
                        GameFile::OwnRom => this.preferences.rom = Some(path),
                        GameFile::Recomp => this.preferences.recomp = Some(path),
                    }
                    this.save_preferences();
                    if matches!(file, GameFile::Sm64Rom | GameFile::B3313Patch) {
                        this.build_game(cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Builds the multiplayer ROM from the two files, if both are chosen, off the panel's own
    /// thread: it reads and checks some hundred megabytes.
    fn build_game(&mut self, cx: &mut Context<Self>) {
        let (Some(sm64), Some(patch)) = (
            self.preferences.sm64_rom.clone(),
            self.preferences.b3313_patch.clone(),
        ) else {
            return;
        };
        if self.play.building {
            return;
        }
        self.play.building = true;
        let built_from = (Some(sm64.clone()), Some(patch.clone()));
        // A multiplayer ROM the player chooses meanwhile is theirs, and stays.
        let rom_before = self.preferences.rom.clone();
        let built = cx
            .background_executor()
            .spawn(async move { game_setup::set_up(&sm64, &patch) });
        cx.spawn(async move |this, cx| {
            let built = built.await;
            let _ = this.update(cx, |this, cx| {
                this.play.building = false;
                // Another file was chosen while this was built: the game shown as ready
                // must be the one of the files shown, so it is built from those now.
                let chosen = (
                    this.preferences.sm64_rom.clone(),
                    this.preferences.b3313_patch.clone(),
                );
                if chosen != built_from {
                    this.build_game(cx);
                    return;
                }
                match built {
                    Ok(_) if this.preferences.rom != rom_before => {}
                    Ok(built) => {
                        this.preferences.rom = Some(built.rom);
                        this.save_preferences();
                        // Which version it is decides who the player can share a session with.
                        let ready = format!("The game is ready: B3313 {}", built.game.name);
                        this.show_toast(ToastTone::Success, ready);
                    }
                    Err(message) => this.report_problem(message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Downloads the recompiled game this panel pins, off the panel's own thread, and chooses
    /// it once it is checked and unpacked; one already unpacked is chosen at once.
    #[cfg(windows)]
    fn download_recomp(&mut self, cx: &mut Context<Self>) {
        use b3313_bridge::recomp_download::RELEASE;
        if self.play.downloading.is_some() {
            return;
        }
        let Some(folder) = b3313_bridge::files::folder() else {
            self.report_problem("There is no folder to keep the recompiled game in.".to_owned());
            return;
        };
        let progress = Arc::new(AtomicU64::new(0));
        self.play.downloading = Some(Arc::clone(&progress));
        // A program the player chooses meanwhile is theirs, and stays.
        let chosen_before = self.preferences.recomp.clone();
        let fetched = Arc::clone(&progress);
        let installed = cx
            .background_executor()
            .spawn(async move { RELEASE.install(&folder, &fetched) });
        // The bytes shown go on changing while the download runs.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let going = this.update(cx, |this, cx| {
                    cx.notify();
                    this.play.downloading.is_some()
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let installed = installed.await;
            let _ = this.update(cx, |this, cx| {
                this.play.downloading = None;
                match installed {
                    Ok(program) if this.preferences.recomp == chosen_before => {
                        this.preferences.recomp = Some(program);
                        this.save_preferences();
                        let ready = format!("B3313 Recompiled {} is ready", RELEASE.version);
                        this.show_toast(ToastTone::Success, ready);
                    }
                    Ok(program) => {
                        let ready = format!(
                            "B3313 Recompiled {} is downloaded, as {}; the program you \
                             chose meanwhile stays chosen",
                            RELEASE.version,
                            display_name(&program)
                        );
                        this.show_toast(ToastTone::Success, ready);
                    }
                    Err(message) => this.report_problem(message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The button that downloads the recompiled game, or how far its download is.
    #[cfg(windows)]
    fn recomp_download_button(&self, cx: &mut Context<Self>) -> AnyElement {
        use b3313_bridge::recomp_download::RELEASE;
        // By kilobytes, which a u32 holds for any download.
        let megabytes =
            |bytes: u64| f64::from(u32::try_from(bytes / 1024).unwrap_or(u32::MAX)) / 1024.0;
        if let Some(progress) = &self.play.downloading {
            let got = progress.load(Ordering::Relaxed);
            let text = format!(
                "Downloading… {:.1} of {:.1} MB",
                megabytes(got),
                megabytes(RELEASE.size)
            );
            return div().one_line().child(text).into_any_element();
        }
        Button::new("recomp-download", "Download")
            .small()
            .tooltip(format!(
                "Downloads B3313 Recompiled {} ({:.0} MB) from its GitHub releases, checks it \
                 and plays it in place of the emulator. It plays the A2AE version alone.",
                RELEASE.version,
                megabytes(RELEASE.size)
            ))
            .on_click(cx.listener(|this, _, _, cx| {
                this.download_recomp(cx);
                cx.notify();
            }))
            .into_any_element()
    }

    pub(super) fn render_play(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.global::<Theme>();
        let actions = vec![
            self.arrange_button(ArrangedPage::Play, cx),
            self.play_button(false, cx),
        ];
        let words = self.play.words();
        let subtitle = match (&self.play.state, words.standing) {
            (PlayState::Playing { since, .. }, _) => {
                format!("Playing for {}", clock(since.elapsed()))
            }
            (_, Standing::Busy) => words.headline.to_owned(),
            (_, Standing::Out | Standing::Playing | Standing::Failed) => {
                "Join a session with this PC's game".to_owned()
            }
        };
        let panels = vec![
            ("status", Some(self.render_play_status(&theme, cx))),
            ("chat", self.render_chat_card(&theme, cx)),
            ("server", Some(self.render_server_card(&theme, cx))),
            ("game", Some(self.render_game_card(&theme, cx))),
        ];
        let body = self.arranged(&theme, ArrangedPage::Play, panels, cx);
        page_frame(&theme, "Play", subtitle, actions, (body, &self.page_scroll))
    }

    /// Join, or Leave while joined; `small` beside a panel's heading on the Overview.
    pub(super) fn play_button(&self, small: bool, cx: &mut Context<Self>) -> AnyElement {
        let button = if self.play.bridge.is_some() {
            // Asked to leave already, and not gone yet.
            let leaving = matches!(self.play.state, PlayState::Ended { left: true, .. });
            Button::new("leave-session", if leaving { "Leaving" } else { "Leave" })
                .icon(IconName::Square)
                .tone(Tone::Danger)
                .enabled(!leaving)
                .tooltip(if leaving {
                    "Leaving the session, once what it was doing is done"
                } else {
                    "Leaves the session; the game goes on alone"
                })
                .on_click(cx.listener(|this, _, _, cx| this.leave_session(cx)))
        } else {
            let blocker = self.join_blocker(cx);
            Button::new("join-session", "Join")
                .icon(IconName::Play)
                .tone(Tone::Primary)
                .enabled(blocker.is_none())
                .tooltip(blocker.map_or_else(
                    || "Joins the server with this PC's game (Enter in the fields)".to_owned(),
                    str::to_owned,
                ))
                .on_click(cx.listener(|this, _, _, cx| this.join(cx)))
        };
        if small { button.small() } else { button }.into_any_element()
    }

    /// How the session goes: its state, its link, and what happened lately.
    fn render_play_status(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        card(theme)
            .p_5()
            .gap_4()
            .child(self.play_state(theme, cx))
            .children(self.render_link(theme))
            .children(self.render_play_events(theme))
            .child(
                div().flex().child(
                    Button::new("save-session-report", "Save a report")
                        .icon(IconName::FileText)
                        .tone(Tone::Quiet)
                        .small()
                        .tooltip(REPORT_MEANING)
                        .on_click(cx.listener(|this, _, _, cx| this.save_session_report(cx))),
                ),
            )
            .into_any_element()
    }

    /// Where the session is, in a heading and a line under it. When the game closed, hovering
    /// the line shows what the system said of it.
    pub(super) fn play_state(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let more = match &self.play.state {
            PlayState::Ended {
                left: false,
                detail: Some(detail),
                ..
            } => Some(self.shown_text(detail)),
            _ => None,
        };
        let words = self.play.words();
        let headline = words.headline.to_owned();
        let blocker = self.join_blocker(cx);
        let (title, detail) = match &self.play.state {
            PlayState::Idle => match blocker {
                Some(blocker) => (headline, blocker.to_owned()),
                None => (
                    "Ready to join".to_owned(),
                    "Select Join, or press Enter in a field.".to_owned(),
                ),
            },
            PlayState::WaitingForGame | PlayState::Ended { left: true, .. } => {
                (headline, sentence(words.meaning))
            }
            PlayState::Joining => (
                headline,
                format!("Reaching {}…", self.shown_text(self.play.place())),
            ),
            PlayState::Reconnecting { until } => (
                headline,
                format!(
                    "{} went silent. Your game plays on alone; trying for {} more.",
                    self.shown_text(self.play.place()),
                    time_left(*until)
                ),
            ),
            PlayState::Playing { player, since } => (
                format!("Playing as {}", self.shown_text(&self.play.called(*player))),
                format!(
                    "On {} for {}",
                    self.shown_text(self.play.place()),
                    clock(since.elapsed())
                ),
            ),
            PlayState::Ended { reason, .. } => (headline, self.shown_text(reason)),
        };
        let color = if self.play.state == PlayState::Idle && blocker.is_none() {
            theme.accent
        } else {
            standing_color(theme, words.standing)
        };
        let line = div()
            .id("play-state-detail")
            .text_size(scaled(13.))
            .text_color(theme.text_muted)
            .child(detail);
        let line = match more {
            Some(more) => line.tip(more, cx),
            None => line,
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div().flex().items_center().gap_2().child(dot(color)).child(
                    div()
                        .text_size(scaled(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                ),
            )
            .child(line)
    }

    /// The link's last report, in a row: round trip, loss, and traffic each way.
    pub(super) fn render_link(&self, theme: &Theme) -> Option<AnyElement> {
        let link = self.play.link.as_ref()?;
        let (sent, received) = link.byte_rates();
        let round_trip = link
            .round_trips
            .mean()
            .map_or_else(|| "—".to_owned(), millis);
        let facts = [
            ("Round trip", round_trip),
            ("Loss", format!("{:.1}%", link.losses.rate() * 100.0)),
            ("Sent", byte_rate(sent)),
            ("Received", byte_rate(received)),
        ];
        Some(
            div()
                .flex()
                .flex_wrap()
                .gap_8()
                .pt_3()
                .border_t_1()
                .border_color(theme.border)
                .children(facts.into_iter().map(|(name, value)| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .text_size(scaled(12.))
                                .text_color(theme.text_muted)
                                .child(name),
                        )
                        .child(
                            div()
                                .text_size(scaled(16.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(value),
                        )
                }))
                .into_any_element(),
        )
    }

    fn render_play_events(&self, theme: &Theme) -> Option<AnyElement> {
        if self.play.events.is_empty() {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_col()
                .pt_3()
                .border_t_1()
                .border_color(theme.border)
                .children(self.play_event_rows(theme))
                .into_any_element(),
        )
    }

    /// What happened in the session lately, newest first, a row each.
    pub(super) fn play_event_rows(&self, theme: &Theme) -> Vec<Div> {
        let rows = self.play.events.iter().map(|(at, text)| {
            div()
                .flex()
                .gap_3()
                .when(self.preferences.compact, Styled::py_0p5)
                .when(!self.preferences.compact, Styled::py_1)
                .text_size(scaled(13.))
                .child(
                    div()
                        .w(scaled(96.))
                        .flex_none()
                        .font_family(MONO)
                        .text_size(scaled(12.))
                        .text_color(theme.text_faint)
                        .child(format::time_of_day(*at, self.hour24)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .one_line()
                        .child(self.shown_text(text)),
                )
        });
        rows.collect()
    }

    /// The chat, once joined: who is here, and the chat's box.
    fn render_chat_card(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.play.bridge.is_none() && self.play.chat.is_empty() {
            return None;
        }
        // Where to type it is said here, as the game itself says it only once.
        let in_game = self.preferences.chat_key.map_or_else(String::new, |key| {
            format!(
                " In the game, {} opens the chat and / opens it for a command.",
                key.to_ascii_uppercase()
            )
        });
        let map = self.preferences.map_key.map_or_else(String::new, |key| {
            format!(" {} shows or hides the minimap.", key.to_ascii_uppercase())
        });
        let about = format!(
            "Everyone in the session sees what you send, here and in their games.{in_game}{map} \
             /help lists the commands."
        );
        Some(
            card(theme)
                .p_5()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap_3()
                        .child(
                            // Free to be narrower than its text, which then wraps and leaves
                            // the button its room.
                            div().flex_1().min_w_0().child(card_header(
                                theme,
                                "Chat",
                                Some(&about),
                            )),
                        )
                        // Beside what they change: the key that opens the chat in the game,
                        // and how long its lines stay there.
                        .child(
                            div().flex_none().child(
                                Button::new("chat-settings", "Chat settings")
                                    .small()
                                    .tone(Tone::Quiet)
                                    .icon(IconName::SlidersHorizontal)
                                    .tooltip(
                                        "The chat's key in the game and how long lines stay there, \
                                     on the Preferences page",
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.go_to(Page::Preferences, cx);
                                    })),
                            ),
                        ),
                )
                .child(self.play_people(theme, cx))
                .child(self.play_chat_box(theme, "play-chat", cx))
                .into_any_element(),
        )
    }

    /// Everyone in the session joined, each with the host's or a moderator's mark.
    pub(super) fn play_people(&self, theme: &Theme, cx: &gpui::App) -> Div {
        let people = self.play.roster.iter().map(|entry| {
            div()
                .id(SharedString::from(format!("person-{}", entry.player.get())))
                .tip(
                    format!(
                        "Player {}, a {}",
                        entry.player.get(),
                        role_meaning(entry.role)
                    ),
                    cx,
                )
                .flex()
                .items_center()
                .gap_1()
                .h(scaled(24.))
                .px_2()
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .text_size(scaled(12.))
                .children(role_icon(theme, entry.role))
                .child(self.shown_text(entry.name.as_str()))
        });
        div().flex().flex_wrap().gap_2().children(people)
    }

    /// Whether anyone is listed in the session joined.
    pub(super) fn play_has_people(&self) -> bool {
        !self.play.roster.is_empty()
    }

    /// The session's chat in its box, speaking as this PC's player. `id` tells the box on one
    /// page from the same chat's on another.
    pub(super) fn play_chat_box(
        &self,
        theme: &Theme,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let joined = self.play.bridge.is_some();
        let lines = self
            .play
            .chat
            .lines()
            .map(|entry| self.chat_line(theme, entry))
            .collect();
        let send = Button::new(SharedString::from(format!("{id}-send")), "Send")
            .icon(IconName::MessageSquare)
            .tone(Tone::Primary)
            .enabled(joined)
            .tooltip(if joined {
                "Sends the message to everyone (Enter)"
            } else {
                "Join a session on the Play page to chat"
            })
            .on_click(cx.listener(|this, _, _, cx| this.send_chat(cx)))
            .into_any_element();
        let empty = if joined {
            "Nothing has been said yet."
        } else {
            "Not in a session. Join one on the Play page to chat."
        };
        let chat_box = ChatBox {
            chat: Chat::Session,
            id,
            empty,
        };
        self.chat_box(theme, chat_box, lines, (&self.play.say, send), cx)
    }

    /// The server to join: from an invite, typed, or recent.
    fn render_server_card(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        card(theme)
            .p_5()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(div().flex_1().min_w(scaled(240.)).child(card_header(
                        theme,
                        "Server",
                        Some("Copy the invite you were sent, then paste it here."),
                    )))
                    .child(Self::paste_invite_button(false, cx)),
            )
            .child(self.server_fields(theme, cx))
            .into_any_element()
    }

    /// Fills the server's fields from the invite on the clipboard; `small` beside a panel's
    /// heading on the Overview.
    pub(super) fn paste_invite_button(small: bool, cx: &mut Context<Self>) -> AnyElement {
        let button = Button::new("paste-invite", "Paste invite")
            .icon(IconName::Copy)
            .tone(Tone::Primary)
            .tooltip("Fills in the address and password from the invite you copied")
            .on_click(cx.listener(|this, _, _, cx| this.paste_invite(cx)));
        if small { button.small() } else { button }.into_any_element()
    }

    /// One of the server's two passwords: its label, its field with the button that shows
    /// what is typed, and what is said under it.
    fn secret_field(&self, theme: &Theme, secret: Secret, cx: &mut Context<Self>) -> Div {
        let (title, show_id, about) = secret.wording();
        let field = self.play.secret(secret);
        let show = Button::new(show_id, if field.shown { "Hide" } else { "Show" })
            .tone(Tone::Quiet)
            .small()
            .enabled(!self.preferences.streamer_mode)
            .tooltip(if self.preferences.streamer_mode {
                "Streamer mode keeps the password hidden"
            } else {
                "Shows or hides the password"
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                let field = this.play.secret_mut(secret);
                field.show(!field.shown, cx);
                cx.notify();
            }));
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .flex_1()
            .min_w(scaled(240.))
            .child(label(theme, title))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(field.input.clone()))
                    .child(show),
            )
            .children(about.map(|about| hint(theme, about)))
    }

    /// The server's address and passwords, whether the passwords are kept, and recent servers.
    pub(super) fn server_fields(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let key_known = server_parts(&self.server_to_join(cx)).1.is_some();
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .flex_1()
                            .min_w(scaled(240.))
                            .child(label(theme, "Server address"))
                            .child(div().font_family(MONO).child(self.play.address.clone()))
                            .when(key_known, |field| {
                                field.child(hint(
                                    theme,
                                    "This server's key is known, so only that server is \
                                     joined, whoever answers at this address.",
                                ))
                            }),
                    )
                    .child(self.secret_field(theme, Secret::Session, cx)),
            )
            .child(switch(
                theme,
                "remember-password",
                "Remember the password for this server",
                "Saved with your preferences in plain text, and the host password with it if \
                 you gave one, so only on a PC you trust. A padlock then marks this server \
                 under Recent. Off, you paste it each time.",
                self.play.remember_password,
                cx.listener(|this, _, _, cx| {
                    this.play.remember_password = !this.play.remember_password;
                    let remember = this.play.remember_password;
                    // Only while the fields hold what was filled: emptied, they are another
                    // address's now, and the switch is about that one.
                    if let Some(filled) = this.play.passwords_for.as_mut().filter(|f| !f.emptied) {
                        filled.remember = remember;
                    }
                    if !remember {
                        this.forget_kept_passwords(cx);
                    }
                    cx.notify();
                }),
            ))
            .child(self.render_advanced(theme, cx))
            .children(self.render_own_server(theme, cx))
            .children(self.render_saved_servers(theme, cx))
    }

    /// While the panel runs a server, a chip that fills in all that joining it takes, for
    /// whoever hosts and plays from this PC.
    fn render_own_server(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let running = self.running.as_ref()?;
        let address = own_server_address(running.server.address()).to_string();
        let code = join_code(&address, &running.server.key());
        let filled = Filled {
            place: address,
            session: running.config.password.clone(),
            host: running.server.host_password().to_owned(),
            remember: false,
            emptied: false,
        };
        let accent = theme.accent;
        let chip = div()
            .id("own-server")
            .tip(
                "Fills in the server this panel runs: its address on this PC, its key and its \
                 password, and its host password, so you join it as its host",
                cx,
            )
            .flex()
            .items_center()
            .gap_2()
            .h(scaled(30.))
            .px_3()
            .rounded_full()
            .border_1()
            .border_color(theme.border)
            .tab_index(0)
            .cursor_pointer()
            .hover(|style| style.bg(theme.hover))
            .focus_ring(move |style| style.border_color(accent))
            .on_click(cx.listener(move |this, _, _, cx| this.use_own_server(&code, &filled, cx)))
            .child(icon(IconName::Server, 13., theme.text_muted))
            .child(div().text_size(scaled(13.)).child("This PC's server"));
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(label(theme, "Your server"))
                .child(div().flex().child(chip))
                .into_any_element(),
        )
    }

    /// Fills the fields with the panel's own server, as `code` and the passwords `filled` holds.
    fn use_own_server(&mut self, code: &str, filled: &Filled, cx: &mut Context<Self>) {
        self.fill_server(code, cx);
        self.fill_passwords(&filled.session, &filled.host, cx);
        self.play.passwords_for = Some(Filled {
            remember: self.play.remember_password,
            ..filled.clone()
        });
        self.play.advanced_open |= !filled.host.is_empty();
        cx.notify();
    }

    /// The host password, folded away under "Advanced", as most players have none. It is
    /// open whenever the field holds something, as after a recent server filled it in: what
    /// Join would send to a server is never out of sight.
    fn render_advanced(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let is_filled = !self.play.host_password.input.read(cx).text().is_empty();
        let is_open = self.play.advanced_open || is_filled;
        let toggle = Button::new("play-advanced", "Advanced")
            .small()
            .tone(Tone::Quiet)
            .icon(if is_open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .enabled(!is_filled)
            .tooltip(if is_filled {
                "Stays open while a host password is filled in"
            } else {
                "The host password, for a server whose owner gave you one"
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.play.advanced_open = !this.play.advanced_open;
                cx.notify();
            }));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().flex().child(toggle))
            .when(is_open, |advanced| {
                advanced.child(
                    div()
                        .flex()
                        .child(self.secret_field(theme, Secret::Host, cx)),
                )
            })
    }

    /// Servers joined before, to fill in with a click, or forget.
    fn render_saved_servers(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.preferences.servers.is_empty() {
            return None;
        }
        let chips: Vec<AnyElement> = self
            .preferences
            .servers
            .iter()
            .enumerate()
            .map(|(index, saved)| self.saved_server_chip(theme, index, saved, cx))
            .collect();
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(label(theme, "Recent"))
                .child(div().flex().flex_wrap().gap_2().children(chips))
                .into_any_element(),
        )
    }

    /// One recent server: its address, a padlock if its password is kept, and a way to
    /// forget it. That its key is known is said by its tooltip alone: it is so of every
    /// server joined since servers had keys, and a mark on every chip marks nothing.
    fn saved_server_chip(
        &self,
        theme: &Theme,
        index: usize,
        saved: &SavedServer,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accent = theme.accent;
        let fill = saved.clone();
        let forget = saved.address.clone();
        let (place, key) = server_parts(&saved.address);
        let tip = saved_server_tip(saved, key.is_some());
        let forget_button = div()
            .id(("forget-server", index))
            .tip("Forgets this server, and what is saved with it", cx)
            .flex()
            .items_center()
            .justify_center()
            .size(scaled(22.))
            .rounded_full()
            .border_1()
            .border_color(gpui::transparent_black())
            .tab_index(0)
            .cursor_pointer()
            .hover(|style| style.bg(theme.surface_sunken))
            .focus_ring(move |style| style.border_color(accent))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.preferences.forget_server(&forget);
                // Its key is forgotten with it, where the address is still in the field: the
                // next Join there is to whatever answers, which is what forgetting is for.
                let place = server_parts(&forget).0;
                if this
                    .play
                    .key
                    .as_ref()
                    .is_some_and(|(kept, _)| kept == place)
                {
                    this.play.key = None;
                }
                this.save_preferences();
                cx.notify();
            }))
            .child(icon(IconName::X, 12., theme.text_muted));
        div()
            .id(("saved-server", index))
            .tip(tip, cx)
            .flex()
            .items_center()
            .gap_2()
            .h(scaled(30.))
            .pl_3()
            .pr_1()
            .rounded_full()
            .border_1()
            .border_color(theme.border)
            .tab_index(0)
            .cursor_pointer()
            .hover(|style| style.bg(theme.hover))
            .focus_ring(move |style| style.border_color(accent))
            .on_click(cx.listener(move |this, _, _, cx| this.use_saved_server(&fill, cx)))
            .child(
                div()
                    .font_family(MONO)
                    .text_size(scaled(13.))
                    .child(self.shown_text(place)),
            )
            // The size and color of the chip's other mark, the X that forgets it.
            .when(saved.keeps_a_password(), |chip| {
                chip.child(icon(IconName::Lock, 12., theme.text_muted))
            })
            .child(forget_button)
            .into_any_element()
    }

    /// The name other players see, which the next Join uses.
    fn render_name_field(&self, theme: &Theme) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(label(theme, "Your name"))
            // In a box of its own: the field fills its parent, which in a column is no height.
            .child(div().max_w(scaled(320.)).child(self.play.name.clone()))
            .child(hint(
                theme,
                "Shown over your Mario and in the chat: up to 16 plain characters, with no \
                 accents. Applies the next time you join; in a session, /name and a new name in \
                 the chat changes it. If someone in the session has the name, you get a number \
                 after it and are told so. Empty, the server calls you Player and a number.",
            ))
    }

    /// Has the player's Mario wear `outfit`: at once if a session is joined, and from the
    /// next join on either way.
    fn choose_outfit(&mut self, outfit: Outfit, cx: &mut Context<Self>) {
        self.preferences.player_outfit = Some(outfit);
        self.save_preferences();
        if let Some(bridge) = &self.play.bridge {
            bridge.wear(outfit);
        }
        cx.notify();
    }

    /// The outfits to choose from, each as a swatch of its cap over its overalls, the one worn
    /// marked.
    fn render_outfits(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let color = |[red, green, blue]: [u8; 3]| {
            gpui::rgb(u32::from(red) << 16 | u32::from(green) << 8 | u32::from(blue))
        };
        let accent = theme.accent;
        let swatches = Outfit::all().map(|outfit| {
            let worn = self.preferences.player_outfit == Some(outfit);
            div()
                .id(("outfit", usize::from(outfit.code())))
                .tip(outfit.name(), cx)
                .flex()
                .flex_col()
                .size(scaled(26.))
                .rounded_md()
                .overflow_hidden()
                .border_2()
                .border_color(if worn { accent } else { theme.border })
                .tab_index(0)
                .cursor_pointer()
                .focus_ring(move |style| style.border_color(accent))
                .on_click(cx.listener(move |this, _, _, cx| this.choose_outfit(outfit, cx)))
                .child(div().flex_1().bg(color(outfit.cap())))
                .child(div().flex_1().bg(color(outfit.overalls())))
        });
        let worn = self.preferences.player_outfit.map_or_else(
            || "Not chosen: the server gives you one by your number.".to_owned(),
            |outfit| format!("You wear {}.", outfit.name()),
        );
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(label(theme, "Your colors"))
            .child(div().flex().flex_wrap().gap_1p5().children(swatches))
            .child(hint(
                theme,
                &format!(
                    "{worn} Your Mario's cap and shirt over his overalls, as everyone sees \
                     him. /color in the chat changes it too."
                ),
            ))
    }

    /// One of the game's files: what it is, which file is chosen, and a button to choose it.
    fn game_file_row(&self, theme: &Theme, file: GameFile, cx: &mut Context<Self>) -> Div {
        let preferences = &self.preferences;
        let (id, title, path, missing, tooltip) = match file {
            GameFile::Sm64Rom => (
                "sm64-rom",
                "Super Mario 64 ROM",
                preferences.sm64_rom.as_deref(),
                "Not chosen yet",
                "Picks your own Super Mario 64 (USA) ROM, in any dump format".to_owned(),
            ),
            GameFile::B3313Patch => (
                "b3313-patch",
                "B3313 patch",
                preferences.b3313_patch.as_deref(),
                "Not chosen yet",
                format!(
                    "Picks a B3313 patch, a .bps file, of the version the session plays: {}",
                    game_setup::game_names()
                ),
            ),
            GameFile::OwnRom => (
                "multiplayer-rom",
                "Multiplayer ROM",
                preferences.rom.as_deref(),
                "Made when the two files above are chosen",
                "Picks a multiplayer ROM you built yourself, in place of the one made here"
                    .to_owned(),
            ),
            GameFile::Recomp => (
                "recomp",
                "Recompiled game",
                preferences.recomp.as_deref(),
                "None: the game plays in Parallel Launcher's emulator",
                "Picks the recompiled game, a program made from one version's multiplayer ROM, \
                 to play in place of the emulator; it plays that ROM alone"
                    .to_owned(),
            ),
        };
        // The recompiled game is left for the emulator by choosing none.
        let clear = (file == GameFile::Recomp && path.is_some()).then(|| {
            Button::new("recomp-clear", "Use the emulator")
                .small()
                .tone(Tone::Secondary)
                .tooltip("Plays in Parallel Launcher's emulator again")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.preferences.recomp = None;
                    this.save_preferences();
                    cx.notify();
                }))
        });
        // The recompiled game can be downloaded in place of chosen, until it is chosen.
        #[cfg(windows)]
        let download =
            (file == GameFile::Recomp && path.is_none()).then(|| self.recomp_download_button(cx));
        #[cfg(not(windows))]
        let download: Option<AnyElement> = None;
        let text = match path {
            _ if file == GameFile::OwnRom && self.play.building => "Building…".to_owned(),
            Some(path) => display_name(path),
            None => missing.to_owned(),
        };
        let tip = path.map_or_else(|| tooltip.clone(), |path| self.shown_path(path));
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(label(theme, title))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .id(SharedString::from(format!("{id}-name")))
                            .tip(tip, cx)
                            .min_w_0()
                            .one_line()
                            .child(text),
                    )
                    .child(
                        Button::new(SharedString::from(format!("{id}-choose")), "Choose…")
                            .small()
                            .tooltip(tooltip)
                            .on_click(cx.listener(move |_, _, window, cx| {
                                Self::choose_game_file(file, window, cx);
                            })),
                    )
                    .children(clear)
                    .children(download),
            )
    }

    /// This PC's side: the player, the multiplayer ROM and the emulator running it.
    fn render_game_card(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        card(theme)
            .p_5()
            .gap_4()
            .child(card_header(theme, "Game", Some(GAME_MEANING)))
            .child(self.you_fields(theme, cx))
            .child(self.game_fields(theme, cx))
            .into_any_element()
    }

    /// What starting the game would change in the emulator now, if the panel can start it:
    /// read from the player's settings, with whether they type the chat in the game.
    fn emulator_changes(&self) -> Option<Result<Vec<Change>, String>> {
        let launcher = self.play.launcher.as_ref()?;
        let typing = self.preferences.chat_key.is_some() || self.preferences.map_key.is_some();
        Some(launcher.changes(typing).map_err(|error| error.to_string()))
    }

    /// Reads again what starting the game changes in the emulator, if the list is open.
    pub(super) fn refresh_emulator_changes(&mut self) {
        if self.play.changes.is_some() {
            self.play.changes = self.emulator_changes();
        }
    }

    /// Shows what starting the game changes in the emulator, or hides it again.
    fn toggle_emulator_changes(&mut self, cx: &mut Context<Self>) {
        self.play.changes = match self.play.changes {
            Some(_) => None,
            None => self.emulator_changes(),
        };
        cx.notify();
    }

    /// That the panel changes some of the emulator's settings for a game it starts, and, if
    /// the player asks, each change with its reason. They are the player's own emulator's
    /// settings, so nothing is done to them unsaid.
    fn render_emulator_changes(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let is_open = self.play.changes.is_some();
        let toggle = Button::new(
            "emulator-changes",
            if is_open { "Hide" } else { "Show what changes" },
        )
        .small()
        .tone(Tone::Quiet)
        .icon(if is_open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        })
        .tooltip("The emulator settings the panel changes for a game it starts, and why")
        .on_click(cx.listener(|this, _, _, cx| this.toggle_emulator_changes(cx)));
        let listed: Vec<AnyElement> = match &self.play.changes {
            None => Vec::new(),
            Some(Err(why)) => vec![
                hint(
                    theme,
                    &format!("The emulator's settings could not be read: {why}"),
                )
                .into_any_element(),
            ],
            Some(Ok(changes)) => changes
                .iter()
                .map(|change| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(div().text_size(scaled(13.)).child(change.what.clone()))
                        .child(hint(theme, change.why))
                        .into_any_element()
                })
                .collect(),
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            // One under the other: beside the button, in a row, the text ran off the card's
            // edge where it should have wrapped.
            .child(hint(
                theme,
                "For a game it starts, the panel changes a few of the emulator's settings so \
                 the session keeps in step. Only for that run: your own settings file is never \
                 changed, and games you start from Parallel Launcher are as ever.",
            ))
            .child(div().flex().child(toggle))
            .children(listed)
    }

    /// The player as others see them: their name and their Mario's colors.
    pub(super) fn you_fields(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.render_name_field(theme))
            .child(self.render_outfits(theme, cx))
    }

    /// Which version of B3313 the player's game is, and what that decides. Said where the
    /// files are chosen, as two patches of one name can be different versions.
    fn version_hint(&self) -> String {
        let built = self.preferences.rom.as_deref();
        match built.and_then(game_setup::built_at) {
            Some(game) => format!(
                "Your game is B3313 {}. Everyone in a session plays the same version of \
                 B3313; to play another, choose its patch.",
                game.name
            ),
            None => format!(
                "The patch decides which version of B3313 you play, and everyone in a \
                 session plays the same one. These will do: {}.",
                game_setup::game_names()
            ),
        }
    }

    /// The game's three files and the emulator that runs it.
    pub(super) fn game_fields(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let emulators: AnyElement = match self.play.emulators.as_slice() {
            [] if self.play.launcher.is_some() => {
                hint(theme, "Not running. Join starts the game for you.").into_any_element()
            }
            [] => hint(theme, START_IT_YOURSELF.1).into_any_element(),
            [pid] => div()
                .flex()
                .items_center()
                .gap_2()
                .child(dot(theme.success))
                .child(format!("RetroArch is running (process {pid})"))
                .into_any_element(),
            several => div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(hint(theme, "Several are running; which one has the game?"))
                .children(several.iter().map(|pid| {
                    let pid = *pid;
                    Button::new(
                        SharedString::from(format!("emulator-{pid}")),
                        format!("Process {pid}"),
                    )
                    .small()
                    .tone(if self.play.chosen == Some(pid) {
                        Tone::Primary
                    } else {
                        Tone::Secondary
                    })
                    .tooltip("Joins with this RetroArch")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.play.chosen = Some(pid);
                        cx.notify();
                    }))
                }))
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.game_file_row(theme, GameFile::Sm64Rom, cx))
            .child(self.game_file_row(theme, GameFile::B3313Patch, cx))
            .child(self.game_file_row(theme, GameFile::OwnRom, cx))
            .child(hint(theme, &self.version_hint()))
            .child(self.game_file_row(theme, GameFile::Recomp, cx))
            .when(self.preferences.recomp.is_some(), |fields| {
                fields.child(hint(theme, RECOMP_MEANING))
            })
            .when(self.preferences.recomp.is_none(), |fields| {
                fields.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(label(theme, "Emulator"))
                        .child(emulators)
                        .when(self.play.launcher.is_some(), |emulator| {
                            emulator.child(self.render_emulator_changes(theme, cx))
                        }),
                )
            })
    }
}

/// What a role is, in a sentence, for whoever points at its mark. The server's owner is not
/// among them: that is whoever runs the server, from outside the session, and has no role
/// in it.
pub(super) const fn role_meaning(role: Role) -> &'static str {
    match role {
        Role::Host => {
            "host: the player in charge of the session, who can remove anyone, appoint \
             moderators and end it with /end"
        }
        Role::Moderator => {
            "moderator: appointed by the host, and can remove ordinary players with /kick and \
             /ban"
        }
        Role::Player => "player",
    }
}

impl Play {
    /// The name the session lists `player` under, if it has listed them.
    pub(super) fn name_of(&self, player: PlayerId) -> Option<&str> {
        Some(self.listed(player)?.name.as_str())
    }
}

/// What selecting a recent server does, for whoever points at it: which of its passwords come
/// with it, and, if its key is known, what that means.
fn saved_server_tip(saved: &SavedServer, key_known: bool) -> String {
    let fills = match (saved.password.is_some(), saved.host_password.is_some()) {
        (true, true) => "Fills in this server, its saved password and its saved host password",
        (true, false) => "Fills in this server and its saved password",
        (false, true) => "Fills in this server and its saved host password",
        (false, false) => "Fills in this server",
    };
    if key_known {
        format!(
            "{fills}. Its key is known, so only this server is joined, wherever its address \
             leads"
        )
    } else {
        fills.to_owned()
    }
}

/// Why Join cannot go ahead with what is to run the game, if it cannot: of the `RetroArch`
/// `running`, the one `picked`, else Parallel Launcher's, found or not (`launcher`), to start
/// one. A player who chose the recompiled game (`recomp`) plays that, started by the session
/// whatever `RetroArch` runs, so none of these keep them from joining.
fn emulator_blocker(
    recomp: bool,
    running: &[u32],
    picked: Option<u32>,
    launcher: bool,
) -> Option<&'static str> {
    if recomp {
        None
    } else if running.is_empty() && !launcher {
        Some(START_IT_YOURSELF.0)
    } else if !running.is_empty() && picked.is_none() {
        Some("Choose which RetroArch to join with")
    } else {
        None
    }
}

/// Where this PC's player reaches the server the panel runs, which `listening` on: on this PC,
/// at the address it listens on, or at this PC's own for one that listens on every address.
fn own_server_address(listening: SocketAddr) -> SocketAddr {
    let ip = match listening.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    SocketAddr::new(ip, listening.port())
}

/// Why the chat cannot carry `typed`, trimmed, as it is, if it cannot: it takes plain letters,
/// digits and signs only, which the game's font draws, and lines of `MAX_MESSAGE_LENGTH`
/// characters at most. Sent anyway, the line would arrive cut, or not at all.
fn chat_refusal(typed: &str) -> Option<String> {
    let plain = typed
        .chars()
        .all(|character| character.is_ascii_graphic() || character == ' ');
    match Message::new(typed) {
        Some(line) if line.as_str() == typed => None,
        Some(_) if plain => Some(format!(
            "A line takes at most {MAX_MESSAGE_LENGTH} characters, to fit the chat"
        )),
        _ => Some("The chat takes plain letters only: no accents or emoji".to_owned()),
    }
}

/// The outfit `player` chose for themself by /color in the game, if the server's list saying
/// they wear `worn` can only mean that, `kept` being the one the preferences hold.
///
/// The list says what a player wears, which is not always what they chose: until they choose,
/// the server gives them one by their number, and while a game is played it dresses one side
/// in `seekers_outfit` and gives a player whose own outfit that is another to wear over it.
/// The panel is not told which game is played, if any, so an outfit a game could have put on
/// them is never taken for their choice: `seekers_outfit` itself, and any while their own is
/// it. They can still choose either here.
fn outfit_chosen_in_game(kept: Option<Outfit>, worn: Outfit, player: PlayerId) -> Option<Outfit> {
    let marked = seekers_outfit();
    let own = kept.unwrap_or(Outfit::of_player(player));
    let given = kept.is_none() && worn == Outfit::of_player(player);
    (kept != Some(worn) && !given && worn != marked && own != marked).then_some(worn)
}

/// A hit of `kind` between this player and `who`, `by_them` or by this player: "You punched
/// Luigi", "Luigi punched you".
fn hit_text(who: &str, kind: HitKind, by_them: bool) -> String {
    let word = match kind {
        HitKind::Punch => "punched",
        HitKind::Kick => "kicked",
        HitKind::Trip => "tripped",
    };
    if by_them {
        format!("{who} {word} you")
    } else {
        format!("You {word} {who}")
    }
}

/// How long is left until `until`, as minutes and seconds: "1:40".
fn time_left(until: Instant) -> String {
    let left = until.saturating_duration_since(Instant::now()).as_secs();
    format!("{}:{:02}", left / 60, left % 60)
}

impl Panel {
    /// The session this PC's player is in, in a few words, with the color that says how it
    /// stands: for the sidebar, where it shows on every page. None while there is none and
    /// has been none.
    pub(super) fn session_summary(&self, theme: &Theme) -> Option<(String, gpui::Hsla)> {
        let words = self.play.words();
        let text = match &self.play.state {
            // None to speak of: never joined, or left by choice.
            _ if words.standing == Standing::Out => return None,
            PlayState::Reconnecting { until } => {
                format!("{} · {}", words.headline, time_left(*until))
            }
            PlayState::Playing { player, .. } => {
                playing_headline(&self.shown_text(&self.play.called(*player)))
            }
            // Only what happened: the sidebar has room for a few words, and the Play page
            // says why and what to do about it.
            PlayState::Ended { headline, .. } => (*headline).to_owned(),
            PlayState::Idle | PlayState::WaitingForGame | PlayState::Joining => {
                words.headline.to_owned()
            }
        };
        Some((text, standing_color(theme, words.standing)))
    }
}

/// That this PC's player is in a session as `who`, in the few words the sidebar has room
/// for: without the name where it is too long for them, as a name may be 16 characters.
fn playing_headline(who: &str) -> String {
    let named = format!("Playing as {who}");
    if named.chars().count() <= HEADLINE_MOST {
        named
    } else {
        "Playing".to_owned()
    }
}

/// The mark of a host or a moderator beside their name: a crown or a shield, so the shape tells
/// them apart as well as the color. None for an ordinary player.
pub(super) fn role_icon(theme: &Theme, role: Role) -> Option<gpui::Svg> {
    match role {
        Role::Host => Some(icon(IconName::Crown, 13., theme.warning)),
        Role::Moderator => Some(icon(IconName::Shield, 13., theme.accent)),
        Role::Player => None,
    }
}

impl Page {
    /// Whether the session is under way, for the sidebar's mark on Play.
    pub(super) fn play_mark(words: StateWords, theme: &Theme) -> Option<gpui::Hsla> {
        match words.standing {
            Standing::Busy | Standing::Playing => Some(standing_color(theme, words.standing)),
            Standing::Out | Standing::Failed => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FieldsChange, Filled, PlayState, Standing, chat_refusal, emulator_blocker,
        outfit_chosen_in_game, own_server_address, playing_headline, sentence,
    };
    use b3313_bridge::session::HEADLINE_MOST;
    use b3313_protocol::{MAX_MESSAGE_LENGTH, Outfit, PlayerId};

    #[test]
    fn the_chat_refuses_what_it_would_cut_or_drop_and_says_why() {
        assert_eq!(chat_refusal("meet at the castle, 2nd floor!"), None);
        assert_eq!(chat_refusal(&"x".repeat(MAX_MESSAGE_LENGTH)), None);
        // Cut to fit, it would arrive without its end: refused, saying how long a line may be.
        let long = chat_refusal(&"x".repeat(MAX_MESSAGE_LENGTH + 1));
        assert!(
            long.as_deref()
                .is_some_and(|why| why.contains(&MAX_MESSAGE_LENGTH.to_string())),
            "{long:?}"
        );
        // Accents would arrive dropped, and a line of nothing else not at all.
        for not_plain in ["héllo", "日本語", "\u{1f600}"] {
            let why = chat_refusal(not_plain);
            assert!(why.is_some() && why != long, "{not_plain}: {why:?}");
        }
    }

    #[test]
    fn join_needs_a_retroarch_or_parallel_launcher_unless_the_recompiled_game_is_chosen() {
        // The emulator: the one RetroArch running, the one picked of several, or Parallel
        // Launcher's to start with none running.
        assert_eq!(emulator_blocker(false, &[7], Some(7), false), None);
        assert_eq!(emulator_blocker(false, &[7, 8], Some(8), false), None);
        assert_eq!(emulator_blocker(false, &[], None, true), None);
        assert!(emulator_blocker(false, &[], None, false).is_some());
        assert!(emulator_blocker(false, &[7, 8], None, true).is_some());
        // The recompiled game is started by the session, with or without RetroArch running
        // and Parallel Launcher installed.
        assert_eq!(emulator_blocker(true, &[], None, false), None);
        assert_eq!(emulator_blocker(true, &[7, 8], None, false), None);
    }

    #[test]
    fn filled_passwords_leave_once_with_their_address_and_come_back_with_it() {
        let mut filled = Filled {
            place: "a:1".to_owned(),
            session: "in".to_owned(),
            host: "crown".to_owned(),
            remember: true,
            emptied: false,
        };
        // Typed over, the same address: nothing happens.
        assert_eq!(filled.on_address("a:1", true), FieldsChange::Keep);
        // A letter away: emptied, once; what is typed after that is the player's.
        assert_eq!(filled.on_address("a:12", true), FieldsChange::Empty);
        filled.emptied = true;
        assert_eq!(filled.on_address("b:2", true), FieldsChange::Keep);
        assert_eq!(filled.on_address("b:23", false), FieldsChange::Keep);
        // Back, with nothing typed in the fields: filled again.
        assert_eq!(filled.on_address("a:1", false), FieldsChange::Refill);
        // Back, with passwords the player typed: theirs stand.
        assert_eq!(filled.on_address("a:1", true), FieldsChange::LetGo);
    }

    #[test]
    fn only_an_outfit_the_player_chose_in_the_game_is_kept_for_the_next_session() {
        let (Some(orange), Some(green), Some(pink), Some(player)) = (
            Outfit::named("orange"),
            Outfit::named("green"),
            Outfit::named("pink"),
            PlayerId::new(3),
        ) else {
            unreachable!("the test's outfits and player number");
        };
        let by_number = Outfit::of_player(player);
        // /color green, over an outfit chosen before or over none.
        assert_eq!(
            outfit_chosen_in_game(Some(pink), green, player),
            Some(green)
        );
        assert_eq!(outfit_chosen_in_game(None, green, player), Some(green));
        // What is kept already, and what the server gives by the number to one who never chose.
        assert_eq!(outfit_chosen_in_game(Some(green), green, player), None);
        assert_eq!(outfit_chosen_in_game(None, by_number, player), None);
        // Dressed by a game: in orange as a seeker, a hunter or it, and in another color over
        // an orange of their own, chosen or given by their number.
        assert_eq!(outfit_chosen_in_game(Some(green), orange, player), None);
        assert_eq!(outfit_chosen_in_game(None, orange, player), None);
        assert_eq!(outfit_chosen_in_game(Some(orange), green, player), None);
        let orange_by_number = Outfit::all()
            .filter_map(|outfit| PlayerId::new(outfit.code()))
            .find(|player| Outfit::of_player(*player) == orange);
        let Some(orange_by_number) = orange_by_number else {
            unreachable!("a number gives orange");
        };
        assert_eq!(outfit_chosen_in_game(None, green, orange_by_number), None);
    }

    #[test]
    fn this_pcs_server_is_joined_on_this_pc_where_it_listens() {
        let reached = |listening: &str| {
            listening
                .parse()
                .map(|listening| own_server_address(listening).to_string())
        };
        // Listening everywhere: reached on this PC itself, with its port.
        assert_eq!(reached("0.0.0.0:41313"), Ok("127.0.0.1:41313".to_owned()));
        assert_eq!(reached("[::]:41313"), Ok("[::1]:41313".to_owned()));
        // On one address alone: there, where nothing else would answer.
        assert_eq!(reached("127.0.0.1:5000"), Ok("127.0.0.1:5000".to_owned()));
        assert_eq!(
            reached("192.168.1.20:41313"),
            Ok("192.168.1.20:41313".to_owned())
        );
    }

    #[test]
    fn a_state_reads_the_same_everywhere_and_names_what_the_session_plays() {
        let until = std::time::Instant::now();
        let Some(player) = PlayerId::new(1) else {
            unreachable!("the test's player number");
        };
        let states = [
            PlayState::Idle,
            PlayState::WaitingForGame,
            PlayState::Joining,
            PlayState::Reconnecting { until },
            PlayState::Playing {
                player,
                since: until,
            },
            PlayState::Ended {
                headline: "Wrong password",
                reason: String::new(),
                left: false,
                detail: None,
            },
            PlayState::Ended {
                headline: "",
                reason: String::new(),
                left: true,
                detail: None,
            },
        ];
        for state in &states {
            let recomp = state.words(true);
            assert!(!recomp.headline.is_empty() && !recomp.meaning.is_empty());
            // The recompiled game runs in no RetroArch.
            assert!(!recomp.meaning.contains("RetroArch"), "{state:?}");
            assert_eq!(recomp.standing, state.words(false).standing, "{state:?}");
        }
        assert!(
            PlayState::WaitingForGame
                .words(false)
                .meaning
                .contains("RetroArch")
        );
        // Marked as the sidebar marks it: on the way in, in, out by choice, or put out.
        let standings: Vec<Standing> = states.iter().map(|s| s.words(false).standing).collect();
        assert_eq!(
            standings,
            [
                Standing::Out,
                Standing::Busy,
                Standing::Busy,
                Standing::Busy,
                Standing::Playing,
                Standing::Failed,
                Standing::Out,
            ]
        );
        assert_eq!(sentence("you left the session"), "You left the session.");
    }

    #[test]
    fn the_sidebar_names_the_player_only_where_the_name_fits() {
        assert_eq!(playing_headline("Luigi"), "Playing as Luigi");
        // The name the server makes up for the last of sixteen players.
        assert_eq!(playing_headline("player 15"), "Playing as player 15");
        // A name as long as one may be, and one of letters that are not one byte each.
        for long in ["SixteenLettersOk", "ÉÉÉÉÉÉÉÉÉÉ"] {
            assert_eq!(playing_headline(long), "Playing", "{long}");
        }
        assert!(playing_headline("ÉÉÉÉÉÉÉÉÉ").chars().count() <= HEADLINE_MOST);
    }
}
