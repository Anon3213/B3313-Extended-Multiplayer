//! The panel's own preferences, remembered between runs: how it looks, how it alerts the user,
//! and what it opens with. These belong to whoever uses the panel, not to a server, so they live
//! apart from the server's settings.

use crate::columns::Widths;
use crate::dashboard::{Kind, LogColumn, PlayerColumn};
use crate::format::RateUnit;
use crate::overview_layout::OverviewLayout;
use crate::page_layout::{ArrangedPage, PageLayouts};
use crate::sort::{Sort, SortOrder};
use crate::system;
use crate::theme::{Mode, ThemeName};
use crate::zoom::Zoom;
use b3313_bridge::server_mods::{self, Choices, Taking};
use b3313_bridge::text::ChatSize;
use b3313_bridge::typing::{
    DEFAULT_CHAT_KEY, DEFAULT_CHAT_LINES, DEFAULT_CHAT_SECONDS, DEFAULT_MAP_KEY, chat_key,
    chat_lines, chat_seconds,
};
use b3313_protocol::Outfit;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

mod servers;
#[cfg(test)]
mod tests;
mod window;

pub use servers::{Passwords, RECENT_SERVERS, SavedServer, server_parts};
pub use window::{
    SIDEBAR_COLLAPSED_WIDTH, SIDEBAR_WIDTH_DEFAULT, SIDEBAR_WIDTH_MAX, SIDEBAR_WIDTH_MIN,
    WindowPlacement, dragged_sidebar, sidebar_width,
};

/// Settings files listed as recent.
pub const RECENT_FILES: usize = 5;

/// The preferences whose value is private, and those whose value is a path, which may name
/// the user's folders: what is shared of the preferences leaves the first out and cuts the
/// second to a file name. Private are remembered servers' passwords, the player's name, and
/// the name invites give for the server, which leads to its owner's home.
pub const PRIVATE_KEYS: [&str; 4] = [
    "server_password",
    "server_host_password",
    "player_name",
    "invite_name",
];
pub const PATH_KEYS: [&str; 5] = ["rom", "sm64_rom", "b3313_patch", "recomp", "recent_file"];

/// How long tooltips stay, in seconds, unless the user chooses otherwise.
pub const TOOLTIP_SECONDS_DEFAULT: u8 = 5;
/// The longest the user can choose; past this a tooltip would just be in the way.
pub const TOOLTIP_SECONDS_MAX: u8 = 10;

/// How long a message stays, in seconds, unless the user chooses otherwise.
pub const MESSAGE_SECONDS_DEFAULT: u8 = 6;
pub const MESSAGE_SECONDS_MIN: u8 = 3;
pub const MESSAGE_SECONDS_MAX: u8 = 20;

