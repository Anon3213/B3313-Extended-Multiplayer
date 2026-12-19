//! Who the players of a session are to each other, as its bridge knows it: its own player's
//! introduction and outfit, asked for until the server's roster shows them, the roster the game
//! is told of, and the chat the game draws, with its rows, how long they are shown, the line
//! the player is typing there, and the rows before, which Page Up scrolls back to.
//!
//! A line the player sends that is a command for their own game (`travel::command`, `/map`,
//! `tracking::command`) is kept for the session to carry out, and never reaches the server.
//!
//! A recompiled game linked to the bridge draws the chat itself, from the lines whole
//! (`crate::game_chat`): the rows are still written, but the game's own code is told to show
//! none of them, so it can take them up again at once if the link is lost. It draws the list
//! of players and the names over them too (`crate::game_people`), and meanwhile the others'
//! names are written empty, so that the game's own code draws none.

use crate::bots::Shown;
use crate::client::{Connection, Received, player_for, slot_for};
use crate::game_chat::{self, GameChat, Line, Speaker};
use crate::game_menu::{self, FromGame, Personal};
use crate::game_mode::GameMode;
use crate::game_people::{Listed, Players, PlayersTold};
use crate::mailbox::{self, CHAT_SHOWN_MOST, Mailbox, Person, RemoteSlot};
use crate::mod_link::ModCommand;
use crate::ram::ProcessMemory;
use crate::session::{Event, Input, Options};
use crate::text::{self, ChatSize, ROW_BYTES, TEXT_END};
use crate::timer::{self, TimerShown};
use crate::tracking::{self, Track};
use crate::travel::{self, BRIDGE_COMMANDS, Order};
use crate::typing::{Candidates, Draft, Key};
use b3313_protocol::commands::SERVER_COMMANDS;
use b3313_protocol::{
    GameSettings, Message, Name, Outfit, Ping, PlayerId, RosterEntry, Rules, Vitals,
};
use std::collections::VecDeque;
use std::io;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

/// How often a bridge says who its player is, until the server lists them.
const INTRODUCTION_INTERVAL: Duration = Duration::from_secs(1);
/// How often the game is told again who is here, though nothing changed, which puts the names
/// back in a game that was reset.
const PEOPLE_REFRESH_INTERVAL: Duration = Duration::from_secs(5);
/// How often the game is told that a line is still being typed. It takes that to hold for a
/// second of play (`MP_TYPING_LEASE`), which is a third as long in the test emulators.
const TYPING_RENEW_INTERVAL: Duration = Duration::from_millis(100);
/// How long after the game was last told to draw the chat's rows a picture of it may still
/// show them: longer than the frames an emulator is behind with the picture it keeps.
const CHAT_LINGERS: Duration = Duration::from_secs(1);
/// How many of the chat's rows are kept to scroll back through.
const HISTORY_ROWS: usize = 200;
/// How far Page Up and Page Down scroll: the rows the game shows, but for the one that says
/// how far back they are.
const SCROLL_STEP: usize = SHOWN_ROWS - 1;
/// `CHAT_SHOWN_MOST`, as a count of rows.
const SHOWN_ROWS: usize = crate::layout::len::CHAT_SHOWN_MOST;
/// The most pings kept until the minimap takes them: each of the others' latest, sent a few
/// times, is far fewer.
const PINGS_KEPT: usize = 64;
/// The characters a name's field in the game holds, before its end code.
const NAME_CHARACTERS: usize = crate::layout::len::NAME_BYTES - 1;

/// Who the players are to each other, as this bridge knows it: its own player's introduction, and
/// the names the server last listed, to put to the chat lines that follow.
pub(crate) struct People {
    name: Option<Name>,
    outfit: Option<Outfit>,
    /// An outfit chosen since joining that the roster does not show yet, and when the server
    /// was last asked for it.
    wanted: Option<(Outfit, Instant)>,
    host_password: String,
    last_introduction: Option<Instant>,
    /// Whether the server's roster has listed this player, so the introduction arrived.
    listed: bool,
    roster: Vec<RosterEntry>,
    /// When the game was last told who is here; None once that has changed.
    told_game: Option<Instant>,
    /// Whose names the game is told for now, while a picture of it is taken for a bot that
    /// is not to read the others': those have their numbers there.
    names_shown: Option<Shown>,
    /// Chat rows the game has yet to be given, and how many it has been given in all.
    rows: Vec<Row>,
    chat_count: Option<u32>,
    /// How many of the newest rows the game is to draw while nobody types, and when it is to
    /// stop.
    shown: u8,
    hide_at: Option<Instant>,
    /// How the player has the game show the chat, the minimap and the timer, and the keys for
    /// them; and the same once the player changed any of it in the recompiled game's menu, with
    /// how it was before, until the session asks.
    personal: Personal,
    personal_set: Option<(Personal, Personal)>,
    /// The recompiled game's menu, as it was last told and said of itself.
    menu: game_menu::Menu,
    /// Whether the player has been told in the game of the keys there.
    hinted: bool,
    /// While joining again: the seconds left that the game's chat was last told of.
    told_left: Option<u64>,
    /// The line the player is typing in the game.
    draft: Draft,
    /// The chat commands the linked game's mods gave, if its link speaks a version that has
    /// them, which is also the one that is told the draft's cursor and selection; none for
    /// no game, and for one of an older version. And the lines typed for the mods that the
    /// link has not yet given the game, each without its slash.
    mod_commands: Option<Vec<ModCommand>>,
    for_mods: Vec<String>,
    /// Whether the keys are the chat's and not the game's: while a line is typed, and after it
    /// until the keys that were down as it ended are let go.
    holds_keys: bool,
    /// What the game was last given to draw of the chat: the line being typed, and how many
    /// rows with whether one is; and when, as the last is given again while one is.
    told_draft: Option<[u8; ROW_BYTES]>,
    told_view: Option<(u8, bool)>,
    told_view_at: Option<Instant>,
    /// When the game was last told to draw rows of the chat, and how many.
    chat_drawn: Option<(Instant, u8)>,
    /// When the rows the game draws were last other ones: a new one written, or scrolled.
    chat_changed: Option<Instant>,
    /// The rows written to the game, and how far back the player has scrolled them.
    scroll: Scroll,
    /// Commands the player sent for their own game, and what is wrong with any that is not
    /// one, for the session to carry out or say.
    orders: Vec<Result<Order, String>>,
    /// The lines of chat heard since the session last asked, by whom, for a bot.
    heard: Vec<(Option<String>, String)>,
    /// Each time the player asked to show or hide the minimap since the session last asked:
    /// by `/map`, which is answered in the chat, or by its key, which is seen to work.
    map_toggles: Vec<MapToggle>,
    /// Each `/track` the player sent since the session last asked.
    tracks: Vec<Track>,
    /// What the session allows, as the server last said: everything until it says otherwise.
    /// Kept while the link is lost, as the server's word for when it is back.
    rules: Rules,
    /// How the game plays in the session, as the server last said, which goes to the game with
    /// the people: the game as it plays alone until the server says otherwise, as it does for
    /// a server of before.
    game_settings: GameSettings,
    /// The places others marked, as the server sent them since the session last asked.
    pings: Vec<Ping>,
    /// The game the session plays, as the server last said; kept while the link is lost, as
    /// the rules are.
    game: GameMode,
    /// The session's timer and everyone's stars, shown in the list of players and after the
    /// others' names if the player wants them; and the player's own row as the game was last
    /// told it, which the time changes once a second.
    timer: TimerShown,
    told_own_row: Option<String>,
    /// The chat whole, and who is here as it was last told, for a game that draws them itself.
    game_chat: GameChat,
    players_told: PlayersTold,
}

/// How the game is to call a player of the roster.
enum Called {
    /// Not at all: a hider in a seeker's game, who is neither seen nor listed there.
    Hidden,
    /// By their number, as a bot is told of them, while a picture is to keep their name back.
    Number(String),
    Name,
}

/// `name` with `after` after it, as "Peach 3*", the name cut short first if both would not
/// fit: the player list (`draw_list_row` in `Multiplayer/people.c`) leaves room before each
/// row's level for the widest name, and no more, so the two together take no more pixels than
/// that, nor characters than the game's field for a name holds. A name alone is as it is.
fn name_with(name: &str, after: &str) -> String {
    if after.is_empty() {
        return name.to_owned();
    }
    name_within(name, after, text::widest(b3313_protocol::MAX_NAME_LENGTH))
}

/// `name` cut short so that `after` follows it whole, the two no wider than `pixels` nor
/// longer than the game's field for a name holds characters.
pub(crate) fn name_within(name: &str, after: &str, pixels: u32) -> String {
    let mut shown: String = name
        .chars()
        .take(NAME_CHARACTERS.saturating_sub(after.len()))
        .collect();
    while !shown.is_empty() && text::width(&(shown.clone() + after)) > pixels {
        shown.pop();
    }
    shown + after
}

/// How the player asked to show or hide the minimap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MapToggle {
    Command,
    Key,
    /// Shown or hidden, as the recompiled game's menu says it.
    To(bool),
}

/// A row of the chat, and the player whose line it is of: nobody for the server's lines and
/// the bridge's own.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    text: [u8; ROW_BYTES],
    by: Option<String>,
}

/// The chat as a picture of the game may have it: the size it is drawn at, whose line each
/// row drawn is of, from the lowest up, and who types the row under them. A row is nobody's
/// while it cannot be said whose the picture has there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChatDrawn {
    pub size: ChatSize,
    pub rows: Vec<Option<String>>,
    pub typing: Option<String>,
}

/// The chat's rows as written to the game, to scroll back through while a line is typed.
#[derive(Debug, Default)]
struct Scroll {
    /// The rows, oldest first, up to `HISTORY_ROWS`.
    history: VecDeque<Row>,
    /// How many rows back from the newest the lowest shown is, and as the game was last given
    /// them: 0 is the newest, as written.
    back: usize,
    told_back: usize,
}

impl Scroll {
    fn add(&mut self, row: Row) {
        if self.history.len() == HISTORY_ROWS {
            self.history.pop_front();
        }
        self.history.push_back(row);
        // A row scrolled back to stays in its place as others arrive under it.
        if self.back > 0 {
            self.back = (self.back + 1).min(self.furthest());
        }
    }

    /// The furthest back the rows go: far enough that the oldest is the top one shown, and
    /// none at all if all of them are shown already.
    fn furthest(&self) -> usize {
        let rows = self.history.len();
        if rows > SHOWN_ROWS {
            rows - SCROLL_STEP
        } else {
            0
        }
    }

    fn page(&mut self, older: bool) {
        self.back = if older {
            (self.back + SCROLL_STEP).min(self.furthest())
        } else {
            self.back.saturating_sub(SCROLL_STEP)
        };
    }

    /// The rows the game is to show where the newest are, newest first: at the bottom a row
    /// that says how many are below, then the rows from `back` up; or, back at the newest, the
    /// newest, as they were written.
    fn shown(&self, size: ChatSize) -> Vec<Row> {
        let newest = self.history.iter().rev();
        if self.back == 0 {
            return newest.take(SHOWN_ROWS).cloned().collect();
        }
        let said = format!("- {} newer below: Page Down", self.back);
        let marker = text::rows(&said, size).into_iter().take(1);
        marker
            .map(|text| Row { text, by: None })
            .chain(newest.skip(self.back).take(SCROLL_STEP).cloned())
            .collect()
    }
}

/// What the game's keys are, said once in play: the chat's, and the minimap's.
fn keys_hint(chat_key: Option<char>, map_key: Option<char>) -> Option<String> {
    let chat = chat_key.map(|key| {
        format!(
            "Press {} to chat, or / for a command.",
            key.to_ascii_uppercase()
        )
    });
    let map =
        map_key.map(|key| format!("{} shows or hides the minimap.", key.to_ascii_uppercase()));
    match (chat, map) {
        (Some(chat), Some(map)) => Some(format!("{chat} {map}")),
        (chat, map) => chat.or(map),
    }
}

