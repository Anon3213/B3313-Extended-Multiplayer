//! Joining a session as a player: the server from an invite, this PC's game, and how the
//! session goes once joined. The bridge runs on a thread of its own (`join.rs`).

mod game_files;
mod server_fields;
mod server_mods;
mod status;

use super::bots_page::BotGames;
use super::chat::{ChatEntry, ChatLog};
use super::messages::ToastTone;
use super::{Page, Panel, page_frame};
use crate::crash::{self, Noted};
use crate::emulator::{Change, Install};
use crate::format::{clock, millis};
use crate::icons::IconName;
use crate::join::{Bridge, Hosting, Notice, Request, read_server};
use crate::page_layout::ArrangedPage;
use crate::preferences::{Passwords, SavedServer, server_parts};
use crate::system;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::Theme;
use crate::widgets::{Button, Tone};
use b3313_bridge::assist::BotNotice;
use b3313_bridge::process::{EMULATOR, find_processes};
use b3313_bridge::session::Event;
use b3313_protocol::metrics::LinkReport;
use b3313_protocol::secure::PublicKey;
use b3313_protocol::{HitKind, Outfit, PlayerId, RosterEntry};
pub(super) use game_files::GAME_MEANING;
#[cfg(windows)]
use game_files::RecompDownload;
use game_files::emulator_blocker;
use gpui::{AnyElement, Context, Entity, Subscription, prelude::*};
use server_fields::{Filled, Secret, SecretField};
use server_mods::ModsOffer;
use status::{chat_refusal, hit_noted, hit_text};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How often the page looks for the emulator while not joined.
const LOOK_INTERVAL: Duration = Duration::from_secs(2);
/// Things that happened in the session, listed newest first.
const EVENTS: usize = 8;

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
    const fn words(&self, recomp: bool) -> StateWords {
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
    /// The recompiled game's download, while it is under way.
    #[cfg(windows)]
    downloading: Option<RecompDownload>,
    /// Why the recompiled game chosen cannot play the player's game, if it cannot: worked out
    /// as either is chosen, as it reads their files, and read wherever it is drawn.
    recomp_refusal: Option<String>,
    /// The server's mods the game waits on the player's choice of, and how far the download
    /// of those taken has come, in bytes of all.
    mods_offer: Option<ModsOffer>,
    mods_fetching: Option<(usize, usize)>,
    bridge: Option<Bridge>,
    /// Games beside the player's for bots to play in the same session (the Bots page).
    pub(super) bots: BotGames,
    pub(super) state: PlayState,
    /// Whether the session under way, or the last, plays the recompiled game: as Join chose
    /// it, whatever is chosen on the Game card since.
    recomp: bool,
    /// The outfit the server first gave the player by their number while the preferences held
    /// none, not theirs to keep under another number either (`outfit_chosen_in_game`).
    given_outfit: Option<Outfit>,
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
            recomp_refusal: None,
            mods_offer: None,
            mods_fetching: None,
            bridge: None,
            bots: BotGames::default(),
            state: PlayState::Idle,
            recomp: false,
            given_outfit: None,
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
        crash::record("chat", &Noted::chat(&text));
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

    /// The name the session lists `player` under, if it has listed them.
    pub(super) fn name_of(&self, player: PlayerId) -> Option<&str> {
        Some(self.listed(player)?.name.as_str())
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

    /// Shows `text` among what happened, and keeps `noted` of it for a crash report, which
    /// leaves out what `text` may hold of players' names, addresses and folders.
    fn note(&mut self, text: String, noted: &Noted) {
        crash::record("play", noted);
        self.show_event(text);
    }

    /// Notes the panel's own words, which a crash report keeps as they are.
    fn note_fixed(&mut self, text: &'static str) {
        self.note(text.to_owned(), &Noted::fixed(text));
    }

    /// Notes a hit between this player and `other`: by their name on the page, and by their
    /// number in a crash report, which leaves players' names out.
    fn note_hit(&mut self, other: PlayerId, kind: HitKind, by_them: bool) {
        let shown = hit_text(&self.called(other), kind, by_them);
        self.note(shown, &hit_noted(other, kind, by_them));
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
            self.play.note_fixed(
                "Remembered this server's key: at this address, only this server is joined \
                 from now on",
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
            Notice::SaveNotCopied => self.play.note_fixed(
                "No save of this game was found to copy aside. A game not yet played has \
                 none; one you started yourself may keep its save elsewhere",
            ),
            Notice::ServerSave => self.play.note_fixed(crate::join::SERVER_SAVE),
            Notice::ModsOffered(_)
            | Notice::ModsFetching { .. }
            | Notice::ModsTaken(_)
            | Notice::ModsNotTaken(_) => self.note_server_mods(notice),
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
                self.play.note_fixed("Lost the server; joining it again");
                // Worth looking up for, from the game or another page.
                self.alert_due = true;
            }
            Notice::GameStarted(_) => self.note_game_started(),
            Notice::Event(Event::Joined(player)) => self.note_joined(player),
            Notice::Event(Event::Server(key)) => self.note_server_key(&key),
            Notice::Event(Event::WrongRom(found)) => {
                let text = b3313_bridge::session::describe_wrong_rom(found);
                let noted = found.map_or_else(
                    || Noted::fixed("The game running is not the multiplayer ROM"),
                    |version| {
                        Noted::fixed("The game running has mailbox version ")
                            .then_number(i64::from(version))
                    },
                );
                self.play.note(text.clone(), &noted);
                self.report_problem(text);
            }
            Notice::Event(Event::LookingForGame) => self
                .play
                .note_fixed(b3313_bridge::session::LOOKING_FOR_GAME),
            Notice::Event(Event::GameFound) => {
                self.play.note_fixed(b3313_bridge::session::GAME_FOUND);
            }
            // Kept for a report alone: the game shows the player where they are.
            Notice::Event(Event::Place { level, area }) => {
                let noted = Noted::fixed("In level ")
                    .then_number(i64::from(level))
                    .then(", area ")
                    .then_number(i64::from(area));
                crash::record("play", &noted);
            }
            Notice::Event(Event::Hit(target, kind)) => self.play.note_hit(target, kind, false),
            Notice::Event(Event::HitBy(attacker, kind)) => {
                self.play.note_hit(attacker, kind, true);
            }
            Notice::Event(Event::Link(report)) => self.play.link = Some(report),
            Notice::Event(Event::Roster(roster)) => self.play.roster = roster,
            Notice::Event(Event::OwnOutfit(worn)) => self.keep_own_outfit(worn),
            Notice::Event(Event::Said { from, name, text }) => self.play.hear(from, name, text),
            Notice::Event(Event::Bot(notice)) => {
                let text = notice.describe().trim_end_matches('.').to_owned();
                if matches!(notice, BotNotice::Unavailable(_)) {
                    self.report_problem(text.clone());
                }
                self.play.note(text, &bot_noted(&notice));
            }
            // The chat says who changed them; the Bots page starts no bot game while bots are
            // turned off.
            Notice::Event(Event::Rules(rules)) => self.play.bots.session_rules(rules),
            Notice::Ended {
                headline,
                reason,
                detail,
            } => self.note_ended(headline, reason, detail),
        }
    }

    /// Takes in that the session is over, for the reason said, and collects what ran it.
    fn note_ended(&mut self, headline: &'static str, reason: String, detail: Option<String>) {
        let left = matches!(self.play.state, PlayState::Ended { left: true, .. });
        // The thread has finished; this only collects it.
        drop(self.play.bridge.take());
        // Bot games were started for this session, and go with it.
        self.play.bots.end_session();
        self.play.mods_offer = None;
        self.play.mods_fetching = None;
        self.play.link = None;
        self.play.roster.clear();
        self.play
            .note(reason.clone(), &ended_noted(headline, &reason));
        if !left {
            self.alert_due = true;
            self.show_toast(ToastTone::Error, reason.clone());
        }
        if let Some(detail) = &detail {
            let noted = Noted::fixed("What the system said of it").then_length_of(detail);
            crash::record("play", &noted);
        }
        self.play.state = PlayState::Ended {
            headline,
            reason,
            left,
            detail,
        };
    }

    /// Brings an outfit the player chose by /color in the game to the next session, as one
    /// chosen here is, from what the session says they wear as their own.
    fn keep_own_outfit(&mut self, worn: Outfit) {
        let PlayState::Playing { player, .. } = self.play.state else {
            return;
        };
        let kept = self.preferences.player_outfit;
        let given = &mut self.play.given_outfit;
        if let Some(chosen) = outfit_chosen_in_game(kept, worn, player, given) {
            self.preferences.player_outfit = Some(chosen);
            self.save_preferences();
        }
    }

    /// Puts on the record that the session started the game, and with how many changes to
    /// the emulator's settings, as they are the player's; the Game panel lists them.
    fn note_game_started(&mut self) {
        match self.emulator_changes() {
            _ if self.play.recomp => self.play.note_fixed("Started the recompiled game"),
            Some(Ok(changes)) => {
                let text = format!(
                    "Started the game with {} changes to the emulator's settings, for this run \
                     only",
                    changes.len()
                );
                let noted = Noted::fixed("Started the game with ")
                    .then_number(i64::try_from(changes.len()).unwrap_or(i64::MAX))
                    .then(" changes to the emulator's settings");
                self.play.note(text, &noted);
            }
            _ => self.play.note_fixed("Started the game"),
        }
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
        // The server's address is left out, as a report hides the servers it knows.
        let noted = Noted::fixed("Joined a server as player ").then_number(i64::from(player.get()));
        self.play.note(text, &noted);
    }

    /// Why Join cannot go ahead yet, if it cannot.
    fn join_blocker(&self, cx: &Context<Self>) -> Option<String> {
        // Closing, the window would take the session away unasked as it goes.
        let blocker = if self.closing.agreed() {
            super::closing::CLOSING
        } else if self.play.bridge.is_some() {
            let leaving = matches!(self.play.state, PlayState::Ended { left: true, .. });
            if leaving {
                "Still leaving the last session"
            } else {
                "Already joined"
            }
        } else if self.play.building {
            "The game is still being built"
        } else if self.preferences.rom.is_none() {
            "Set up the game first: choose your Super Mario 64 ROM and a B3313 patch"
        } else if let Some(refusal) = &self.play.recomp_refusal {
            // Said before anything starts, as the session would refuse it after the server
            // was looked up.
            return Some(refusal.clone());
        } else if let Some(blocker) = emulator_blocker(
            self.preferences.recomp.is_some(),
            &self.play.emulators,
            self.play.emulator(),
            self.play.launcher.is_some(),
        ) {
            blocker
        } else if self.play.address.read(cx).text().trim().is_empty() {
            "Paste an invite, or type the server's address"
        } else {
            return None;
        };
        Some(blocker.to_owned())
    }

    /// Joins the server in the fields with the chosen ROM and emulator. The server is
    /// remembered once it is joined.
    fn join(&mut self, cx: &mut Context<Self>) {
        if let Some(blocker) = self.join_blocker(cx) {
            self.show_toast(ToastTone::Error, blocker);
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
            server_mods: self.preferences.server_mods,
            mod_choices: self.preferences.mod_choices.clone(),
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
                self.play.given_outfit = None;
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
                .tooltip(blocker.unwrap_or_else(|| {
                    "Joins the server with this PC's game (Enter in the fields)".to_owned()
                }))
                .on_click(cx.listener(|this, _, _, cx| this.join(cx)))
        };
        if small { button.small() } else { button }.into_any_element()
    }
}