#[derive(Clone, Debug, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent on/off preferences, each its own switch, not states of one thing"
)]
pub struct Preferences {
    pub zoom: Zoom,
    pub theme: ThemeName,
    /// Light, dark, or as the system is set.
    pub mode: Mode,
    /// The 24-hour clock rather than the 12-hour one; unset, as the user's region writes times.
    pub clock_24h: Option<bool>,
    /// Where the window was when the panel last closed.
    pub window: Option<WindowPlacement>,
    /// How long hover text stays, in seconds; zero for none.
    pub tooltip_seconds: u8,
    /// The expanded sidebar's width, in pixels at 100% interface size.
    pub sidebar_width: u16,
    /// The sidebar shows only icons.
    pub sidebar_collapsed: bool,
    /// What the Overview shows, and how.
    pub overview: OverviewLayout,
    /// The order of each page's panels.
    pub pages: PageLayouts,
    /// Flash the taskbar while the panel is in the background, for entries of `alert_kinds`.
    pub alerts: bool,
    /// Play a short sound for the same things, heard while the game is in front.
    pub alert_sound: bool,
    pub alert_kinds: Vec<Kind>,
    /// How long a message stays at the corner, in seconds; one with Undo stays longer.
    pub message_seconds: u8,
    /// Ask before stopping or restarting the server while players are connected.
    pub confirm_stop: bool,
    /// Keep the tables' sorting and the Log's filters for next time.
    pub remember_views: bool,
    pub player_sort: Sort<PlayerColumn>,
    pub log_sort: Sort<LogColumn>,
    pub ban_order: SortOrder,
    pub log_kinds: Vec<Kind>,
    /// The widths the user has given the tables' columns.
    pub player_widths: Widths<PlayerColumn>,
    pub log_widths: Widths<LogColumn>,
    /// Traffic in bytes or bits.
    pub rate_unit: RateUnit,
    /// Tighter rows in lists.
    pub compact: bool,
    /// The page shown when the panel opens.
    pub start_page: StartPage,
    /// The multiplayer ROM the Play page joins with.
    pub rom: Option<PathBuf>,
    /// The player's Super Mario 64 ROM and the B3313 patch, which the multiplayer ROM is built
    /// from: kept so that a newer panel can build its own ROM again without asking.
    pub sm64_rom: Option<PathBuf>,
    pub b3313_patch: Option<PathBuf>,
    /// The recompiled game the Play page starts in place of Parallel Launcher's emulator, if
    /// the player chose it.
    pub recomp: Option<PathBuf>,
    /// The name other players see, as typed on the Play page; empty leaves it to the server.
    pub player_name: String,
    /// The colors the player's Mario wears, as chosen on the Play page or with `/color`; none
    /// leaves it to the server, which gives one by the player's number.
    pub player_outfit: Option<Outfit>,
    /// The key that opens the chat in the game, where the player then types a line; none
    /// leaves the chat to the panel.
    pub chat_key: Option<char>,
    /// How many seconds the game shows the chat's lines after the newest arrived.
    pub chat_seconds: u8,
    /// How many of the chat's rows the game shows at once as lines arrive.
    pub chat_lines: u8,
    /// Whether the mouse resting on the game's chat shows it.
    pub chat_on_hover: bool,
    /// How large the game draws the chat.
    pub chat_size: ChatSize,
    /// Whether the game shows the minimap of the walls and players around the player's Mario
    /// as a session begins.
    pub minimap: bool,
    /// The key that shows or hides the minimap in the game; none leaves that to `/map`.
    pub map_key: Option<char>,
    /// Whether the game shows the others' health after their names as a session begins.
    pub health: bool,
    /// Whether the game shows the session's timer and everyone's stars as a session begins.
    pub timer: bool,
    /// The port a bot on this PC may play the player's game through, while they are in a
    /// session; none for no bot.
    pub bot_port: Option<u16>,
    /// What the player does with the Lua mods a server offers to the recompiled game, and what
    /// they chose of those offered before, by each mod's hash.
    pub server_mods: Taking,
    pub mod_choices: Choices,
    /// Servers joined, most recent first.
    pub servers: Vec<SavedServer>,
    /// Open the most recent settings file when the panel opens without one named.
    pub reopen_settings: bool,
    /// Start the server as soon as the panel opens.
    pub start_server: bool,
    /// Hide IP addresses, server names and the user's folder, for streaming or sharing the
    /// screen.
    pub streamer_mode: bool,
    /// Ask the router to open the server's port when the server starts on the network.
    pub open_port: bool,
    /// The address the server last started on.
    pub listen_address: Option<String>,
    /// The name invites give for the server in place of its address, if its owner has one
    /// that follows their address as it changes (dynamic DNS).
    pub invite_name: Option<String>,
    /// Settings files opened or saved, most recent first.
    pub recent_files: Vec<PathBuf>,
    /// The newest crash report the user has been told of, by file name without extension.
    pub seen_crash: Option<String>,
    /// Settings this panel does not know, as a newer one writes them, by key and value in the
    /// order read: written back after its own and before the servers, so that opening an older
    /// panel beside a newer one does not erase the newer one's preferences. Those after a
    /// server line are that server's (`SavedServer::unknown`).
    pub unknown: Vec<(String, String)>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            zoom: Zoom::default(),
            theme: ThemeName::default(),
            mode: Mode::default(),
            clock_24h: None,
            window: None,
            tooltip_seconds: TOOLTIP_SECONDS_DEFAULT,
            sidebar_width: SIDEBAR_WIDTH_DEFAULT,
            sidebar_collapsed: false,
            overview: OverviewLayout::default(),
            pages: PageLayouts::default(),
            alerts: true,
            alert_sound: false,
            // Possible cheating, and anything that went wrong, the server stopping on its own
            // among them.
            alert_kinds: vec![Kind::Flag, Kind::Problem],
            message_seconds: MESSAGE_SECONDS_DEFAULT,
            confirm_stop: true,
            remember_views: true,
            player_sort: Sort::by(PlayerColumn::Player),
            log_sort: Sort::by(LogColumn::Time),
            ban_order: SortOrder::Ascending,
            log_kinds: Kind::shown_by_default(),
            player_widths: Widths::default(),
            log_widths: Widths::default(),
            rate_unit: RateUnit::default(),
            compact: false,
            start_page: StartPage::default(),
            rom: None,
            sm64_rom: None,
            b3313_patch: None,
            recomp: None,
            player_name: String::new(),
            player_outfit: None,
            chat_key: Some(DEFAULT_CHAT_KEY),
            chat_seconds: DEFAULT_CHAT_SECONDS,
            chat_lines: DEFAULT_CHAT_LINES,
            chat_on_hover: false,
            chat_size: ChatSize::Normal,
            minimap: true,
            map_key: Some(DEFAULT_MAP_KEY),
            health: true,
            timer: true,
            bot_port: None,
            server_mods: Taking::default(),
            mod_choices: Choices::new(),
            servers: Vec::new(),
            reopen_settings: true,
            start_server: false,
            streamer_mode: false,
            open_port: true,
            listen_address: None,
            invite_name: None,
            recent_files: Vec::new(),
            seen_crash: None,
            unknown: Vec::new(),
        }
    }
}