/// What a player is called where their name is kept back: by the number a bot is told for
/// them.
pub(crate) fn player_label(player: PlayerId) -> String {
    format!("Player {}", player.get())
}

/// A player in the roster, as the game is told of them.
fn person(entry: &RosterEntry) -> Person<'_> {
    Person {
        role: entry.role,
        outfit: entry.outfit,
        name: entry.name.as_str(),
    }
}

impl People {
    pub(crate) fn new(options: &Options) -> Self {
        Self {
            name: Name::new(&options.name),
            outfit: options.outfit,
            wanted: None,
            host_password: options.host_password.clone(),
            last_introduction: None,
            listed: false,
            roster: Vec::new(),
            told_game: None,
            names_shown: None,
            rows: Vec::new(),
            chat_count: None,
            shown: 0,
            hide_at: None,
            personal: Personal::of(options),
            personal_set: None,
            menu: game_menu::Menu::default(),
            hinted: false,
            told_left: None,
            draft: Draft::default(),
            mod_commands: None,
            for_mods: Vec::new(),
            holds_keys: false,
            told_draft: None,
            told_view: None,
            told_view_at: None,
            chat_drawn: None,
            chat_changed: None,
            scroll: Scroll::default(),
            orders: Vec::new(),
            heard: Vec::new(),
            map_toggles: Vec::new(),
            tracks: Vec::new(),
            rules: Rules::ALLOWED,
            game_settings: GameSettings::DEFAULT,
            pings: Vec::new(),
            game: GameMode::default(),
            timer: TimerShown::new(options.timer),
            told_own_row: None,
            game_chat: GameChat::default(),
            players_told: PlayersTold::default(),
        }
    }

    /// Says whether a game linked to the bridge draws the chat, the list of players and the
    /// names over them itself from now on, which the game's own code is then told not to.
    pub(crate) fn set_game_draws(&mut self, draws: bool) {
        if self.game_chat.set_draws(draws) {
            self.told_draft = None;
            self.told_view = None;
            // The others' names, which the game's own code draws only while the game does not.
            self.told_game = None;
            self.players_told.forget();
            // A game whose link is lost can no longer say that its menu closed.
            self.menu = game_menu::Menu::default();
        }
    }

    /// Takes in what the player did in the recompiled game's menu: a line goes where one typed
    /// in the chat does, and a setting is made so at once and kept for `take_personal`.
    pub(crate) fn take_from_menu(&mut self, did: Vec<FromGame>, connection: &mut Connection) {
        for act in did {
            match act {
                // What cannot be sent, as a line with no plain letters in it, is dropped.
                FromGame::Say(typed) => {
                    if let Some(line) = Message::new(&typed) {
                        self.route(line, connection);
                    }
                }
                FromGame::Set(change) => {
                    if let Some(now) = self
                        .personal
                        .with(change)
                        .filter(|&now| now != self.personal)
                    {
                        self.set_personal(now);
                    }
                }
                FromGame::Open(open) => self.menu.open = open,
            }
        }
    }

    fn set_personal(&mut self, now: Personal) {
        if now.minimap != self.personal.minimap {
            self.map_toggles.push(MapToggle::To(now.minimap));
        }
        if now.timer != self.personal.timer {
            self.timer.show(now.timer);
            self.told_game = None;
        }
        let before = self
            .personal_set
            .map_or(self.personal, |(_, before)| before);
        self.personal = now;
        self.personal_set = Some((now, before));
    }

    /// The player's settings, if they changed any in the recompiled game's menu since the last
    /// call, and as they were at that call: whoever keeps the settings is to be told, and the
    /// keys and the mouse read by them where those changed.
    pub(crate) const fn take_personal(&mut self) -> Option<(Personal, Personal)> {
        self.personal_set.take()
    }

    /// A game linked anew: its menu is closed until it says otherwise, whatever the one before
    /// it last said.
    pub(crate) fn game_linked_anew(&mut self) {
        self.menu = game_menu::Menu::default();
    }

    /// Whether the recompiled game's menu is open, and the keys and the mouse its own.
    pub(crate) const fn is_menu_open(&self) -> bool {
        self.menu.open
    }

    /// Notes whether the minimap is wanted now, which its key and `/map` change too, for the
    /// menu to show.
    pub(crate) fn note_minimap(&mut self, wanted: bool) {
        self.personal.minimap = wanted;
    }

    /// How the session stands, if the recompiled game's menu is told it `whole`, as that of a
    /// game linked anew is, or it changed since.
    pub(crate) fn menu_state(&mut self, whole: bool, me: PlayerId) -> Option<&game_menu::State> {
        let mine = self.roster.iter().find(|entry| entry.player == me);
        let now = game_menu::State {
            me,
            outfit: mine.map(|entry| entry.outfit),
            rules: self.rules,
            game: game_menu::game_number(&self.game),
            personal: self.personal,
            numbers: (self.roster.iter())
                .filter(|entry| !self.game.hides(me, entry.player))
                .filter_map(|entry| Some((slot_for(me, entry.player)?, entry.player)))
                .collect(),
        };
        if !whole && self.menu.told.as_ref() == Some(&now) {
            return None;
        }
        self.menu.told = Some(now);
        self.menu.told.as_ref()
    }

    /// How long the game shows the chat's rows after the newest arrived.
    fn chat_shown_for(&self) -> Duration {
        Duration::from_secs(u64::from(self.personal.chat_seconds))
    }

    /// Takes in what the linked game gives of the chat's commands: the commands its mods
    /// gave, or none if there is no game, or its link has no such frame.
    pub(crate) fn set_game_commands(&mut self, commands: Option<&[ModCommand]>) {
        if self.mod_commands.as_deref() != commands {
            self.mod_commands = commands.map(<[ModCommand]>::to_vec);
        }
    }

    /// The lines the player typed for the game's mods since the last call, without their
    /// slashes, for the link to give the game.
    pub(crate) fn take_for_mods(&mut self) -> Vec<String> {
        std::mem::take(&mut self.for_mods)
    }

    /// The frames that give a game that draws the chat and the players what is new of them
    /// (`crate::game_chat`, `crate::game_people`): everything if it is `whole`, as for one
    /// linked anew, the game's own player being `me`. `hovering` says the mouse rests on the
    /// chat.
    pub(crate) fn game_frames(
        &mut self,
        whole: bool,
        hovering: bool,
        me: PlayerId,
        now: Instant,
    ) -> Vec<Vec<u8>> {
        let view = game_chat::View {
            draft: self.draft.text().map(str::to_owned),
            hovering,
            large: self.personal.chat_size == ChatSize::Large,
            lines_most: self.personal.chat_lines,
            seconds: self.personal.chat_seconds,
            pages_back: self.game_chat.pages_back(),
            cursor: self.mod_commands.is_some().then(|| self.draft.cursor()),
        };
        let mut frames = self.game_chat.frames(whole, view);
        let players = self.game_players(me, now);
        frames.extend(self.players_told.frame(whole, players));
        frames
    }

    /// How the game is to call `entry` in the game of `me`.
    fn called(&self, me: PlayerId, entry: &RosterEntry) -> Called {
        if self.game.hides(me, entry.player) {
            return Called::Hidden;
        }
        let shown = self.names_shown.as_ref();
        if shown.is_some_and(|shown| !shown.shows(entry.name.as_str())) {
            Called::Number(player_label(entry.player))
        } else {
            Called::Name
        }
    }

    /// Everyone in the session as a game that draws the list is told of them, `me` first.
    fn game_players(&self, me: PlayerId, now: Instant) -> Players {
        let row = |entry: &RosterEntry, name: String, after: String| Listed {
            slot: slot_for(me, entry.player),
            role: entry.role,
            color: entry.outfit.cap(),
            name,
            after,
        };
        let mine = self.roster.iter().filter(|entry| entry.player == me);
        let others = self.roster.iter().filter(|entry| entry.player != me);
        let rows = (mine.map(|entry| {
            let after = self.timer.own_after(me, now);
            row(entry, entry.name.as_str().to_owned(), after)
        }))
        .chain(others.filter_map(|entry| match self.called(me, entry) {
            Called::Hidden => None,
            Called::Number(number) => Some(row(entry, number, String::new())),
            Called::Name => Some(row(
                entry,
                entry.name.as_str().to_owned(),
                self.timer.after_name(entry.player),
            )),
        }))
        .collect();
        Players { rows }
    }

    /// Notes where the others are, as the session draws them, with this player in `mine`, for
    /// the popups of a game that draws the chat.
    pub(crate) fn note_places(&mut self, others: &[travel::Other], mine: Option<(i16, u8)>) {
        let others: Vec<game_chat::Seen> = others
            .iter()
            .map(|other| game_chat::Seen {
                player: other.player,
                name: other.name.clone(),
                color: self.outfit_of(other.player).cap(),
                place: other.place,
            })
            .collect();
        self.game_chat.note_places(&others, mine);
    }

    /// The name and cap color of a player the roster lists.
    fn named(&self, player: PlayerId) -> Option<(String, [u8; 3])> {
        let entry = self.roster.iter().find(|entry| entry.player == player)?;
        Some((entry.name.as_str().to_owned(), entry.outfit.cap()))
    }

    /// Notes another player's deaths as their latest state tells them, for the popups of a
    /// game that draws the chat.
    pub(crate) fn note_vitals(&mut self, player: PlayerId, vitals: Vitals) {
        let named = self.named(player);
        self.game_chat.note_deaths(player, vitals.deaths, || named);
    }

    /// What the session allows, as the server last said.
    pub(crate) const fn rules(&self) -> Rules {
        self.rules
    }

    /// The game the session plays, as the server last said.
    pub(crate) const fn game(&self) -> &GameMode {
        &self.game
    }

    /// The places others marked that the server sent since the last call, repeats and all.
    pub(crate) fn take_pings(&mut self) -> Vec<Ping> {
        std::mem::take(&mut self.pings)
    }

    /// Each time the player asked to show or hide the minimap since the last call.
    pub(crate) fn take_map_toggles(&mut self) -> Vec<MapToggle> {
        std::mem::take(&mut self.map_toggles)
    }

    /// Each `/track` the player sent since the last call.
    pub(crate) fn take_tracks(&mut self) -> Vec<Track> {
        std::mem::take(&mut self.tracks)
    }

    /// How large the game draws the chat.
    pub(crate) const fn chat_size(&self) -> ChatSize {
        self.personal.chat_size
    }

    /// Which chat the game shows, and in what size: the ROM's, or the one a linked recompiled
    /// game draws itself, so that the pointer is looked for over the one drawn.
    pub(crate) const fn drawn_chat(&self) -> crate::pointer::Chat {
        if self.game_chat.draws() {
            crate::pointer::Chat::Game(self.personal.chat_size)
        } else {
            crate::pointer::Chat::Rom(self.personal.chat_size)
        }
    }

    /// Whether the roster lists a player other than `me` whose name `shown` leaves out, and
    /// the game may so be drawing a name a picture is not to have.
    pub(crate) fn has_names_beyond(&self, shown: &Shown, me: PlayerId) -> bool {
        let others = self.roster.iter().filter(|entry| entry.player != me);
        // A hider's name the game is not drawing at all.
        let mut drawn = others.filter(|entry| !self.game.hides(me, entry.player));
        drawn.any(|entry| !shown.shows(entry.name.as_str()))
    }