/// The outfit `player` chose for themself by /color in the game, if the session saying they
/// wear `worn` as their own (`Event::OwnOutfit`, told only while no game dresses them) can only
/// mean that, `kept` being the one the preferences hold: until a player chooses, the server
/// gives them one by their number, which is not theirs to keep. `given` is the first the
/// session gave so, which it keeps: joined again under another number, the bridge asks for
/// what the player wore, the outfit of the number before.
fn outfit_chosen_in_game(
    kept: Option<Outfit>,
    worn: Outfit,
    player: PlayerId,
    given: &mut Option<Outfit>,
) -> Option<Outfit> {
    let by_number = kept.is_none() && worn == Outfit::of_player(player);
    if by_number {
        given.get_or_insert(worn);
    }
    let not_chosen = by_number || (kept.is_none() && *given == Some(worn));
    (kept != Some(worn) && !not_chosen).then_some(worn)
}

/// What a crash report keeps of a session's end: its headline, the panel's own words, and how
/// long the reason was, as the reason can name a server or the folder of a file.
pub(super) fn ended_noted(headline: &'static str, reason: &str) -> Noted {
    Noted::fixed("The session ended: ")
        .then(headline)
        .then_length_of(reason)
}

/// What a crash report keeps of what a session said of its bot API: the panel's own words,
/// without why a port could not be opened, which the system words.
fn bot_noted(notice: &BotNotice) -> Noted {
    match notice {
        BotNotice::Listening(address) => Noted::fixed("A bot can connect to this game, at port ")
            .then_number(i64::from(address.port())),
        BotNotice::Unavailable(why) => {
            Noted::fixed("No bot can connect to this game").then_length_of(why)
        }
        BotNotice::Connected => Noted::fixed("A bot is playing this game"),
        BotNotice::Left => Noted::fixed("The bot playing this game left"),
        BotNotice::TurnedOff => Noted::fixed("Bots are turned off in this session"),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        PlayState, Standing, bot_noted, ended_noted, hit_noted, outfit_chosen_in_game, sentence,
    };
    use b3313_bridge::assist::BotNotice;
    use b3313_protocol::{HitKind, Outfit, PlayerId};

    /// What a crash report keeps of what the session told the page names no player, server or
    /// folder, which the page shows and a report, meant to be shared, must not.
    #[test]
    fn what_a_report_keeps_of_the_session_names_nobody_and_no_folder() {
        let Some(player) = PlayerId::new(3) else {
            unreachable!("the test's player number");
        };
        let why = r"Could not open D:\Rosalina\bots: the port 41400 is in use";
        let noted = [
            ended_noted(
                "Game not started",
                r"Could not start D:\Rosalina\B3313LiveRecompiled.exe at rosalina-home.org",
            ),
            bot_noted(&BotNotice::Unavailable(why.to_owned())),
            bot_noted(&BotNotice::Listening(([127, 0, 0, 1], 41400).into())),
            hit_noted(player, HitKind::Punch, true),
            hit_noted(player, HitKind::Kick, false),
        ];
        for noted in &noted {
            for private in ["Rosalina", "rosalina", "D:", "127.0.0.1"] {
                assert!(!noted.as_str().contains(private), "{noted:?}");
            }
        }
        // What names nobody stays, to tell what happened.
        assert!(noted[0].as_str().contains("Game not started"));
        assert!(noted[2].as_str().contains("41400"));
        assert_eq!(noted[3].as_str(), "Player 3 punched you");
        assert_eq!(noted[4].as_str(), "You kicked player 3");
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
        // Each as the first told in a session.
        let chosen = |kept, worn| outfit_chosen_in_game(kept, worn, player, &mut None);
        // /color green, over an outfit chosen before or over none.
        assert_eq!(chosen(Some(pink), green), Some(green));
        assert_eq!(chosen(None, green), Some(green));
        // What is kept already, and what the server gives by the number to one who never chose.
        assert_eq!(chosen(Some(green), green), None);
        assert_eq!(chosen(None, by_number), None);
        // The seekers' orange, chosen by /color while no game is played, is the player's too;
        // a game's dressing is never told as their own (`Event::OwnOutfit`).
        assert_eq!(chosen(Some(green), orange), Some(orange));
        assert_eq!(chosen(Some(orange), green), Some(green));
    }

    /// Joined again under another number, as after the server started again, the player asks
    /// for what they wore, the outfit of the number before, which they never chose.
    #[test]
    fn the_outfit_given_by_an_earlier_number_is_not_taken_for_a_choice() {
        let (Some(green), Some(first), Some(second)) =
            (Outfit::named("green"), PlayerId::new(3), PlayerId::new(4))
        else {
            unreachable!("the test's outfit and player numbers");
        };
        let given_first = Outfit::of_player(first);
        assert_ne!(given_first, Outfit::of_player(second));
        let mut given = None;
        assert_eq!(
            outfit_chosen_in_game(None, given_first, first, &mut given),
            None
        );
        assert_eq!(
            outfit_chosen_in_game(None, given_first, second, &mut given),
            None
        );
        // /color green, under the new number: the player's own.
        assert_eq!(
            outfit_chosen_in_game(None, green, second, &mut given),
            Some(green)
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
                headline: "Password refused",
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
}