/// The page shown when the panel opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StartPage {
    /// Joining a session with this PC's game, as a player: where a new player begins, as most
    /// people who open the panel come to join a session.
    #[default]
    Play,
    Overview,
    Players,
    Bans,
    /// The server's settings file.
    Settings,
    Log,
    /// Bots playing in the player's session: their own game, and games beside it.
    Bots,
    /// The panel's own: how it looks, alerts and starts.
    Preferences,
}

impl StartPage {
    pub const ALL: [Self; 8] = [
        Self::Play,
        Self::Overview,
        Self::Players,
        Self::Bans,
        Self::Settings,
        Self::Log,
        Self::Bots,
        Self::Preferences,
    ];

    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::Overview => "overview",
            Self::Players => "players",
            Self::Bans => "bans",
            Self::Settings => "settings",
            Self::Log => "log",
            Self::Bots => "bots",
            Self::Preferences => "preferences",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|page| page.key() == key)
    }
}

fn parse_flag(value: &str) -> Option<bool> {
    match value {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// Sets `flag` from `value`, keeping it if `value` is neither true nor false.
fn set_flag(flag: &mut bool, value: &str) {
    if let Some(on) = parse_flag(value) {
        *flag = on;
    }
}

/// Sets `path` from `value`, keeping it if `value` is empty.
fn set_path(path: &mut Option<PathBuf>, value: &str) {
    if !value.is_empty() {
        *path = Some(PathBuf::from(value));
    }
}

impl Preferences {
    /// Reads saved preferences. A missing or unreadable value, such as one from a later
    /// version, keeps its default: a wrong preference is no reason to stop the panel opening.
    /// A setting it does not know is kept as it was, to be written back.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let mut preferences = Self::default();
        for (key, value) in text
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(key, value)| (key.trim(), value.trim()))
            .filter(|(key, _)| !key.starts_with('#'))
        {
            if !preferences.read_look(key, value) && !preferences.read_behavior(key, value) {
                // After a server, a line is that server's, as its passwords are.
                let unknown = match preferences.servers.last_mut() {
                    Some(server) => &mut server.unknown,
                    None => &mut preferences.unknown,
                };
                unknown.push((key.to_owned(), value.to_owned()));
            }
        }
        preferences.servers.truncate(RECENT_SERVERS);
        preferences
    }

    /// Reads one of the preferences for how the panel looks, saying whether `key` is one.
    fn read_look(&mut self, key: &str, value: &str) -> bool {
        match key {
            "zoom_percent" => {
                if let Some(zoom) = value.parse().ok().and_then(Zoom::from_percent) {
                    self.zoom = zoom;
                }
            }
            "theme" => {
                if let Some(theme) = ThemeName::from_key(value) {
                    self.theme = theme;
                }
            }
            "mode" => {
                if let Some(mode) = Mode::from_key(value) {
                    self.mode = mode;
                }
            }
            "clock" => {
                self.clock_24h = match value {
                    "24h" => Some(true),
                    "12h" => Some(false),
                    _ => None,
                };
            }
            "window" => self.window = WindowPlacement::parse(value),
            "tooltip_seconds" => {
                if let Some(seconds) = value.parse().ok().filter(|s| *s <= TOOLTIP_SECONDS_MAX) {
                    self.tooltip_seconds = seconds;
                }
            }
            // From before tooltips had a duration: off, or the default.
            "tooltips" => {
                if let Some(on) = parse_flag(value) {
                    self.tooltip_seconds = if on { TOOLTIP_SECONDS_DEFAULT } else { 0 };
                }
            }
            "sidebar_width" => {
                if let Some(width) = value
                    .parse::<u16>()
                    .ok()
                    .filter(|width| (SIDEBAR_WIDTH_MIN..=SIDEBAR_WIDTH_MAX).contains(width))
                {
                    self.sidebar_width = width;
                }
            }
            "sidebar_collapsed" => set_flag(&mut self.sidebar_collapsed, value),
            "overview" => self.overview = OverviewLayout::parse(value),
            "rate_unit" => {
                if let Some(unit) = RateUnit::from_key(value) {
                    self.rate_unit = unit;
                }
            }
            "density" => match value {
                "compact" => self.compact = true,
                "comfortable" => self.compact = false,
                _ => {}
            },
            _ => return self.pages.read(key, value),
        }
        true
    }

    /// Reads one of the preferences for how the panel behaves, saying whether `key` is one.
    fn read_behavior(&mut self, key: &str, value: &str) -> bool {
        match key {
            "alerts" => set_flag(&mut self.alerts, value),
            "alert_sound" => set_flag(&mut self.alert_sound, value),
            // Empty is a choice too: alert for nothing.
            "alert_kinds" => self.alert_kinds = Kind::parse_list(value),
            "message_seconds" => {
                if let Some(seconds) = value
                    .parse()
                    .ok()
                    .filter(|s| (MESSAGE_SECONDS_MIN..=MESSAGE_SECONDS_MAX).contains(s))
                {
                    self.message_seconds = seconds;
                }
            }
            "confirm_stop" => set_flag(&mut self.confirm_stop, value),
            "remember_views" => set_flag(&mut self.remember_views, value),
            "player_sort" => {
                if let Some(sort) = Sort::from_key(value) {
                    self.player_sort = sort;
                }
            }
            "log_sort" => {
                if let Some(sort) = Sort::from_key(value) {
                    self.log_sort = sort;
                }
            }
            "ban_order" => {
                if let Some(order) = SortOrder::from_key(value) {
                    self.ban_order = order;
                }
            }
            "log_kinds" => self.log_kinds = Kind::parse_list(value),
            "player_columns" => self.player_widths = Widths::parse(value),
            "log_columns" => self.log_widths = Widths::parse(value),
            "start_page" => {
                if let Some(page) = StartPage::from_key(value) {
                    self.start_page = page;
                }
            }
            "rom" => set_path(&mut self.rom, value),
            "sm64_rom" => set_path(&mut self.sm64_rom, value),
            "b3313_patch" => set_path(&mut self.b3313_patch, value),
            "recomp" => set_path(&mut self.recomp, value),
            "player_name" => value.clone_into(&mut self.player_name),
            "player_color" => self.player_outfit = Outfit::named(value),
            // A letter or digit; anything else, as the "off" this writes, is no key.
            "chat_key" => self.chat_key = chat_key(value),
            "chat_seconds" => {
                if let Some(seconds) = chat_seconds(value) {
                    self.chat_seconds = seconds;
                }
            }
            "chat_lines" => {
                if let Some(lines) = chat_lines(value) {
                    self.chat_lines = lines;
                }
            }
            "chat_on_hover" => set_flag(&mut self.chat_on_hover, value),
            "chat_size" => self.chat_size = ChatSize::named(value).unwrap_or_default(),
            "minimap" => set_flag(&mut self.minimap, value),
            "map_key" => self.map_key = chat_key(value),
            "health" => set_flag(&mut self.health, value),
            "timer" => set_flag(&mut self.timer, value),
            // A port; anything else, as the "off" this writes, is none.
            "bot_port" => self.bot_port = value.parse().ok().filter(|&port| port != 0),
            "server_mods" => self.server_mods = Taking::from_word(value).unwrap_or_default(),
            "mod_taken" | "mod_refused" => {
                if let Some(hash) = server_mods::from_hex(value) {
                    self.mod_choices.insert(hash, key == "mod_taken");
                }
            }
            _ => return self.read_remembered(key, value),
        }
        true
    }

    /// Reads one of what the panel remembers of servers, files and the server it runs,
    /// saying whether `key` is one.
    fn read_remembered(&mut self, key: &str, value: &str) -> bool {
        match key {
            // Kept past `RECENT_SERVERS` until `parse` cuts the list, so the password lines
            // after a server line too many never land on the server before it.
            "server" if !value.is_empty() => {
                self.servers.push(SavedServer {
                    address: value.to_owned(),
                    password: None,
                    host_password: None,
                    unknown: Vec::new(),
                });
            }
            // The passwords of the server on the line before them.
            "server_password" if !value.is_empty() => {
                if let Some(server) = self.servers.last_mut() {
                    server.password = Some(value.to_owned());
                }
            }
            "server_host_password" if !value.is_empty() => {
                if let Some(server) = self.servers.last_mut() {
                    server.host_password = Some(value.to_owned());
                }
            }
            "reopen_settings" => set_flag(&mut self.reopen_settings, value),
            "start_server" => set_flag(&mut self.start_server, value),
            "streamer_mode" => set_flag(&mut self.streamer_mode, value),
            "open_port" => set_flag(&mut self.open_port, value),
            "listen_address" if !value.is_empty() => {
                self.listen_address = Some(value.to_owned());
            }
            "invite_name" if !value.is_empty() => self.invite_name = Some(value.to_owned()),
            "seen_crash" if !value.is_empty() => self.seen_crash = Some(value.to_owned()),
            "recent_file" if !value.is_empty() && self.recent_files.len() < RECENT_FILES => {
                self.recent_files.push(PathBuf::from(value));
            }
            // Known, though empty or a recent file past those kept, which are passed over.
            "server"
            | "server_password"
            | "server_host_password"
            | "listen_address"
            | "invite_name"
            | "seen_crash"
            | "recent_file" => {}
            _ => return false,
        }
        true
    }

    /// The lines for the player's own game: its chat and its minimap.
    fn format_in_game(&self, text: &mut String) {
        // The keys are written either way: without the line, a key is the usual one.
        let key = |key: Option<char>| key.map_or("off".to_owned(), String::from);
        let _ = writeln!(text, "chat_key = {}", key(self.chat_key));
        let _ = writeln!(text, "chat_seconds = {}", self.chat_seconds);
        let _ = writeln!(text, "chat_lines = {}", self.chat_lines);
        let _ = writeln!(text, "chat_on_hover = {}", self.chat_on_hover);
        let _ = writeln!(text, "chat_size = {}", self.chat_size.name());
        let _ = writeln!(text, "minimap = {}", self.minimap);
        let _ = writeln!(text, "map_key = {}", key(self.map_key));
        let _ = writeln!(text, "health = {}", self.health);
        let _ = writeln!(text, "timer = {}", self.timer);
    }

    /// What `parse` reads back.
    #[must_use]
    pub fn format(&self) -> String {
        let mut text = format!(
            "# The control panel's own preferences.\n\
             zoom_percent = {}\ntheme = {}\nmode = {}\ntooltip_seconds = {}\n\
             sidebar_width = {}\nsidebar_collapsed = {}\nalerts = {}\n\
             reopen_settings = {}\nstart_server = {}\nstreamer_mode = {}\nopen_port = {}\n",
            self.zoom.percent(),
            self.theme.key(),
            self.mode.key(),
            self.tooltip_seconds,
            self.sidebar_width,
            self.sidebar_collapsed,
            self.alerts,
            self.reopen_settings,
            self.start_server,
            self.streamer_mode,
            self.open_port,
        );
        // Writing to a String cannot fail.
        let _ = write!(
            text,
            "alert_kinds = {}\nmessage_seconds = {}\nconfirm_stop = {}\nremember_views = {}\n\
             player_sort = {}\nlog_sort = {}\nban_order = {}\nlog_kinds = {}\n\
             rate_unit = {}\ndensity = {}\nstart_page = {}\n",
            Kind::format_list(&self.alert_kinds),
            self.message_seconds,
            self.confirm_stop,
            self.remember_views,
            self.player_sort.key(),
            self.log_sort.key(),
            self.ban_order.key(),
            Kind::format_list(&self.log_kinds),
            self.rate_unit.key(),
            if self.compact {
                "compact"
            } else {
                "comfortable"
            },
            self.start_page.key(),
        );
        let _ = writeln!(text, "player_columns = {}", self.player_widths.format());
        let _ = writeln!(text, "log_columns = {}", self.log_widths.format());
        let _ = writeln!(text, "overview = {}", self.overview.format());
        for page in ArrangedPage::ALL {
            let _ = writeln!(text, "{} = {}", page.key(), self.pages.of(page).format());
        }
        if let Some(clock_24h) = self.clock_24h {
            let _ = writeln!(text, "clock = {}", if clock_24h { "24h" } else { "12h" });
        }
        if let Some(window) = &self.window {
            let _ = writeln!(text, "window = {}", window.format());
        }
        if let Some(address) = &self.listen_address {
            let _ = writeln!(text, "listen_address = {address}");
        }
        if let Some(name) = &self.invite_name {
            let _ = writeln!(text, "invite_name = {name}");
        }
        if let Some(seen) = &self.seen_crash {
            let _ = writeln!(text, "seen_crash = {seen}");
        }
        for path in &self.recent_files {
            let _ = writeln!(text, "recent_file = {}", path.display());
        }
        let files = [
            ("rom", &self.rom),
            ("sm64_rom", &self.sm64_rom),
            ("b3313_patch", &self.b3313_patch),
            ("recomp", &self.recomp),
        ];
        for (key, path) in files {
            if let Some(path) = path {
                let _ = writeln!(text, "{key} = {}", path.display());
            }
        }
        if !self.player_name.is_empty() {
            let _ = writeln!(text, "player_name = {}", self.player_name);
        }
        if let Some(outfit) = self.player_outfit {
            let _ = writeln!(text, "player_color = {}", outfit.name());
        }
        self.format_in_game(&mut text);
        let bot_port = self
            .bot_port
            .map_or("off".to_owned(), |port| port.to_string());
        let _ = writeln!(text, "bot_port = {bot_port}");
        let _ = writeln!(text, "server_mods = {}", self.server_mods.word());
        for (hash, &taken) in &self.mod_choices {
            let key = if taken { "mod_taken" } else { "mod_refused" };
            let _ = writeln!(text, "{key} = {}", server_mods::hex(hash));
        }
        let _ = writeln!(text, "alert_sound = {}", self.alert_sound);
        self.format_servers(&mut text);
        text
    }

    /// Whether times of day use the 24-hour clock: as chosen, or as the user's region does.
    #[must_use]
    pub fn uses_24_hour(&self) -> bool {
        self.clock_24h.unwrap_or_else(system::prefers_24_hour)
    }

    /// Puts `path` first among the recent files.
    pub fn remember_file(&mut self, path: &Path) {
        self.recent_files.retain(|recent| recent != path);
        self.recent_files.insert(0, path.to_owned());
        self.recent_files.truncate(RECENT_FILES);
    }

    /// Everything on the Preferences page back to its default but streamer mode, and with it
    /// the bot port and the tables' column widths and sorting. What the panel keeps for itself
    /// stays: where its window was, the recent files, the last listen address and invite name,
    /// the Play page's files, player and servers, the crash reports already seen, and the
    /// Overview's layout, which its own Reset restores, and the other pages', and the settings
    /// of a newer panel, which this one does not know.
    #[must_use]
    pub fn reset(&self) -> Self {
        self.keeping_own(Self::default())
    }

    /// `base`, with what a reset of the Preferences page leaves as it is taken from these: the
    /// player's files, servers, name and the like, which they made and did not choose there.
    /// Undoing a reset is `keeping_own` of the preferences from before it, so that what changed
    /// since, a server joined or streamer mode turned on, is not undone with it.
    #[must_use]
    pub fn keeping_own(&self, base: Self) -> Self {
        Self {
            window: self.window,
            recent_files: self.recent_files.clone(),
            rom: self.rom.clone(),
            sm64_rom: self.sm64_rom.clone(),
            b3313_patch: self.b3313_patch.clone(),
            recomp: self.recomp.clone(),
            player_name: self.player_name.clone(),
            player_outfit: self.player_outfit,
            servers: self.servers.clone(),
            listen_address: self.listen_address.clone(),
            invite_name: self.invite_name.clone(),
            overview: self.overview.clone(),
            pages: self.pages.clone(),
            // Reports already told of are not news again.
            seen_crash: self.seen_crash.clone(),
            // Never turned off as a side effect: what it hides would show at once, to
            // whoever is watching, the listen address on this very page among it.
            streamer_mode: self.streamer_mode,
            // A newer panel's, which this one cannot reset.
            unknown: self.unknown.clone(),
            ..base
        }
    }

    /// How long a message stays at the corner; one with Undo stays longer, for time to use it.
    #[must_use]
    pub fn message_duration(&self, undoable: bool) -> std::time::Duration {
        let extra = if undoable { 6 } else { 0 };
        std::time::Duration::from_secs(u64::from(self.message_seconds) + extra)
    }

    /// The settings file to open at startup, if the user wants the last one back.
    #[must_use]
    pub fn settings_to_reopen(&self) -> Option<&Path> {
        self.reopen_settings
            .then(|| self.recent_files.first())
            .flatten()
            .map(PathBuf::as_path)
    }

    /// Reads the saved preferences, or the defaults if there are none.
    ///
    /// # Errors
    /// Fails, with a message for the user, if there is a file and it cannot be read, as
    /// while another program holds it. The panel must then not save its preferences, or the
    /// defaults would replace whatever the file has.
    pub fn load(path: &Path) -> Result<Self, String> {
        match b3313_bridge::files::read_settings(path) {
            Ok(text) => Ok(Self::parse(&text)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!(
                "could not read the panel's preferences, so they are the usual ones for now \
                 and changes to them are not kept: {error}"
            )),
        }
    }

    /// Saves the preferences, creating the file's folder if needed.
    ///
    /// # Errors
    /// Fails, with a message for the user, if the file cannot be written.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| replace_file(path, &self.format()));
        written.map_err(|error| format!("could not save the panel's preferences: {error}"))
    }
}

pub use b3313_bridge::files::replace_file;

/// Where the panel keeps its preferences: in its folder (`files::folder`), in the user's roaming
/// application data on Windows and their data folder on Linux. None where there is no such
/// folder; they are then forgotten when the panel closes.
#[must_use]
pub fn path() -> Option<PathBuf> {
    Some(b3313_bridge::files::folder()?.join("panel.conf"))
}