    /// The remote slots whose names a picture `shown` keeps back is to have blanked: of the
    /// players it leaves out, and of anyone the roster no longer lists, whose name the game may
    /// still have.
    pub(crate) fn slots_kept_back(&self, shown: &Shown, me: PlayerId) -> Vec<RemoteSlot> {
        let slots = (0..mailbox::REMOTE_SLOTS).filter_map(RemoteSlot::new);
        slots
            .filter(|&slot| {
                let name = player_for(me, slot).and_then(|player| self.name_of(player));
                !name.is_some_and(|name| shown.shows(name))
            })
            .collect()
    }

    /// Has the game told the names of the players `shown` has and the others' numbers, for a
    /// picture of it; with none, everyone's names again.
    pub(crate) fn show_names_of(&mut self, shown: Option<Shown>) {
        if self.names_shown != shown {
            self.names_shown = shown;
            self.told_game = None;
        }
    }

    /// Whether the game has been told the names as `show_names_of` last asked.
    pub(crate) const fn has_told_names(&self) -> bool {
        self.told_game.is_some()
    }

    /// The name the roster gives `player`, if it lists them.
    pub(crate) fn name_of(&self, player: PlayerId) -> Option<&str> {
        let entry = self.roster.iter().find(|entry| entry.player == player)?;
        Some(entry.name.as_str())
    }

    /// The outfit `player` wears: the roster's, or, if it does not list them yet, the one their
    /// number gives, which the server gives too.
    pub(crate) fn outfit_of(&self, player: PlayerId) -> Outfit {
        self.roster
            .iter()
            .find(|entry| entry.player == player)
            .map_or_else(|| Outfit::of_player(player), |entry| entry.outfit)
    }

    /// Says `words` in the game's chat, to this player alone, as the bridge's own: for what a
    /// command for their own game did.
    pub(crate) fn say_here(&mut self, words: &str) {
        self.queue_rows(
            text::rows(&format!("- {words}"), self.personal.chat_size),
            None,
        );
        self.game_chat.add(Line {
            speaker: Speaker::Bridge,
            text: words.to_owned(),
            status: false,
        });
    }

    /// Adds chat rows of a line of `by` for `show` to give the game. While the game is not
    /// ready to take them, as through a reset or with another ROM, no more are kept than
    /// scrolling back reaches.
    fn queue_rows(&mut self, rows: impl IntoIterator<Item = [u8; ROW_BYTES]>, by: Option<&str>) {
        let by = by.map(str::to_owned);
        let rows = rows.into_iter();
        self.rows.extend(rows.map(|text| Row {
            text,
            by: by.clone(),
        }));
        let over = self.rows.len().saturating_sub(HISTORY_ROWS);
        self.rows.drain(..over);
    }

    /// Whether the player sent a command for their own game that `take_orders` has not taken.
    pub(crate) fn has_orders(&self) -> bool {
        !self.orders.is_empty()
    }

    /// The commands the player sent for their own game since the last call.
    pub(crate) fn take_orders(&mut self) -> Vec<Result<Order, String>> {
        std::mem::take(&mut self.orders)
    }

    /// The lines of chat heard since the last call, by the name of who said each, or none for
    /// the server.
    pub(crate) fn take_heard(&mut self) -> Vec<(Option<String>, String)> {
        std::mem::take(&mut self.heard)
    }

    /// Sends a line the player typed, or, if it is a command for their own game, keeps it for
    /// the session: `/help` goes to the server, and has those commands said here as well.
    fn route(&mut self, line: Message, connection: &mut Connection) {
        if let Some(order) = travel::command(line.as_str()) {
            self.orders.push(order);
            return;
        }
        if line.as_str().trim().eq_ignore_ascii_case("/map") {
            self.map_toggles.push(MapToggle::Command);
            return;
        }
        if let Some(shown) = timer::shown_by(line.as_str()) {
            self.timer.show(shown);
            self.personal.timer = shown;
            self.told_game = None;
            self.say_here(if shown {
                "The timer and everyone's stars are shown in the list of players."
            } else {
                "The timer and everyone's stars are hidden."
            });
            return;
        }
        if let Some(asked) = tracking::command(line.as_str()) {
            self.tracks.push(asked);
            return;
        }
        if let Some(typed) = self.mod_command(line.as_str()) {
            self.for_mods.push(typed);
            return;
        }
        if line.as_str().trim().eq_ignore_ascii_case("/help") {
            self.say_here(travel::COMMANDS_HELP);
            let lines: Vec<String> = (self.mod_commands.iter().flatten())
                .map(|command| format!("/{}: {}", command.name, command.about))
                .collect();
            for line in lines {
                self.say_here(&line);
            }
        }
        connection.queue_say(line);
    }

    /// The line without its slash, if it is a command one of the game's mods gave and neither
    /// the bridge's nor the server's, which win over a mod's of the same name.
    fn mod_command(&self, line: &str) -> Option<String> {
        let typed = line.trim().strip_prefix('/')?;
        let name = typed.split_whitespace().next()?;
        let is_name = |known: &str| known.eq_ignore_ascii_case(name);
        let is_ours = BRIDGE_COMMANDS.iter().any(|(known, _)| is_name(known))
            || SERVER_COMMANDS
                .iter()
                .any(|command| command.names.iter().any(|known| is_name(known)));
        let is_mods = (self.mod_commands.iter().flatten()).any(|command| is_name(&command.name));
        (is_mods && !is_ours).then(|| typed.to_owned())
    }

    /// What Tab may complete to: the words of the bridge's, the server's and the mods'
    /// commands, and the players the roster lists.
    fn candidates(&self) -> Candidates {
        let bridge = BRIDGE_COMMANDS
            .iter()
            .map(|(name, about)| ((*name).to_owned(), (*about).to_owned()));
        let server = SERVER_COMMANDS.iter().flat_map(|command| {
            command
                .names
                .iter()
                .map(|name| ((*name).to_owned(), command.about.to_owned()))
        });
        let mods = (self.mod_commands.iter().flatten())
            .map(|command| (command.name.clone(), command.about.clone()));
        Candidates {
            commands: bridge.chain(server).chain(mods).collect(),
            players: (self.roster.iter())
                .map(|entry| entry.name.as_str().to_owned())
                .collect(),
        }
    }

    /// Whether the player is typing a line in the game.
    pub(crate) fn is_typing(&self) -> bool {
        self.draft.is_open()
    }

    /// Whether the keys are the chat's and not the game's just now.
    pub(crate) fn holds_keys(&self) -> bool {
        self.holds_keys
    }

    /// Whether the server's roster has listed this player.
    pub(crate) fn is_listed(&self) -> bool {
        self.listed
    }

    /// Everyone the server last listed.
    pub(crate) fn roster(&self) -> &[RosterEntry] {
        &self.roster
    }

    /// The game was started again: what it was told and shown is gone from it, and its chat
    /// ring counts from nothing, so all of that is given anew.
    pub(crate) fn game_started_again(&mut self) {
        self.told_game = None;
        self.chat_count = None;
        self.told_draft = None;
        self.told_view = None;
        self.told_view_at = None;
        self.scroll.back = 0;
        self.scroll.told_back = 0;
    }

    /// The server is gone, for now: nobody is listed, a line being typed is given up, and the
    /// game is told why the others have gone.
    pub(crate) fn lose_link(&mut self) {
        // While joining again the mods' link is not turned: the game's own code shows the
        // chat, which says why.
        self.set_game_draws(false);
        self.roster.clear();
        self.listed = false;
        self.told_game = None;
        self.wanted = None;
        self.draft.close();
        self.holds_keys = false;
        // Down to the newest rows, which say why, as the chat closes: no key is read to page
        // down with while joining again.
        self.scroll.back = 0;
        self.told_left = None;
        self.timer.forget();
        self.say_here("Connection lost.");
    }

    /// Says in the game how long the bridge will go on trying to join again: `left` seconds,
    /// in a row of its own that is written over as the time runs down, so that the count
    /// does not push the chat off the screen. The row stays shown for as long as it changes.
    pub(crate) fn tell_time_left<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        left: u64,
        now: Instant,
    ) -> io::Result<()> {
        if self.told_left == Some(left) {
            return Ok(());
        }
        let left_for = b3313_protocol::clock(std::time::Duration::from_secs(left));
        let words = format!("Joining again, {left_for} left.");
        self.game_chat.add(Line {
            speaker: Speaker::Bridge,
            text: words.clone(),
            status: true,
        });
        let said = format!("- {words}");
        let Some(row) = text::rows(&said, self.personal.chat_size)
            .into_iter()
            .next()
        else {
            return Ok(());
        };
        match (self.told_left, self.chat_count) {
            (Some(_), Some(count)) => {
                mailbox.rewrite_chat_row(count, &row)?;
                // The newest row scrolled back from is this one, as it is now.
                if let Some(newest) = self.scroll.history.back_mut() {
                    newest.text = row;
                }
                self.shown = self.shown.max(1);
                self.hide_at = Some(now + self.chat_shown_for());
            }
            // The first time, a row like any other, which `show` writes.
            _ => self.queue_rows([row], None),
        }
        self.told_left = Some(left);
        Ok(())
    }

    /// The server is joined again, as a player it has yet to be told the name of.
    pub(crate) fn rejoined(&mut self) {
        self.last_introduction = None;
        self.told_left = None;
        // Until the server says what it reads now, under the number this joining gave.
        self.timer.forget();
        self.say_here("Joined again.");
    }

    /// Takes the keys pressed for the chat in the game: they open a line, edit it, and send
    /// it. `keys` is none while the game's window does not have the keyboard. `held` says
    /// whether a key that was down as the last line ended still is, and `playing` whether the
    /// game is in play, with its chat on the screen.
    pub(crate) fn take_keys(
        &mut self,
        keys: Option<&[Key]>,
        held: bool,
        playing: bool,
        connection: &mut Connection,
        now: Instant,
    ) {
        // Said once, and where it will be seen: no manual is open beside a game.
        if playing
            && let Some(hint) = keys_hint(self.personal.chat_key, self.personal.map_key)
            && !std::mem::replace(&mut self.hinted, true)
        {
            self.say_here(&hint);
        }
        let Some(keys) = keys else {
            // The player has gone to another window. A line left open would keep the
            // controller from Mario for as long as they are away, with nobody typing it.
            self.draft.close();
            self.holds_keys = false;
            self.scroll.back = 0;
            self.game_chat.page_to_newest();
            return;
        };
        let was_open = self.draft.is_open();
        for &key in keys {
            // A line is begun only in play: before that the game shows no chat to type it in,
            // and would only seem to have stopped taking the controller.
            if !playing && !self.draft.is_open() {
                continue;
            }
            match key {
                Key::PageUp | Key::PageDown if self.game_chat.draws() => {
                    self.game_chat.page(key == Key::PageUp);
                }
                Key::PageUp | Key::PageDown => self.scroll.page(key == Key::PageUp),
                Key::Map => self.map_toggles.push(MapToggle::Key),
                Key::Tab => {
                    let candidates = self.candidates();
                    self.draft.complete(&candidates, now);
                }
                _ => {
                    if let Some(line) = self.draft.press(key, now) {
                        self.route(line, connection);
                    }
                }
            }
        }
        // Closed, the chat shows its newest rows again.
        if !self.draft.is_open() {
            self.scroll.back = 0;
            self.game_chat.page_to_newest();
        }
        // A line that ended just now still holds the keys: which of them are down is only
        // known at the next look, and the Enter that sent it is among them.
        self.holds_keys = self.draft.is_open() || was_open || held;
    }

    /// Tells the game what to draw of the chat, when that changes: the line being typed, how
    /// many rows, and whether a line is typed, which it is told again and again while one is.
    /// `hovering` says the mouse rests on the chat, which shows its rows as typing does.
    fn show_chat<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        now: Instant,
        hovering: bool,
    ) -> io::Result<()> {
        // A game that draws the chat itself has its own code draw none of it: no line being
        // typed, and no rows, though the keys are still kept from Mario while one is.
        let draws = self.game_chat.draws();
        // The line before the word that there is one, so the game never draws the last one.
        let draft = (self.draft.row(now, self.personal.chat_size))
            .filter(|_| !draws)
            .unwrap_or([TEXT_END; ROW_BYTES]);
        if self.told_draft != Some(draft) {
            mailbox.write_chat_draft(&draft)?;
            self.told_draft = Some(draft);
        }
        // While a line is typed, or the mouse rests on the chat, every row there is room for,
        // however old.
        let rows = if draws {
            0
        } else if self.draft.is_open() || hovering {
            CHAT_SHOWN_MOST
        } else {
            self.shown
        };
        // The most rows drawn of late: when fewer are drawn than a moment ago, as when the
        // mouse leaves the chat, a picture may still have the more.
        let had_more = self.chat_drawn.is_some_and(|(at, most)| {
            most > rows && now.saturating_duration_since(at) <= CHAT_LINGERS
        });
        if rows > 0 && !had_more {
            self.chat_drawn = Some((now, rows));
        }
        let view = (rows, self.holds_keys);
        let is_renewal_due = self.holds_keys
            && self
                .told_view_at
                .is_none_or(|told| now.saturating_duration_since(told) >= TYPING_RENEW_INTERVAL);
        if self.told_view != Some(view) || is_renewal_due {
            mailbox.show_chat(rows, self.holds_keys, self.personal.chat_size)?;
            self.told_view = Some(view);
            self.told_view_at = Some(now);
        }
        Ok(())
    }

    /// The chat's rows as the game draws them, if it draws any now or did a moment ago: a
    /// picture of the game is of a frame or two before, and may still have them. For as long
    /// after the rows changed, as when a line arrives and the others move up, the picture may
    /// have either, so each row is nobody's.
    pub(crate) fn chat_on_screen(&self, now: Instant) -> Option<ChatDrawn> {
        let lingers = |at: Instant| now.saturating_duration_since(at) <= CHAT_LINGERS;
        let (_, rows) = self.chat_drawn.filter(|&(drawn, _)| lingers(drawn))?;
        let shown = if self.chat_changed.is_some_and(lingers) {
            Vec::new()
        } else {
            self.scroll.shown(self.personal.chat_size)
        };
        let mut speakers = shown.into_iter().map(|row| row.by);
        Some(ChatDrawn {
            size: self.personal.chat_size,
            rows: (0..rows).map(|_| speakers.next().flatten()).collect(),
            typing: self.name.as_ref().map(|name| name.as_str().to_owned()),
        })
    }

    /// Puts the rows the player has scrolled to where the game draws the newest, when that
    /// changes, and the newest back when they scroll down to them again.
    fn show_scrolled<M: ProcessMemory>(&mut self, mailbox: &Mailbox<M>) -> io::Result<()> {
        if self.scroll.back == self.scroll.told_back {
            return Ok(());
        }
        let count = match self.chat_count {
            Some(count) => count,
            None => mailbox.chat_count()?,
        };
        self.chat_count = Some(count);
        let shown = self.scroll.shown(self.personal.chat_size);
        let rows: Vec<[u8; ROW_BYTES]> = shown.iter().map(|row| row.text).collect();
        mailbox.rewrite_chat_rows(count, &rows)?;
        self.scroll.told_back = self.scroll.back;
        Ok(())
    }

    /// Gives the game what it draws of all this: who is here, when that changes and now and
    /// then, the chat's new rows, which it shows for as long as the player chose, and the line
    /// being typed, with the rows scrolled back to. `hovering` says the mouse rests on the
    /// chat's corner of the game's window.
    pub(crate) fn show<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        me: PlayerId,
        now: Instant,
        hovering: bool,
    ) -> io::Result<()> {
        let mine = self.roster.iter().find(|entry| entry.player == me);
        // The player's own row shows the timer, which moves on once a second.
        let own_row = mine.map(|mine| self.timer.own_row(mine.name.as_str(), me, now));
        let is_due = self
            .told_game
            .is_none_or(|told| now.saturating_duration_since(told) >= PEOPLE_REFRESH_INTERVAL)
            || own_row != self.told_own_row.as_deref();
        if is_due
            && let Some(mine) = mine
            && let Some(own_row) = own_row.map(str::to_owned)
        {
            // A player whose name is kept from a picture has their number in the game, and a
            // hider in a seeker's game has nothing at all over their Mario. Nor has anyone
            // while the game draws the names itself (`crate::game_people`).
            let game_names_them = self.game_chat.draws();
            let numbers: Vec<Option<String>> = (self.roster.iter())
                .map(|entry| match self.called(me, entry) {
                    _ if game_names_them => Some(String::new()),
                    Called::Hidden => Some(String::new()),
                    Called::Number(number) => Some(number),
                    Called::Name => None,
                })
                .collect();
            // A name drawn is given the player's stars after it; one kept back, none.
            let drawn: Vec<String> = (self.roster.iter().zip(&numbers))
                .map(|(entry, number)| {
                    number.clone().unwrap_or_else(|| {
                        name_with(entry.name.as_str(), &self.timer.after_name(entry.player))
                    })
                })
                .collect();
            let others: Vec<(RemoteSlot, Person<'_>)> = (self.roster.iter().zip(&drawn))
                .filter_map(|(entry, name)| {
                    let shown = Person {
                        name,
                        ..person(entry)
                    };
                    Some((slot_for(me, entry.player)?, shown))
                })
                .collect();
            let own = Person {
                name: &own_row,
                ..person(mine)
            };
            mailbox.write_people(&own, &others, self.game_settings)?;
            self.told_game = Some(now);
            self.told_own_row = Some(own_row);
        }
        if !self.rows.is_empty() {
            let mut count = match self.chat_count {
                Some(count) => count,
                None => mailbox.chat_count()?,
            };
            self.chat_changed = Some(now);
            // Only the rows written leave the queue, and the count kept is the game's, so that
            // a write that fails part of the way loses no row and counts none twice.
            let mut written = 0;
            let mut failed = None;
            for row in &self.rows {
                match mailbox.write_chat_row(count, &row.text) {
                    Ok(next) => {
                        count = next;
                        written += 1;
                    }
                    Err(error) => {
                        failed = Some(error);
                        break;
                    }
                }
            }
            self.chat_count = Some(count);
            for row in self.rows.drain(..written) {
                self.scroll.add(row);
                self.shown = self.shown.saturating_add(1).min(self.personal.chat_lines);
            }
            if let Some(error) = failed {
                return Err(error);
            }
            self.hide_at = Some(now + self.chat_shown_for());
            // The new rows went where the newest are shown; those scrolled to go back over
            // them.
            if self.scroll.back > 0 {
                self.scroll.told_back = 0;
            }
        }
        if self.hide_at.is_some_and(|hide_at| now >= hide_at) {
            self.shown = 0;
            self.hide_at = None;
        }
        let told_back = self.scroll.told_back;
        self.show_scrolled(mailbox)?;
        if self.scroll.told_back != told_back {
            self.chat_changed = Some(now);
        }
        self.show_chat(mailbox, now, hovering)
    }

    /// Introduces this player until the server lists them, queues what they have typed, and
    /// asks for the outfit they chose until the server's roster shows it.
    pub(crate) fn send(
        &mut self,
        connection: &mut Connection,
        input: &Receiver<Input>,
        now: Instant,
    ) {
        let due = self
            .last_introduction
            .is_none_or(|sent| now.saturating_duration_since(sent) >= INTRODUCTION_INTERVAL);
        if !self.listed && due {
            connection.introduce(self.name.as_ref(), self.outfit, &self.host_password);
            self.last_introduction = Some(now);
        }
        for given in input.try_iter() {
            match given {
                // What cannot be sent, as a line with no plain letters in it, is dropped.
                Input::Say(typed) => {
                    if let Some(text) = Message::new(&typed) {
                        self.route(text, connection);
                    }
                }
                Input::Wear(outfit) => {
                    // Also what an introduction still to be heard says, so the two agree.
                    self.outfit = Some(outfit);
                    connection.wear(outfit);
                    self.wanted = Some((outfit, now));
                }
            }
        }
        // The roster is the only answer, so a lost request shows as one that is never worn;
        // but while a game is played that may dress the player in another, asked again only
        // after.
        if let Some((outfit, asked)) = self.wanted
            && self.listed
            && !self.game.dresses()
            && now.saturating_duration_since(asked) >= INTRODUCTION_INTERVAL
        {
            connection.wear(outfit);
            self.wanted = Some((outfit, now));
        }
    }

    /// Takes the roster and the chat lines the server sent, and reports them.
    pub(crate) fn receive(
        &mut self,
        me: PlayerId,
        received: &mut Received,
        events: &mut impl FnMut(Event),
    ) {
        // Before the roster, which lists the player: a bridge in the session knows its rules.
        if let Some(rules) = received.rules.take()
            && rules != self.rules
        {
            self.rules = rules;
            events(Event::Rules(rules));
        }
        // They go to the game with the people, so those are written again.
        if let Some(settings) = received.settings.take()
            && settings != self.game_settings
        {
            self.game_settings = settings;
            self.told_game = None;
            events(Event::GameSettings(settings));
        }
        // Before the roster too, whose outfits the game may have chosen.
        if let Some(mode) = received.mode.take() {
            // Whose names the game draws may have changed with it.
            if self.game.take(mode, Instant::now()) {
                self.told_game = None;
            }
        }
        if let Some(timer) = received.timer.take()
            && self.timer.take(timer, Instant::now())
        {
            self.told_game = None;
        }
        self.pings.append(&mut received.pings);
        // A session whose map is never drawn keeps none for long.
        let over = self.pings.len().saturating_sub(PINGS_KEPT);
        self.pings.drain(..over);
        if let Some(roster) = received.roster.take() {
            let mine = roster.iter().find(|entry| entry.player == me);
            self.listed = mine.is_some();
            if self.wanted.map(|(outfit, _)| outfit) == mine.map(|entry| entry.outfit) {
                self.wanted = None;
            }
            // What they wear now is what they come back in, should they have to join again:
            // under another number, the server would give them another. Not what a game has
            // them wear, as a seeker's orange, which is not theirs to keep after it.
            if let Some(mine) = mine.filter(|_| !self.game.dresses()) {
                self.outfit = Some(mine.outfit);
                // One asked for and not yet listed is the player's choice, not what was before.
                if self.wanted.is_none() {
                    events(Event::OwnOutfit(mine.outfit));
                }
            }
            self.game_chat
                .note_roster(&self.roster, &roster, Instant::now());
            self.roster.clone_from(&roster);
            self.told_game = None;
            events(Event::Roster(roster));
        }
        for line in received.said.drain(..) {
            let name = line.from.and_then(|from| {
                let entry = self.roster.iter().find(|entry| entry.player == from)?;
                Some(entry.name.as_str().to_owned())
            });
            // In the game, a player's line begins with their name, and the server's own with a
            // dash, as there is no other way there to tell them apart.
            let shown = match &name {
                Some(name) => format!("{name}: {}", line.text.as_str()),
                None => format!("- {}", line.text.as_str()),
            };
            self.queue_rows(text::rows(&shown, self.personal.chat_size), name.as_deref());
            if let Some((name, color)) = line.from.and_then(|from| self.named(from)) {
                let speaker = if line.from == Some(me) {
                    Speaker::Me { name, color }
                } else {
                    Speaker::Player { name, color }
                };
                self.game_chat.add(Line {
                    speaker,
                    text: line.text.as_str().to_owned(),
                    status: false,
                });
            } else {
                self.game_chat.server_said(line.text.as_str());
            }
            self.heard
                .push((name.clone(), line.text.as_str().to_owned()));
            // A bot that is never asked for them is no reason to keep them without end.
            if self.heard.len() > HISTORY_ROWS {
                self.heard.remove(0);
            }
            events(Event::Said {
                from: line.from,
                // A player who said something and left before the roster came has no name here.
                name: name.unwrap_or_default(),
                text: line.text.as_str().to_owned(),
            });
        }
    }
}

#[cfg(test)]
impl People {
    /// Whether the bridge said `words` in the game, as `say_here` says them, for the tests of
    /// what asks it to.
    pub(crate) fn said_here(&self, words: &str) -> bool {
        let wanted = text::rows(&format!("- {words}"), self.personal.chat_size);
        let rows: Vec<[u8; ROW_BYTES]> = self.rows.iter().map(|row| row.text).collect();
        rows.windows(wanted.len()).any(|window| window == wanted)
    }
}

#[cfg(test)]
mod tests {
    use super::{People, TYPING_RENEW_INTERVAL};
    use crate::client::Connection;
    use crate::layout;
    use crate::mailbox::Mailbox;
    use crate::mailbox::testing::{game, make_ready, raw};
    use crate::ram::N64Ram;
    use crate::session::testing::{
        CHAT_COUNT, CHAT_DRAFT, CHAT_ROWS, CHAT_SHOWN, options, text_at,
    };
    use crate::session::{Event, Input, Options};
    use crate::text::{self, ChatSize};
    use crate::typing::Key;
    use b3313_protocol::{ChatLine, GameSettings, Message, Outfit, PlayerId, RosterEntry};
    use b3313_server::{Config, StopOnDrop, serve};
    use std::io;
    use std::net::{Ipv4Addr, UdpSocket};
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    /// Mario seeks, Luigi hides and Peach seeks, as the server says.
    fn hide_and_seek() -> b3313_protocol::Mode {
        let id = |number| PlayerId::new(number).unwrap_or_else(|| unreachable!("a number"));
        b3313_protocol::Mode::HideAndSeek(b3313_protocol::HideAndSeek {
            phase: b3313_protocol::Phase::Seeking,
            seconds_left: 60,
            seekers: [id(0), id(2)].into_iter().collect(),
            hiders: [id(1)].into_iter().collect(),
        })
    }

    /// The names the game of player `me` draws over the others' Marios, by slot, as `People`
    /// is told the roster and the game played, while a game is played and after.
    fn names_drawn_by(me: u8) -> io::Result<(Vec<String>, Vec<String>, Option<Outfit>)> {
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let me = PlayerId::new(me).ok_or_else(|| io::Error::other("no such player"))?;
        let mut people = People::new(&options((Ipv4Addr::LOCALHOST, 9).into()));
        let orange = Outfit::named("orange");
        let entry = |number: u8, name: &str, outfit: Option<Outfit>| {
            let player = PlayerId::new(number)?;
            Some(RosterEntry {
                player,
                role: b3313_protocol::Role::Player,
                outfit: outfit.unwrap_or(Outfit::of_player(player)),
                name: b3313_protocol::Name::new(name)?,
            })
        };
        let roster = [
            (0, "Mario", orange),
            (1, "Luigi", None),
            (2, "Peach", orange),
        ];
        let roster: Option<Vec<RosterEntry>> = (roster.iter())
            .map(|&(number, name, outfit)| entry(number, name, outfit))
            .collect();
        let names = |process: &crate::ram::testing::FakeProcess| -> io::Result<Vec<String>> {
            let first = layout::len::MAILBOX_PEOPLE_OFFSET + layout::len::PEOPLE_NAMES_OFFSET;
            (0..2)
                .map(|slot| text_at(process, first + slot * layout::len::NAME_BYTES))
                .collect()
        };
        let mut received = crate::client::Received {
            mode: Some(Some(hide_and_seek())),
            roster: roster.clone(),
            ..Default::default()
        };
        people.receive(me, &mut received, &mut |_| {});
        people.show(&mailbox, me, Instant::now(), false)?;
        let during = names(&process)?;
        let worn = people.outfit;
        let mut received = crate::client::Received {
            mode: Some(None),
            roster,
            ..Default::default()
        };
        people.receive(me, &mut received, &mut |_| {});
        people.show(&mailbox, me, Instant::now(), false)?;
        Ok((during, names(&process)?, worn))
    }

    /// The server's game settings reach the game's mailbox with the people, as the usual ones
    /// until the server says otherwise, and the session is told of a change once.
    #[test]
    fn the_servers_game_settings_are_written_with_the_people() -> io::Result<()> {
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let me = PlayerId::new(0).ok_or_else(|| io::Error::other("no such player"))?;
        let mut people = People::new(&options((Ipv4Addr::LOCALHOST, 9).into()));
        let roster = RosterEntry {
            player: me,
            role: b3313_protocol::Role::Player,
            outfit: Outfit::of_player(me),
            name: b3313_protocol::Name::new("Mario").ok_or_else(|| io::Error::other("a name"))?,
        };
        // Read as whole words, from the last slot's role, which nobody is in.
        let at = layout::len::MAILBOX_PEOPLE_OFFSET + layout::len::PEOPLE_SETTINGS_OFFSET - 1;
        let mut events = Vec::new();
        let mut shown_after = |people: &mut People, settings: Option<GameSettings>| {
            let mut received = crate::client::Received {
                roster: Some(vec![roster.clone()]),
                settings,
                ..Default::default()
            };
            people.receive(me, &mut received, &mut |event| events.push(event));
            people.show(&mailbox, me, Instant::now(), false)?;
            raw(&process, at, 4)
        };
        assert_eq!(shown_after(&mut people, None)?, [0, 0, 0, 0]);
        let changed = GameSettings {
            stay_on_star: true,
            knockback: b3313_protocol::Knockback::Weak,
            ..GameSettings::DEFAULT
        };
        assert_eq!(shown_after(&mut people, Some(changed))?, [0, 2, 1, 0]);
        // Said again, it is no change.
        assert_eq!(shown_after(&mut people, Some(changed))?, [0, 2, 1, 0]);
        let told = events
            .iter()
            .filter(|event| matches!(event, Event::GameSettings(_)))
            .count();
        assert_eq!(told, 1);
        Ok(())
    }

    /// A seeker's game draws no name over a hider's Mario, and takes no outfit a game dresses
    /// its player in for their own; a hider's game draws everyone's names.
    #[test]
    fn a_seekers_game_draws_no_hiders_name_and_a_hiders_draws_all() -> io::Result<()> {
        let (during, after, worn) = names_drawn_by(0)?;
        assert_eq!(during, ["", "Peach"], "Luigi hides from Mario");
        assert_eq!(after, ["Luigi", "Peach"], "and is named again once it ends");
        assert_eq!(worn, None, "Mario's orange is the game's, not his own");
        let (during, _, _) = names_drawn_by(1)?;
        assert_eq!(
            during,
            ["Mario", "Peach"],
            "a hider sees the seekers' names"
        );
        Ok(())
    }

    /// A linked game that draws the players is told who is here, its own player first and a
    /// hider left out of a seeker's list, and again only when that changes; meanwhile the
    /// game's own code is given no names to draw, and has them back once the game stops.
    #[test]
    fn a_game_that_draws_the_players_is_told_them_and_its_own_code_draws_no_names() -> io::Result<()>
    {
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let me = PlayerId::new(0).ok_or_else(|| io::Error::other("no player 0"))?;
        let mut people = People::new(&options((Ipv4Addr::LOCALHOST, 9).into()));
        let entry = |number: u8, name: &str, role| {
            let player = PlayerId::new(number)?;
            Some(RosterEntry {
                player,
                role,
                outfit: Outfit::of_player(player),
                name: b3313_protocol::Name::new(name)?,
            })
        };
        let roster: Option<Vec<RosterEntry>> = [
            entry(0, "Mario", b3313_protocol::Role::Player),
            entry(1, "Luigi", b3313_protocol::Role::Player),
            entry(2, "Peach", b3313_protocol::Role::Host),
        ]
        .into_iter()
        .collect();
        let mut received = crate::client::Received {
            mode: Some(Some(hide_and_seek())),
            roster,
            ..Default::default()
        };
        people.receive(me, &mut received, &mut |_| {});
        let names = |process: &crate::ram::testing::FakeProcess| -> io::Result<Vec<String>> {
            let first = layout::len::MAILBOX_PEOPLE_OFFSET + layout::len::PEOPLE_NAMES_OFFSET;
            (0..2)
                .map(|slot| text_at(process, first + slot * layout::len::NAME_BYTES))
                .collect()
        };
        let now = Instant::now();

        people.set_game_draws(true);
        people.show(&mailbox, me, now, false)?;
        assert_eq!(
            names(&process)?,
            ["", ""],
            "the game draws the names itself"
        );
        let frames = people.game_frames(true, false, me, now);
        // Mario as the game's own (255), then Peach in slot 1 as the host (2); Luigi hides.
        let mut players = vec![7, 0, 255, 0];
        players.extend_from_slice(&Outfit::of_player(me).cap());
        players.extend_from_slice(b"\x05Mario\x00\x01\x02");
        let peach = PlayerId::new(2).ok_or_else(|| io::Error::other("no player 2"))?;
        players.extend_from_slice(&Outfit::of_player(peach).cap());
        players.extend_from_slice(b"\x05Peach\x00");
        assert_eq!(frames.last(), Some(&players));
        let again = people.game_frames(false, false, me, now);
        assert!(
            !again.iter().any(|frame| frame.first() == Some(&7)),
            "nothing changed, so nothing is told: {again:?}"
        );

        people.set_game_draws(false);
        people.show(&mailbox, me, now, false)?;
        assert_eq!(
            names(&process)?,
            ["", "Peach"],
            "the game's own code names Peach again"
        );
        Ok(())
    }

    /// The player's own outfit is told as the roster lists it, so that one chosen by /color in
    /// the game is kept for the next session; not while a game may dress them in another, nor
    /// while one asked for is still to be listed, when the list still shows the one before.
    #[test]
    fn the_own_outfit_is_told_only_while_no_game_dresses_and_none_is_asked_for() -> io::Result<()> {
        let me = PlayerId::new(0).ok_or_else(|| io::Error::other("no player"))?;
        let (Some(green), Some(orange), Some(pink), Some(name)) = (
            Outfit::named("green"),
            Outfit::named("orange"),
            Outfit::named("pink"),
            b3313_protocol::Name::new("Mario"),
        ) else {
            unreachable!("the test's outfits and name");
        };
        let mut people = People::new(&options((Ipv4Addr::LOCALHOST, 9).into()));
        let told = |people: &mut People, mode, outfit| {
            let entry = RosterEntry {
                player: me,
                role: b3313_protocol::Role::Player,
                outfit,
                name: name.clone(),
            };
            let mut received = crate::client::Received {
                mode,
                roster: Some(vec![entry]),
                ..Default::default()
            };
            let mut own = Vec::new();
            people.receive(me, &mut received, &mut |event| {
                if let super::Event::OwnOutfit(outfit) = event {
                    own.push(outfit);
                }
            });
            own
        };
        assert_eq!(told(&mut people, None, green), [green], "/color green");
        let seeking = Some(Some(hide_and_seek()));
        assert_eq!(told(&mut people, seeking, orange), [], "a seeker's orange");
        assert_eq!(
            told(&mut people, Some(None), green),
            [green],
            "the game over"
        );
        people.wanted = Some((pink, Instant::now()));
        assert_eq!(told(&mut people, None, green), [], "pink asked for");
        assert_eq!(told(&mut people, None, pink), [pink], "and listed");
        Ok(())
    }

    /// The others' names are given to the game as they are, a long one whole to the game's
    /// field; a hider's name, kept from a seeker, is not given at all. Their health is not
    /// part of it, whatever their bridges tell.
    #[test]
    fn the_others_names_are_given_plain_and_a_hider_is_kept_from_a_seeker() -> io::Result<()> {
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let id = |number| PlayerId::new(number).ok_or_else(|| io::Error::other("no player"));
        let mut people = People::new(&options((Ipv4Addr::LOCALHOST, 9).into()));
        let roster: Option<Vec<RosterEntry>> =
            [(0, "Mario"), (1, "Luigi"), (2, "PrincessPeachToo")]
                .into_iter()
                .map(|(number, name)| {
                    let player = PlayerId::new(number)?;
                    Some(RosterEntry {
                        player,
                        role: b3313_protocol::Role::Player,
                        outfit: Outfit::of_player(player),
                        name: b3313_protocol::Name::new(name)?,
                    })
                })
                .collect();
        let health = |wedges| b3313_protocol::Vitals {
            health: Some(wedges),
            deaths: 0,
        };
        people.note_vitals(id(1)?, health(6));
        people.note_vitals(id(2)?, health(8));
        people.note_vitals(id(1)?, health(2));
        let names = || -> io::Result<Vec<String>> {
            let first = layout::len::MAILBOX_PEOPLE_OFFSET + layout::len::PEOPLE_NAMES_OFFSET;
            (0..2)
                .map(|slot| text_at(&process, first + slot * layout::len::NAME_BYTES))
                .collect()
        };
        let mut received = crate::client::Received {
            roster: roster.clone(),
            ..Default::default()
        };
        people.receive(id(0)?, &mut received, &mut |_| {});
        people.show(&mailbox, id(0)?, Instant::now(), false)?;
        assert_eq!(names()?, ["Luigi", "PrincessPeachToo"]);
        let mut received = crate::client::Received {
            mode: Some(Some(hide_and_seek())),
            roster,
            ..Default::default()
        };
        people.receive(id(0)?, &mut received, &mut |_| {});
        people.show(&mailbox, id(0)?, Instant::now(), false)?;
        assert_eq!(names()?, ["", "PrincessPeachToo"], "Luigi hides from Mario");
        Ok(())
    }

    /// The timer the server sent is the player's own row of the list, counting on as seconds
    /// pass, and the others' stars follow their names; `/timer hide` takes
    /// both away, and `/timer show` brings them back.
    #[test]
    fn the_timer_is_the_own_row_and_stars_follow_the_others_names() -> io::Result<()> {
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let id = |number| PlayerId::new(number).ok_or_else(|| io::Error::other("no player"));
        let mut people = People::new(&options((Ipv4Addr::LOCALHOST, 9).into()));
        let roster: Option<Vec<RosterEntry>> = [(0, "Mario"), (1, "Luigi")]
            .into_iter()
            .map(|(number, name)| {
                let player = PlayerId::new(number)?;
                Some(RosterEntry {
                    player,
                    role: b3313_protocol::Role::Player,
                    outfit: Outfit::of_player(player),
                    name: b3313_protocol::Name::new(name)?,
                })
            })
            .collect();
        let mut collected = [0; b3313_protocol::SESSION_SIZE];
        collected[1] = 2;
        let mut received = crate::client::Received {
            roster: roster.clone(),
            timer: Some(b3313_protocol::Timer {
                running: true,
                counted: Duration::from_secs(65),
                stars: collected,
            }),
            ..Default::default()
        };
        people.receive(id(0)?, &mut received, &mut |_| {});
        // After the timer arrived, which it counts on from.
        let start = Instant::now();
        let people_at = layout::len::MAILBOX_PEOPLE_OFFSET;
        let own = || text_at(&process, people_at + layout::len::PEOPLE_LOCAL_NAME_OFFSET);
        let luigi = || text_at(&process, people_at + layout::len::PEOPLE_NAMES_OFFSET);
        people.show(&mailbox, id(0)?, start, false)?;
        assert_eq!(own()?, "Mario 1:05");
        assert_eq!(luigi()?, "Luigi 2*");
        // A second on, the row is written anew, before the names' usual refresh.
        people.show(&mailbox, id(0)?, start + Duration::from_secs(1), false)?;
        assert_eq!(own()?, "Mario 1:06");
        // Hidden, as `/timer hide` hides it.
        people.timer.show(false);
        people.show(&mailbox, id(0)?, start + Duration::from_secs(2), false)?;
        assert_eq!((own()?, luigi()?), ("Mario".to_owned(), "Luigi".to_owned()));
        people.timer.show(true);
        // Joined again, nothing of before is shown until the server says: the stars were by
        // the numbers of then, and the time went on unheard.
        people.lose_link();
        people.rejoined();
        let mut joined_again = crate::client::Received {
            roster,
            ..Default::default()
        };
        people.receive(id(0)?, &mut joined_again, &mut |_| {});
        people.show(&mailbox, id(0)?, start + Duration::from_secs(3), false)?;
        assert_eq!((own()?, luigi()?), ("Mario".to_owned(), "Luigi".to_owned()));
        Ok(())
    }

    /// A name with nothing after it is as it is; with stars after it, a long name is cut short
    /// to make room: wide letters to the player list's room, narrow ones to the game's field.
    #[test]
    fn a_long_name_is_cut_to_make_room_for_what_follows_it() {
        assert_eq!(super::name_with("Luigi", ""), "Luigi");
        assert_eq!(super::name_with("Luigi", " 5*"), "Luigi 5*");
        assert_eq!(
            super::name_with(&"M".repeat(16), " 12*"),
            format!("{} 12*", "M".repeat(12))
        );
        assert_eq!(
            super::name_with(&"i".repeat(16), " 12*"),
            format!("{} 12*", "i".repeat(15))
        );
    }

    /// The player's side of a session with no game: what `run` does with names and outfits,
    /// against a real server, until `done` says the roster and the state are as wanted.
    fn play_until(
        people: &mut People,
        connection: &mut Connection,
        input: &mpsc::Receiver<Input>,
        done: impl Fn(&People, &[RosterEntry]) -> bool,
    ) -> io::Result<bool> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut roster = Vec::new();
        while Instant::now() < deadline {
            people.send(connection, input, Instant::now());
            let mut received = connection.poll(Instant::now() + Duration::from_millis(33))?;
            people.receive(connection.player(), &mut received, &mut |event| {
                if let super::Event::Roster(listed) = event {
                    roster = listed;
                }
            });
            if done(people, &roster) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    #[test]
    fn an_outfit_chosen_in_a_session_is_asked_for_until_the_roster_shows_it() -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
            let _stopping = StopOnDrop(&stop);
            let options = Options {
                rom: Vec::new(),
                pid: 0,
                server,
                server_name: None,
                server_key: None,
                password: String::new(),
                name: "Luigi".to_owned(),
                outfit: Outfit::named("green"),
                host_password: String::new(),
                chat_key: None,
                chat_seconds: 8,
                chat_lines: 6,
                chat_on_hover: false,
                chat_size: ChatSize::Normal,
                minimap: true,
                map_key: None,
                timer: true,
                bot_port: None,
                save: None,
                mod_link: None,
            };
            let mut people = People::new(&options);
            let mut connection = Connection::join(server, "", 0)?;
            let me = connection.player();
            let (choose, input) = mpsc::channel();
            let wears = |roster: &[RosterEntry], name: &str| {
                let mine = roster.iter().find(|entry| entry.player == me);
                mine.map(|entry| entry.outfit) == Outfit::named(name)
            };

            // He comes in the green he chose before joining.
            let came = play_until(&mut people, &mut connection, &input, |_, roster| {
                wears(roster, "green")
            })?;
            assert!(came);

            // A choice made now is worn, and once it is, no longer asked for.
            let gold = Outfit::named("gold").ok_or_else(|| io::Error::other("no gold"))?;
            choose
                .send(Input::Wear(gold))
                .map_err(|_| io::Error::other("the session's input closed"))?;
            let changed = play_until(&mut people, &mut connection, &input, |people, roster| {
                wears(roster, "gold") && people.wanted.is_none()
            })?;
            assert!(changed);
            Ok(())
        })
    }

    #[test]
    fn the_game_shows_chat_for_as_long_as_the_player_chose_and_no_longer() -> io::Result<()> {
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let server = (Ipv4Addr::LOCALHOST, 9).into();
        let chosen = Options {
            chat_seconds: 20,
            ..options(server)
        };
        let mut people = People::new(&chosen);
        let me = PlayerId::new(0).ok_or_else(|| io::Error::other("no player 0"))?;
        let start = Instant::now();
        let shown = || Ok::<_, io::Error>(raw(&process, CHAT_SHOWN, 4)?.first().copied());

        assert_eq!(people.chat_on_screen(start), None, "nothing said yet");
        people.queue_rows(text::rows("Luigi: hello", ChatSize::Normal), Some("Luigi"));
        people.show(&mailbox, me, start, false)?;
        assert_eq!(shown()?, Some(1));
        // A picture taken as the row arrives may be of before it: the row is nobody's yet.
        let whose = |people: &People, at| people.chat_on_screen(at).map(|chat| chat.rows);
        assert_eq!(whose(&people, start), Some(vec![None]));
        let settled = start + Duration::from_secs(2);
        people.show(&mailbox, me, settled, false)?;
        assert_eq!(
            whose(&people, settled),
            Some(vec![Some("Luigi".to_owned())])
        );
        people.show(&mailbox, me, start + Duration::from_secs(19), false)?;
        assert_eq!(shown()?, Some(1));
        let hidden = start + Duration::from_secs(20);
        people.show(&mailbox, me, hidden, false)?;
        assert_eq!(shown()?, Some(0));
        // A picture taken as the row goes may still have it, and one a while after cannot.
        let last = people.chat_on_screen(hidden);
        assert_eq!(last.map(|chat| chat.rows.len()), Some(1));
        let after = hidden + Duration::from_secs(3);
        assert_eq!(people.chat_on_screen(after), None);
        // The mouse on the chat shows it again, all there is room for, for as long as it rests
        // there.
        let later = start + Duration::from_secs(30);
        people.show(&mailbox, me, later, true)?;
        assert_eq!(shown()?, Some(6));
        people.show(&mailbox, me, later, false)?;
        assert_eq!(shown()?, Some(0));
        Ok(())
    }

    #[test]
    fn rows_waiting_for_a_game_not_ready_are_kept_no_further_back_than_scrolling_reaches() {
        let server = (Ipv4Addr::LOCALHOST, 9).into();
        let mut people = People::new(&options(server));
        for n in 0..300 {
            people.say_here(&format!("line {n}"));
        }
        assert_eq!(people.rows.len(), super::HISTORY_ROWS);
        let newest = text::rows("- line 299", ChatSize::Normal);
        assert_eq!(people.rows.last().map(|row| &row.text), newest.last());
    }

    #[test]
    fn the_game_shows_no_more_rows_at_once_than_the_player_chose() -> io::Result<()> {
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let server = (Ipv4Addr::LOCALHOST, 9).into();
        let chosen = Options {
            chat_lines: 2,
            ..options(server)
        };
        let mut people = People::new(&chosen);
        let me = PlayerId::new(0).ok_or_else(|| io::Error::other("no player 0"))?;
        let now = Instant::now();
        let shown = || Ok::<_, io::Error>(raw(&process, CHAT_SHOWN, 4)?.first().copied());

        for line in ["Luigi: one", "Luigi: two", "Luigi: three"] {
            people.queue_rows(text::rows(line, ChatSize::Normal), Some("Luigi"));
        }
        people.say_here("and one of the bridge's own");
        people.show(&mailbox, me, now, false)?;
        assert_eq!(shown()?, Some(2));
        // Whose each row drawn is, from the lowest up.
        let settled = now + Duration::from_secs(2);
        people.show(&mailbox, me, settled, false)?;
        let drawn = people.chat_on_screen(settled);
        assert_eq!(
            drawn.map(|chat| chat.rows),
            Some(vec![None, Some("Luigi".to_owned())])
        );
        // The mouse on the chat, as opening it, still shows all there is room for.
        people.show(&mailbox, me, now, true)?;
        assert_eq!(shown()?, Some(6));
        Ok(())
    }

    #[test]
    fn rows_a_failed_write_kept_from_the_game_are_written_next_time_after_the_others()
    -> io::Result<()> {
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut people = People::new(&options((Ipv4Addr::LOCALHOST, 9).into()));
        let me = PlayerId::new(0).ok_or_else(|| io::Error::other("no player 0"))?;
        let lines = ["Luigi: one", "Luigi: two", "Luigi: three"];
        for line in lines {
            people.queue_rows(text::rows(line, ChatSize::Normal), Some("Luigi"));
        }
        let chat_count = || -> io::Result<u32> {
            let bytes = raw(&process, CHAT_COUNT, 4)?;
            let word = <[u8; 4]>::try_from(bytes.as_slice()).map_err(io::Error::other)?;
            Ok(u32::from_be_bytes(word))
        };
        let first = chat_count()?;
        let slot = |count: u32| -> usize {
            let rows = u32::try_from(layout::len::CHAT_ROWS).unwrap_or(u32::MAX);
            CHAT_ROWS + usize::try_from(count % rows).unwrap_or(0) * text::ROW_BYTES
        };
        // The second row's place in the ring cannot be written, for now.
        process.freed.set(Some(crate::ram::Region {
            address: process.start + crate::mailbox::testing::MAILBOX_OFFSET + slot(first + 1),
            size: text::ROW_BYTES,
        }));
        assert!(people.show(&mailbox, me, Instant::now(), false).is_err());
        process.freed.set(None);
        people.show(&mailbox, me, Instant::now(), false)?;

        assert_eq!(
            chat_count()?,
            first.wrapping_add(3),
            "every row is counted once"
        );
        for (index, line) in (0..).zip(lines) {
            assert_eq!(text_at(&process, slot(first + index))?, line);
        }
        Ok(())
    }

    #[test]
    fn page_up_scrolls_the_open_chat_back_and_it_comes_back_down_as_it_closes() -> io::Result<()> {
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let server = (Ipv4Addr::LOCALHOST, 9).into();
        let mut people = People::new(&options(server));
        let me = PlayerId::new(0).ok_or_else(|| io::Error::other("no player 0"))?;
        let now = Instant::now();
        for line in 1..=12 {
            people.say_here(&format!("line {line}"));
        }
        people.show(&mailbox, me, now, false)?;
        // The newest rows, newest at the bottom.
        let shown_rows = |count: u32| -> io::Result<Vec<String>> {
            (1..=6)
                .map(|back| {
                    let slot = usize::try_from((count - back) % 8).unwrap_or(0);
                    text_at(&process, CHAT_ROWS + slot * text::ROW_BYTES)
                })
                .collect()
        };
        assert_eq!(
            shown_rows(12)?.first().map(String::as_str),
            Some("- line 12")
        );

        people.draft.press(Key::Chat, now);
        people.scroll.page(true);
        people.show(&mailbox, me, now, false)?;
        assert_eq!(
            shown_rows(12)?,
            [
                "- 5 newer below: Page Down",
                "- line 7",
                "- line 6",
                "- line 5",
                "- line 4",
                "- line 3"
            ]
        );
        // As far back as the first line, and no further.
        people.scroll.page(true);
        people.scroll.page(true);
        people.show(&mailbox, me, now, false)?;
        assert_eq!(shown_rows(12)?.last().map(String::as_str), Some("- line 1"));

        // A line arriving meanwhile goes under, and what was scrolled to stays.
        people.say_here("line 13");
        people.show(&mailbox, me, now, false)?;
        assert_eq!(shown_rows(13)?.last().map(String::as_str), Some("- line 1"));
        assert_eq!(
            shown_rows(13)?.first().map(String::as_str),
            Some("- 8 newer below: Page Down")
        );

        // Closed, the newest are where they were.
        people.draft.close();
        people.scroll.back = 0;
        people.show(&mailbox, me, now, false)?;
        assert_eq!(
            shown_rows(13)?.first().map(String::as_str),
            Some("- line 13")
        );
        assert_eq!(shown_rows(13)?.last().map(String::as_str), Some("- line 8"));
        Ok(())
    }

    #[test]
    fn the_hint_names_the_chats_key_and_the_minimaps_whichever_there_are() {
        let hint = |chat, map| super::keys_hint(chat, map);
        assert_eq!(
            hint(Some('t'), Some('m')).as_deref(),
            Some("Press T to chat, or / for a command. M shows or hides the minimap.")
        );
        assert_eq!(
            hint(None, Some('m')).as_deref(),
            Some("M shows or hides the minimap.")
        );
        assert_eq!(
            hint(Some('t'), None).as_deref(),
            Some("Press T to chat, or / for a command.")
        );
        assert_eq!(hint(None, None), None);
    }

    #[test]
    fn a_command_for_the_players_own_game_is_kept_and_large_text_is_told_to_the_game()
    -> io::Result<()> {
        use crate::game_menu::{Change, FromGame, SET_MINIMAP};
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let server = (Ipv4Addr::LOCALHOST, 9).into();
        let large = Options {
            chat_size: ChatSize::Large,
            ..options(server)
        };
        let mut people = People::new(&large);
        let me = PlayerId::new(0).ok_or_else(|| io::Error::other("no player 0"))?;
        let (typed, input) = mpsc::channel();
        typed
            .send(Input::Say("/warp 9 2".into()))
            .map_err(|_| io::Error::other("closed"))?;
        typed
            .send(Input::Say("/warp nowhere".into()))
            .map_err(|_| io::Error::other("closed"))?;
        typed
            .send(Input::Say("/MAP".into()))
            .map_err(|_| io::Error::other("closed"))?;
        typed
            .send(Input::Say("/track Luigi".into()))
            .map_err(|_| io::Error::other("closed"))?;
        typed
            .send(Input::Say("/timer hide".into()))
            .map_err(|_| io::Error::other("closed"))?;
        // No server is joined here: a line for one would need a connection, which `send` is
        // given only to queue it. The commands never reach it.
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            let address = socket.local_addr()?;
            scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
            let _stopping = StopOnDrop(&stop);
            let mut connection = Connection::join(address, "", 0)?;
            people.send(&mut connection, &input, Instant::now());
            let orders = people.take_orders();
            assert_eq!(
                orders.first(),
                Some(&Ok(crate::travel::Order::Warp {
                    level: 9,
                    area: Some(2)
                }))
            );
            assert!(matches!(orders.get(1), Some(Err(_))));
            assert_eq!(
                people.take_tracks(),
                [crate::tracking::Track::Player("Luigi".to_owned())]
            );
            assert!(people.said_here("The timer and everyone's stars are hidden."));
            // The minimap's command and key are kept for the minimap, in play only.
            people.take_keys(
                Some(&[Key::Map]),
                false,
                false,
                &mut connection,
                Instant::now(),
            );
            people.take_keys(
                Some(&[Key::Map]),
                false,
                true,
                &mut connection,
                Instant::now(),
            );
            assert_eq!(
                people.take_map_toggles(),
                [super::MapToggle::Command, super::MapToggle::Key]
            );
            // The same from the recompiled game's menu, whose settings are kept for whoever
            // keeps the player's once, and only when one changed.
            let hidden = Change {
                setting: SET_MINIMAP,
                value: 0,
            };
            people.take_from_menu(
                vec![
                    FromGame::Open(true),
                    FromGame::Say("/track Luigi".to_owned()),
                    FromGame::Set(hidden),
                    FromGame::Set(hidden),
                ],
                &mut connection,
            );
            assert!(people.is_menu_open());
            assert_eq!(people.take_tracks().len(), 1);
            assert_eq!(people.take_map_toggles(), [super::MapToggle::To(false)]);
            assert_eq!(
                (people.take_personal()).map(|(now, before)| (now.minimap, before.minimap)),
                Some((false, true))
            );
            assert_eq!(people.take_personal(), None);
            Ok::<_, io::Error>(())
        })?;
        people.draft.press(Key::Chat, Instant::now());
        people.show(&mailbox, me, Instant::now(), false)?;
        assert_eq!(raw(&process, CHAT_SHOWN, 4)?.get(2), Some(&1));
        Ok(())
    }

    #[test]
    fn a_mods_command_is_found_unless_the_bridge_or_server_has_the_word() {
        use crate::mod_link::ModCommand;
        let mut people = People::new(&options((Ipv4Addr::LOCALHOST, 9).into()));
        let command = |name: &str, about: &str| ModCommand {
            name: name.to_owned(),
            about: about.to_owned(),
        };
        people.set_game_commands(Some(&[
            command("score", "shows [all|mine]"),
            command("Warp", "the mod's own"),
            command("list", "the mod's own"),
        ]));
        assert_eq!(people.mod_command("/score 3").as_deref(), Some("score 3"));
        assert_eq!(people.mod_command(" /SCORE ").as_deref(), Some("SCORE"));
        // The bridge's and the server's words win, aliases too, and what is no command.
        for line in ["/warp 9", "/list", "/timer", "/nope", "score 3", "/", ""] {
            assert_eq!(people.mod_command(line), None, "{line}");
        }
        let candidates = people.candidates();
        let has = |name: &str| candidates.commands.iter().any(|(each, _)| each == name);
        assert!(has("warp") && has("colour") && has("score"));
        // Without the game, a mod's command is none.
        people.set_game_commands(None);
        assert_eq!(people.mod_command("/score 3"), None);
    }

    #[test]
    fn the_cursor_is_told_only_to_a_game_whose_link_has_it() -> io::Result<()> {
        let mut people = People::new(&options((Ipv4Addr::LOCALHOST, 9).into()));
        let me = PlayerId::new(0).ok_or_else(|| io::Error::other("no player 0"))?;
        let now = Instant::now();
        people.draft.press(Key::Chat, now);
        for letter in ['a', 'b'] {
            people.draft.press(Key::Character(letter), now);
        }
        let left = Key::Move {
            to: crate::typing::Reach::Left,
            select: false,
        };
        people.draft.press(left, now);
        let view = |people: &mut People, whole: bool| {
            let frames = people.game_frames(whole, false, me, now);
            frames
                .into_iter()
                .find(|frame| frame.first() == Some(&5))
                .and_then(|frame| frame.get(6..).map(<[u8]>::to_vec))
        };
        // Version 3: the line alone, as the released game reads it.
        assert_eq!(view(&mut people, true), Some(b"ab".to_vec()));
        people.set_game_commands(Some(&[]));
        assert_eq!(view(&mut people, false), Some(vec![1, 1, b'a', b'b']));
        people.draft.press(Key::SelectAll, now);
        assert_eq!(view(&mut people, false), Some(vec![2, 0, b'a', b'b']));
        people.draft.close();
        assert_eq!(view(&mut people, false), Some(vec![0, 0]));
        Ok(())
    }

    /// Where the game keeps the rows shown, as an address, to write there as the game does.
    const CHAT_SHOWN_ADDRESS: u32 =
        layout::MAILBOX_ADDR + layout::MAILBOX_CHAT_OFFSET + layout::CHAT_SHOWN_OFFSET;

    #[test]
    fn a_line_typed_in_the_game_is_drawn_there_and_reaches_the_chat() -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
            let _stopping = StopOnDrop(&stop);
            let process = game();
            make_ready(&process)?;
            let mailbox = Mailbox::new(N64Ram::new(&process, 0));
            let mut people = People::new(&options(server));
            let mut connection = Connection::join(server, "", 0)?;
            let me = connection.player();
            let now = Instant::now();
            let view = || raw(&process, CHAT_SHOWN, 4);

            // Before the game is in play there is no chat to type into: the key does nothing.
            people.take_keys(Some(&[Key::Chat]), false, false, &mut connection, now);
            people.show(&mailbox, me, now, false)?;
            assert_eq!(view()?.get(1), Some(&0));

            // In play, it opens the chat: the game draws a box, with the line under every
            // row it has, and keeps the keys from Mario.
            people.take_keys(Some(&[Key::Chat]), false, true, &mut connection, now);
            people.show(&mailbox, me, now, false)?;
            assert_eq!(view()?, [6, 30, 0, 0]);
            assert_eq!(text_at(&process, CHAT_DRAFT)?, "> _");

            // The player turns to another window: the line is given up, and Mario has the
            // controller back, as nobody is typing.
            people.take_keys(None, false, true, &mut connection, now);
            people.show(&mailbox, me, now, false)?;
            assert_eq!(text_at(&process, CHAT_DRAFT)?, "");
            assert_eq!(view()?.get(1), Some(&0));

            people.take_keys(Some(&[Key::Chat]), false, true, &mut connection, now);
            let typed = [Key::Character('h'), Key::Character('i')];
            people.take_keys(Some(&typed), false, true, &mut connection, now);
            people.show(&mailbox, me, now, false)?;
            assert_eq!(text_at(&process, CHAT_DRAFT)?, "> hi_");

            // Enter sends it. The box goes at once, but Enter is still down, and is the
            // game's Start button: the game is shown no key until it is let go.
            people.take_keys(Some(&[Key::Enter]), false, true, &mut connection, now);
            people.show(&mailbox, me, now, false)?;
            assert_eq!(text_at(&process, CHAT_DRAFT)?, "");
            assert_eq!(view()?.get(1), Some(&30));
            people.take_keys(Some(&[]), true, true, &mut connection, now);
            people.show(&mailbox, me, now, false)?;
            assert_eq!(view()?.get(1), Some(&30));
            people.take_keys(Some(&[]), false, true, &mut connection, now);
            people.show(&mailbox, me, now, false)?;
            assert_eq!(view()?.get(1), Some(&0));

            // And the line comes back from the server as chat, as one typed anywhere does.
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut heard = Vec::new();
            while heard.is_empty() && Instant::now() < deadline {
                people.send(&mut connection, &mpsc::channel().1, Instant::now());
                connection.send_says();
                let mut received = connection.poll(Instant::now() + Duration::from_millis(33))?;
                // From a player: the server's own line that this one joined is not it.
                people.receive(me, &mut received, &mut |event| {
                    if let Event::Said {
                        from: Some(_),
                        text,
                        ..
                    } = event
                    {
                        heard.push(text);
                    }
                });
            }
            assert_eq!(heard, ["hi"]);
            Ok(())
        })
    }

    #[test]
    fn the_game_is_told_a_line_is_being_typed_for_as_long_as_one_is() -> io::Result<()> {
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let server = (Ipv4Addr::LOCALHOST, 9).into();
        let mut people = People::new(&options(server));
        let me = PlayerId::new(0).ok_or_else(|| io::Error::other("no player 0"))?;
        let start = Instant::now();
        // Opened without a connection to say it through: `take_keys` would want one.
        people.draft.press(Key::Chat, start);
        people.holds_keys = true;
        people.show(&mailbox, me, start, false)?;
        let ram = N64Ram::new(&process, 0);

        // The game counts it down as it runs; it is put back before it runs out, and not
        // at every turn of the bridge's loop.
        ram.write(CHAT_SHOWN_ADDRESS, &[6, 5, 0, 0])?;
        people.show(&mailbox, me, start + Duration::from_millis(1), false)?;
        assert_eq!(raw(&process, CHAT_SHOWN, 4)?.get(1), Some(&5));
        people.show(&mailbox, me, start + TYPING_RENEW_INTERVAL, false)?;
        assert_eq!(raw(&process, CHAT_SHOWN, 4)?.get(1), Some(&30));
        Ok(())
    }

    /// A line of chat as the server sends it, from `from` or from the server itself.
    fn said(id: u16, from: Option<PlayerId>, words: &str) -> io::Result<ChatLine> {
        let text = Message::new(words).ok_or_else(|| io::Error::other("not a line"))?;
        Ok(ChatLine { id, from, text })
    }

    #[test]
    fn a_game_that_draws_the_chat_is_shown_none_of_it_and_still_kept_from_mario_while_a_line_is_typed()
    -> io::Result<()> {
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut people = People::new(&options((Ipv4Addr::LOCALHOST, 9).into()));
        let me = PlayerId::new(0).ok_or_else(|| io::Error::other("no player 0"))?;
        let start = Instant::now();
        people.set_game_draws(true);
        people.draft.press(Key::Chat, start);
        people.holds_keys = true;
        for letter in ['h', 'i'] {
            people.draft.press(Key::Character(letter), start);
        }
        let mut received = crate::client::Received {
            said: vec![said(1, None, "The server says hello")?],
            ..Default::default()
        };
        people.receive(me, &mut received, &mut |_| {});

        people.show(&mailbox, me, start, false)?;
        assert_eq!(
            raw(&process, CHAT_SHOWN, 4)?,
            [0, 30, 0, 0],
            "no rows, yet the keys are kept from Mario"
        );
        assert_eq!(text_at(&process, CHAT_DRAFT)?, "", "and no line typed");

        // The link lost, the game's own code draws the rows and the line again.
        people.set_game_draws(false);
        people.show(&mailbox, me, start, false)?;
        let rows = raw(&process, CHAT_SHOWN, 4)?.first().copied();
        assert!(rows.is_some_and(|rows| rows > 0), "{rows:?}");
        assert_eq!(text_at(&process, CHAT_DRAFT)?, "> hi_");
        Ok(())
    }

    #[test]
    fn a_game_that_draws_the_chat_is_given_each_line_with_who_said_it_and_their_color()
    -> io::Result<()> {
        let mut people = People::new(&options((Ipv4Addr::LOCALHOST, 9).into()));
        let me = PlayerId::new(1).ok_or_else(|| io::Error::other("no player 1"))?;
        let mario = PlayerId::new(0).ok_or_else(|| io::Error::other("no player 0"))?;
        let (Some(orange), Some(name)) =
            (Outfit::named("orange"), b3313_protocol::Name::new("Mario"))
        else {
            unreachable!("the test's outfit and name");
        };
        let mut received = crate::client::Received {
            roster: Some(vec![RosterEntry {
                player: mario,
                role: b3313_protocol::Role::Player,
                outfit: orange,
                name,
            }]),
            said: vec![
                said(1, Some(mario), "hello there")?,
                said(2, None, "The rules changed")?,
            ],
            ..Default::default()
        };
        people.receive(me, &mut received, &mut |_| {});

        let frames = people.game_frames(true, false, me, Instant::now());
        // Who, the cap's three bytes, the name's length and name, then the text.
        let mut player = vec![4, 0];
        player.extend_from_slice(&orange.cap());
        player.push(5);
        player.extend_from_slice(b"Mariohello there");
        assert_eq!(frames.first(), Some(&player));
        let mut server = vec![4, 1, 0, 0, 0, 0];
        server.extend_from_slice(b"The rules changed");
        assert_eq!(frames.get(1), Some(&server));
        Ok(())
    }

    #[test]
    fn the_key_that_opens_the_chat_is_told_once_in_the_game() -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
            let _stopping = StopOnDrop(&stop);
            let process = game();
            make_ready(&process)?;
            let mailbox = Mailbox::new(N64Ram::new(&process, 0));
            let mut people = People::new(&options(server));
            let mut connection = Connection::join(server, "", 0)?;
            let me = connection.player();
            let now = Instant::now();
            let count = || Ok::<_, io::Error>(raw(&process, CHAT_COUNT, 4)?.last().copied());

            // Not in the menus before play, where it would be gone before it could be used.
            people.take_keys(Some(&[]), false, false, &mut connection, now);
            people.show(&mailbox, me, now, false)?;
            assert_eq!(count()?, Some(0));

            // The chat's key and the minimap's, in two rows.
            people.take_keys(Some(&[]), false, true, &mut connection, now);
            people.show(&mailbox, me, now, false)?;
            assert_eq!(count()?, Some(2));
            assert!(text_at(&process, CHAT_ROWS)?.contains("Press T to chat"));

            people.take_keys(Some(&[]), false, true, &mut connection, now);
            people.show(&mailbox, me, now, false)?;
            assert_eq!(count()?, Some(2));
            Ok(())
        })
    }

    #[test]
    fn the_time_left_to_join_again_counts_down_in_one_row_of_the_chat() -> io::Result<()> {
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let server = (Ipv4Addr::LOCALHOST, 9).into();
        let mut people = People::new(&options(server));
        let me = PlayerId::new(0).ok_or_else(|| io::Error::other("no player 0"))?;
        let start = Instant::now();
        let count = || Ok::<_, io::Error>(raw(&process, CHAT_COUNT, 4)?.last().copied());
        let second_row = CHAT_ROWS + text::ROW_BYTES;

        people.lose_link();
        people.tell_time_left(&mailbox, 120, start)?;
        people.show(&mailbox, me, start, false)?;
        assert_eq!(text_at(&process, CHAT_ROWS)?, "- Connection lost.");
        assert_eq!(
            text_at(&process, second_row)?,
            "- Joining again, 2:00 left."
        );
        assert_eq!(count()?, Some(2));

        // Ten seconds on: the same row says so, no new one, and it is still on the screen
        // though longer has passed than a row is shown for.
        let later = start + Duration::from_secs(10);
        people.tell_time_left(&mailbox, 110, later)?;
        people.show(&mailbox, me, later, false)?;
        assert_eq!(
            text_at(&process, second_row)?,
            "- Joining again, 1:50 left."
        );
        assert_eq!(count()?, Some(2));
        assert!(
            raw(&process, CHAT_SHOWN, 4)?
                .first()
                .is_some_and(|&rows| rows > 0)
        );
        Ok(())
    }

    #[test]
    fn a_link_lost_with_the_chat_scrolled_back_shows_why_and_the_time_left() -> io::Result<()> {
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let server = (Ipv4Addr::LOCALHOST, 9).into();
        let mut people = People::new(&options(server));
        let me = PlayerId::new(0).ok_or_else(|| io::Error::other("no player 0"))?;
        let start = Instant::now();
        // The newest row, and the one before it, as the game draws them.
        let newest = |back: u32| -> io::Result<String> {
            let count = raw(&process, CHAT_COUNT, 4)?
                .first_chunk()
                .map_or(0, |bytes| u32::from_be_bytes(*bytes));
            let slot = usize::try_from(count.wrapping_sub(back) % 8).unwrap_or(0);
            text_at(&process, CHAT_ROWS + slot * text::ROW_BYTES)
        };
        for line in 1..=12 {
            people.say_here(&format!("line {line}"));
        }
        people.show(&mailbox, me, start, false)?;
        people.draft.press(Key::Chat, start);
        people.scroll.page(true);
        people.show(&mailbox, me, start, false)?;
        assert!(newest(1)?.contains("newer below"));

        // The server goes silent while the player reads back.
        people.lose_link();
        people.tell_time_left(&mailbox, 120, start)?;
        people.show(&mailbox, me, start, false)?;
        assert_eq!(newest(2)?, "- Connection lost.");
        assert_eq!(newest(1)?, "- Joining again, 2:00 left.");

        // Ten seconds on, the row says so; scrolled back and down again later, it still does.
        let later = start + Duration::from_secs(10);
        people.tell_time_left(&mailbox, 110, later)?;
        people.show(&mailbox, me, later, false)?;
        people.draft.press(Key::Chat, later);
        people.scroll.page(true);
        people.show(&mailbox, me, later, false)?;
        people.scroll.page(false);
        people.show(&mailbox, me, later, false)?;
        assert_eq!(newest(1)?, "- Joining again, 1:50 left.");
        Ok(())
    }
}
