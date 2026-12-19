//! Server settings, read from a file of `key = value` lines so they change without a rebuild.
//!
//! Every setting has a safe default, and every value is checked against a range, so a typo fails
//! at startup instead of weakening the server. `server/server.example.conf` lists them all.

use b3313_protocol::chat::is_sendable_host_password;
use b3313_protocol::secure::ServerKey;
use b3313_protocol::{
    GameSettings, MAX_HOST_PASSWORD_LENGTH, MAX_PLAYERS, Rule, Rules, Setting as GameSetting,
};
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::PathBuf;
use std::time::Duration;

/// One line of a config file, as `Config::format` writes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Setting {
    pub key: &'static str,
    /// What the setting does, with its range; `\n` breaks the comment written above it.
    pub help: &'static str,
}

/// Every setting, in the order `Config::format` writes them. A rule of `b3313_protocol::Rule`
/// is set by `allow_` and its word.
pub const SETTINGS: [Setting; 25] = [
    Setting {
        key: "max_players",
        help: "Players admitted at once (1-16).",
    },
    Setting {
        key: "player_timeout_seconds",
        help: "Seconds of silence before a player counts as gone (1-60).",
    },
    Setting {
        key: "max_hit_distance",
        help: "How far apart two players may be for a hit to count, by their latest positions \
               (50-5000).",
    },
    Setting {
        key: "min_hit_interval_ms",
        help: "Least milliseconds between two hits by one player on another (0-2000).",
    },
    Setting {
        key: "flag_speed",
        help: "Movement faster than this, in units per second within one level and area, is \
               logged as unusual\nfor the server's owner but still allowed (100-1000000). A \
               generous guess, not a measurement.",
    },
    Setting {
        key: "jump_distance",
        help: "A move longer than this between two states counts as a jump, as warps and pipes \
               make (100-1000000).",
    },
    Setting {
        key: "jumps_per_minute",
        help: "Jumps a player may make in a minute; more are logged and not passed on to others \
               (1-10000).",
    },
    Setting {
        key: "packets_per_second",
        help: "Messages per second taken from each player, however few packets carry them; more \
               are dropped\n(40-1000). A game in play sends about 60, so under 100 drops some of \
               an ordinary player's.",
    },
    Setting {
        key: "joins_per_second",
        help: "Join attempts per second taken from all new addresses together (1-1000).",
    },
    Setting {
        key: "password",
        help: "The session password, which players type to join, or give a bridge run by hand as\n\
               B3313_PASSWORD. Empty lets anyone join; traffic is encrypted either way. It cannot \
               contain #,\nwhich starts a comment.",
    },
    Setting {
        key: "host_password",
        help: "The host's own password: the first player whose bridge gives it is the host, who \
               may appoint\nmoderators, pass the role on and end the session from the chat. The \
               control panel makes one up\nfor whoever hosts and joins from it; a bridge run by \
               hand gives it as B3313_HOST_PASSWORD.\nEmpty, a server run without the panel has \
               no host until its owner names one. At most 64 plain\ncharacters, and it cannot \
               contain #.",
    },
    Setting {
        key: "ban_file",
        help: "A file of banned IP addresses, one a line, kept up to date as players are banned \
               and unbanned.\nEmpty keeps bans only until the server stops, or the control \
               panel that runs it closes.",
    },
    Setting {
        key: "key_file",
        help: "The file this server's key is kept in, made the first time the server runs. \
               Players' programs\nknow this server by its key, wherever its address moves: \
               keep the file to stay the same server,\ncopy it to move the server to another \
               PC, and show it to nobody, as whoever has it can pose as\nthis server. Empty \
               keeps it in server.key beside this file, or in the control panel's own \
               folder when\nthe panel or `b3313-bridge host` runs the server.",
    },
    Setting {
        key: "progress",
        help: "What becomes of what each version's players get together (stars, keys, switches \
               and doors).\nforget: it is added to each player's own save, and the server \
               forgets it when it stops.\nkeep: the same, and the server keeps it in a file \
               beside its key, one a version, so it is still\ngiven to whoever joins after \
               the server stops and starts again.\nown: the server's save is the one played \
               here. Each player's game is started with a save of the\nserver's that begins \
               empty, and closed when they leave; their own save is never touched.\n`reset` \
               at the server's \
               console empties what keep or own has kept; under own, everyone then starts\n\
               from nothing. keep and own also keep the stars and places players found, which \
               races,\nhunts and \"Where am I?\" go by, in a file beside each save; reset \
               empties those too, and\nreset stars those alone.",
    },
    Setting {
        key: "allow_warps",
        help: "yes lets players warp about in their own games: /warp, /goto and /follow in the \
               chat, and a bot's\nwarp, goto, follow, exit and teleport. no turns them off. \
               The host changes it for a session with\n/allow warps and /forbid warps. Each \
               player's own program obeys it; one changed to ignore it can.",
    },
    Setting {
        key: "allow_bots",
        help: "yes lets a program on a player's PC play their game: a bot, a model through the \
               MCP server, or\nthe panel's bot games. no turns them off, and lets go of any \
               playing. The host changes it for a\nsession with /allow bots and /forbid bots. \
               Each player's own program obeys it; one changed to ignore\nit can.",
    },
    Setting {
        key: "allow_hits",
        help: "yes lets players' punches, kicks and trips land on one another. no has the \
               server refuse them,\nbut those a game being played counts: a hunter's on a \
               runner, a seeker's on a hider, and the\nhit of whoever is it in tag. The host \
               changes it for a session with /allow hits and /forbid hits.\nThe server \
               refuses them itself, so no player's program can get around it.",
    },
    Setting {
        key: "allow_mods",
        help: "yes lets the recompiled game's Lua mods share what they keep between the games \
               that run the\nsame mod, as sm64coopdx's sync tables and packets do. no has the \
               server share nothing of any mod:\neach game plays its mods alone. The host \
               changes it for a session with /allow mods and\n/forbid mods. The server shares \
               them, so no player's program can get around it.",
    },
    Setting {
        key: "allow_modwrites",
        help: "yes lets a game write any of a mod's tables, as in sm64coopdx. no has the \
               server take a game's\nwrites to its own player's table alone, and to the mod's \
               global table only from the game that\nis the mod's authority, the one longest \
               in it: no game can then change another's state. The host\nchanges it for a \
               session with /allow modwrites and /forbid modwrites.",
    },
    Setting {
        key: "bumping",
        help: "yes lets players push each other, as in sm64coopdx. no has their games let them \
               pass through\neach other. The host changes it for a session with /setting \
               bumping yes or no. Each player's own game\nplays by it, and one changed to \
               ignore it plays its own way.",
    },
    Setting {
        key: "knockback",
        help: "How hard a player's hit throws another: weak, normal or strong. The host changes \
               it for a session with\n/setting knockback. Each player's own game plays by it.",
    },
    Setting {
        key: "on_star",
        help: "leave has a star take a player out of the level, as the game does; stay has \
               them stay in it. The host\nchanges it for a session with /setting on_star leave \
               or stay. Each player's own game plays by it.",
    },
    Setting {
        key: "pause_anywhere",
        help: "yes lets players pause where the game does not allow it. The host changes it \
               for a session with\n/setting pause_anywhere. Each player's own game plays by it.",
    },
    Setting {
        key: "nametags",
        help: "yes draws players' names over them in each other's games. The host changes it \
               for a session with\n/setting nametags. Each player's own game plays by it.",
    },
    Setting {
        key: "mods_folder",
        help: "A folder of the recompiled game's Lua mods to offer to players who lack them, \
               read as the server\nstarts and restarts: each mod there as the game finds \
               them, less those its disabled.txt names,\nso naming your game's own lua-mods \
               offers the mods switched on in it. Lua mods alone are offered,\nat most 1 MB \
               each and 4 MB in all. Each player chooses which to take, for the games they \
               start\nto play here; their own mods are never changed. Empty offers none.",
    },
];

/// The rule the setting `key` allows, as `allow_warps` does warps.
fn rule_of_setting(key: &str) -> Option<Rule> {
    let word = key.strip_prefix("allow_")?;
    Rule::ALL.into_iter().find(|rule| rule.word() == word)
}

/// The settings, of `SETTINGS` and `STANDALONE`, whose value is a secret, and those whose
/// value is a path, which may name the user's folders: what is shared of a settings file
/// leaves the first out and cuts the second to a file name.
pub const SECRET_SETTINGS: [&str; 2] = ["password", "host_password"];
pub const PATH_SETTINGS: [&str; 4] = ["ban_file", "key_file", "mods_folder", "log_file"];

/// The settings only `b3313-server` reads, in the order `Config::format` writes them after
/// `SETTINGS`. The control panel keeps its own for these, on its Overview and Preferences, and
/// writes these back as it found them.
pub const STANDALONE: [Setting; 5] = [
    Setting {
        key: "listen",
        help: "The address and port to listen on. 127.0.0.1:41313 lets in games on this machine \
               only; 0.0.0.0:41313\nlets in other machines, on your network and over the \
               internet. An address on the command line\ntakes its place.",
    },
    Setting {
        key: "invite_address",
        help: "Where players reach this server, which its join code gives: a domain name that \
               follows your\naddress (dynamic DNS), or the machine's public address, with \
               :port if players reach another port.\nEmpty finds one: the router's public \
               address once it opens the port, or else this machine's own.",
    },
    Setting {
        key: "open_port",
        help: "yes asks the router to open the server's port (UPnP) while it listens on this \
               machine's private\nnetwork, as the control panel does; no leaves forwarding the \
               port to you, as on a rented server,\nwhich has no router to ask.",
    },
    Setting {
        key: "log_file",
        help: "A file each line of the log is added to, with its date and time. Empty writes the \
               log to the\nconsole alone.",
    },
    Setting {
        key: "reports",
        help: "yes logs each player's link and movement, and the server's tick times, every 10 \
               seconds; list and\nstatus show the latest whenever asked.",
    },
];

const FILE_HEADER: &str = "# Settings for b3313-server, read with: b3313-server --config \
<this file>\n# Every line is optional; a setting left out keeps its default. Values outside the \
ranges shown stop\n# the server.\n";

const STANDALONE_HEADER: &str = "\n# Read by b3313-server alone: the control panel keeps its own \
for these, on its Overview and\n# Preferences.\n";

/// Where a server listens unless told otherwise: on this machine alone, so that letting in
/// others is always a choice.
pub const DEFAULT_LISTEN: SocketAddr =
    SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 41313));

/// What `STANDALONE` sets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Standalone {
    pub listen: SocketAddr,
    /// Where players reach the server, as its join code gives it; empty to find out.
    pub invite_address: String,
    /// Whether to ask the router to open the port while listening on a private address.
    pub open_port: bool,
    pub log_file: Option<PathBuf>,
    /// Whether the ten-second reports go to the log.
    pub reports: bool,
}

impl Default for Standalone {
    fn default() -> Self {
        Self {
            listen: DEFAULT_LISTEN,
            invite_address: String::new(),
            open_port: true,
            log_file: None,
            reports: false,
        }
    }
}

/// Reads `yes` or `no`, and the other words people write for them.
fn yes_or_no(key: &str, value: &str) -> Result<bool, String> {
    match value.to_ascii_lowercase().as_str() {
        "yes" | "on" | "true" => Ok(true),
        "no" | "off" | "false" => Ok(false),
        _ => Err(format!("{key} is yes or no, not {value}")),
    }
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

/// What a server does with what each game's players get together: the setting `progress`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Keeping {
    /// It is added to each player's own save, and forgotten when the server stops.
    #[default]
    Forget,
    /// The same, and the server keeps it in a file, to give to whoever joins after it has
    /// stopped and started again.
    Keep,
    /// The server's save is the one played: each player's game is started with a save of
    /// the server's, never their own, and what the server keeps is all there is of it.
    Own,
}

impl Keeping {
    /// Every choice, in the order a settings file explains them.
    pub const ALL: [Self; 3] = [Self::Forget, Self::Keep, Self::Own];

    /// The word a settings file has for it.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Forget => "forget",
            Self::Keep => "keep",
            Self::Own => "own",
        }
    }

    fn parse(value: &str) -> Result<Self, String> {
        let known = Self::ALL.into_iter();
        let mut named = known.filter(|keeping| keeping.word().eq_ignore_ascii_case(value));
        named
            .next()
            .ok_or_else(|| format!("progress is forget, keep or own, not {value}"))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// Players admitted at once, up to the protocol's `MAX_PLAYERS`.
    pub max_players: u8,
    /// A player who sends nothing for this long has left without saying so.
    pub player_timeout: Duration,
    /// How far apart, by their latest states, two players may be for a hit between them to count.
    pub max_hit_distance: f32,
    /// The least time between two accepted hits by one player on another.
    pub min_hit_interval: Duration,
    /// Movement within one level and area faster than this, in units per second, is logged as
    /// unusual. Still passed on: it is a flag for the server's owner, not a limit.
    pub flag_speed: f32,
    /// A move longer than this between two states is a jump, as a warp or a pipe makes.
    pub jump_distance: f32,
    /// Jumps a player may make in a minute; more are logged and not passed on.
    pub jumps_per_minute: u32,
    /// Messages per second taken from each player, counting only those sealed under the
    /// player's own channel, each message of a bundle as one; a datagram that would go over is
    /// dropped whole before the session reads it. Senders that have proved nothing share a
    /// fixed allowance of their own (`limits`).
    pub packets_per_second: u32,
    /// Join attempts per second taken from all strangers together.
    pub joins_per_second: u32,
    /// The session password. Empty lets anyone join; traffic is encrypted either way.
    pub password: String,
    /// The password that makes the first player whose bridge gives it the host. Empty means no
    /// player is the host until the console names one, and until then only the console
    /// appoints moderators.
    pub host_password: String,
    /// A file of banned IP addresses, one a line, read at startup and kept up to date as
    /// players are banned and unbanned. None keeps bans only until the server stops.
    pub ban_file: Option<PathBuf>,
    /// The addresses banned at startup, read from `ban_file` by the program that runs the server.
    pub bans: Vec<IpAddr>,
    /// The file the server's key is kept in. None leaves the place to the program that runs
    /// the server.
    pub key_file: Option<PathBuf>,
    /// The server's key, read from its file by the program that runs the server
    /// (`key_file::load_or_create`). None has the server make one up that lasts until it
    /// stops, which suits tests: players' bridges would not join it again once restarted.
    pub key: Option<ServerKey>,
    /// What becomes of what each game's players get together.
    pub progress: Keeping,
    /// The folder each game's kept save is in, named by the program that runs the server,
    /// which puts them beside its key. None keeps none, whatever `progress` says: the server
    /// then forgets, and owns no save.
    pub progress_folder: Option<PathBuf>,
    /// What each session allows at first, until its host or the server's owner changes it.
    pub rules: Rules,
    /// How the game plays in each session at first, until its host or the server's owner
    /// changes it.
    pub game_settings: GameSettings,
    /// The folder of mods offered to players who lack them, read as the server starts
    /// (`offered::read`). None offers none.
    pub mods_folder: Option<PathBuf>,
    /// What only `b3313-server` reads.
    pub standalone: Standalone,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            max_players: MAX_PLAYERS,
            player_timeout: Duration::from_secs(5),
            // Each game sees the other player about 150 ms late, in which a running Mario covers
            // about 150 units; a punch reaches under 140.
            max_hit_distance: 500.0,
            // A punch, punch, kick combo lands hits about 200 ms apart.
            min_hit_interval: Duration::from_millis(150),
            // Guesses kept generous, not measurements: Mario's fastest moves, a long jump or a
            // long fall, are a few thousand units a second at this build's fast emulation.
            flag_speed: 8000.0,
            // No running Mario covers this in the 33 ms between two states.
            jump_distance: 1000.0,
            jumps_per_minute: 30,
            // A bridge in a level sends about 61 a second, its state and its objects' thirty
            // times each, and more for a moment while hits, coins or chat wait to be
            // acknowledged; the half second's burst an address is allowed covers those.
            packets_per_second: 120,
            joins_per_second: 20,
            password: String::new(),
            host_password: String::new(),
            ban_file: None,
            bans: Vec::new(),
            key_file: None,
            key: None,
            progress: Keeping::Forget,
            progress_folder: None,
            rules: Rules::ALLOWED,
            game_settings: GameSettings::DEFAULT,
            mods_folder: None,
            standalone: Standalone::default(),
        }
    }
}

/// What was wrong with a config file, and on which line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "config line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ConfigError {}

/// Parses `value` as a number from `low` to `high`.
fn number<T>(value: &str, low: T, high: T) -> Result<T, String>
where
    T: std::str::FromStr + PartialOrd + fmt::Display + Copy,
{
    let parsed: T = value
        .parse()
        .map_err(|_| format!("{value} is not a number"))?;
    // Not `parsed < low || parsed > high`, which lets through `nan`, that is neither.
    if !(low <= parsed && parsed <= high) {
        return Err(format!("{value} is outside {low} to {high}"));
    }
    Ok(parsed)
}

/// `text` without the mark some editors put at the start of a file to say it is UTF-8, as
/// Notepad's "UTF-8 with BOM" does: it is no part of the first line, which would otherwise
/// be refused for it.
#[must_use]
pub fn without_mark(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// The lines of a settings or ban file that say something, each with its line number from 1:
/// a `#` and what follows it are a comment, and blank lines are skipped. The two files are read
/// alike, so that what one accepts the other does.
pub fn content_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    without_mark(text)
        .lines()
        .enumerate()
        .filter_map(|(index, raw)| {
            let content = raw.split('#').next().unwrap_or_default().trim();
            (!content.is_empty()).then_some((index + 1, content))
        })
}

impl Config {
    /// Reads settings from `text`; anything not set keeps its default.
    ///
    /// # Errors
    /// Fails on an unknown or repeated key, a line without `=`, or a value out of range.
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let mut config = Self::default();
        let mut seen: Vec<&str> = Vec::new();
        for (line, content) in content_lines(text) {
            let error = |message: String| ConfigError { line, message };
            let (key, value) = content
                .split_once('=')
                .ok_or_else(|| error("expected key = value".to_owned()))?;
            let (key, value) = (key.trim(), value.trim());
            if seen.contains(&key) {
                return Err(error(format!("{key} is set twice")));
            }
            seen.push(key);
            config.set(key, value).map_err(error)?;
        }
        Ok(config)
    }

    /// Writes every setting with its help as comments, in a file `parse` reads back as `self`.
    /// `bans` is not written: it comes from the ban file.
    #[must_use]
    pub fn format(&self) -> String {
        let mut text = FILE_HEADER.to_owned();
        self.write_settings(&mut text, &SETTINGS);
        text.push_str(STANDALONE_HEADER);
        self.write_settings(&mut text, &STANDALONE);
        text
    }

    /// Adds `settings` to `text`, each with its help as comments above it.
    fn write_settings(&self, text: &mut String, settings: &[Setting]) {
        for setting in settings {
            text.push('\n');
            for line in setting.help.lines() {
                text.push_str("# ");
                text.push_str(line);
                text.push('\n');
            }
            let value = self.value(setting.key).unwrap_or_default();
            let line = format!("{} = {value}", setting.key);
            text.push_str(line.trim_end());
            text.push('\n');
        }
    }

    /// A setting's value as a config file writes it, or None for an unknown key.
    #[must_use]
    pub fn value(&self, key: &str) -> Option<String> {
        if let Some(rule) = rule_of_setting(key) {
            return Some(yes_no(self.rules.allows(rule)).to_owned());
        }
        if let Some(setting) = GameSetting::named(key) {
            return Some(self.game_settings.value(setting).to_owned());
        }
        Some(match key {
            "max_players" => self.max_players.to_string(),
            "player_timeout_seconds" => self.player_timeout.as_secs().to_string(),
            "max_hit_distance" => self.max_hit_distance.to_string(),
            "min_hit_interval_ms" => self.min_hit_interval.as_millis().to_string(),
            "flag_speed" => self.flag_speed.to_string(),
            "jump_distance" => self.jump_distance.to_string(),
            "jumps_per_minute" => self.jumps_per_minute.to_string(),
            "packets_per_second" => self.packets_per_second.to_string(),
            "joins_per_second" => self.joins_per_second.to_string(),
            "password" => self.password.clone(),
            "host_password" => self.host_password.clone(),
            "ban_file" => self
                .ban_file
                .as_ref()
                .map_or_default(|path| path.display().to_string()),
            "key_file" => self
                .key_file
                .as_ref()
                .map_or_default(|path| path.display().to_string()),
            "progress" => self.progress.word().to_owned(),
            "mods_folder" => self
                .mods_folder
                .as_ref()
                .map_or_default(|path| path.display().to_string()),
            "listen" => self.standalone.listen.to_string(),
            "invite_address" => self.standalone.invite_address.clone(),
            "open_port" => yes_no(self.standalone.open_port).to_owned(),
            "log_file" => self
                .standalone
                .log_file
                .as_ref()
                .map_or_default(|path| path.display().to_string()),
            "reports" => yes_no(self.standalone.reports).to_owned(),
            _ => return None,
        })
    }

    /// Sets one setting from its text, as a config file line would.
    ///
    /// # Errors
    /// Fails, with a message for the server's owner, on an unknown key or a value that is out
    /// of range or that a config file could not hold: one with `#` or with spaces around it.
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        // A file cuts a value at `#` and trims it, so such a value would not read back the same.
        if value.contains('#') {
            return Err(format!("{key} cannot contain #, which starts a comment"));
        }
        if value.trim() != value {
            return Err(format!("{key} cannot start or end with a space"));
        }
        if let Some(rule) = rule_of_setting(key) {
            self.rules = self.rules.with(rule, yes_or_no(key, value)?);
            return Ok(());
        }
        if let Some(setting) = GameSetting::named(key) {
            self.game_settings = self
                .game_settings
                .with(setting, value)
                .ok_or_else(|| format!("{key} is {}, not {value}", setting.values()))?;
            return Ok(());
        }
        match key {
            "max_players" => self.max_players = number(value, 1, MAX_PLAYERS)?,
            "player_timeout_seconds" => {
                self.player_timeout = Duration::from_secs(number(value, 1, 60)?);
            }
            "max_hit_distance" => self.max_hit_distance = number(value, 50.0, 5000.0)?,
            "min_hit_interval_ms" => {
                self.min_hit_interval = Duration::from_millis(number(value, 0, 2000)?);
            }
            "flag_speed" => self.flag_speed = number(value, 100.0, 1_000_000.0)?,
            "jump_distance" => self.jump_distance = number(value, 100.0, 1_000_000.0)?,
            "jumps_per_minute" => self.jumps_per_minute = number(value, 1, 10_000)?,
            "packets_per_second" => self.packets_per_second = number(value, 40, 1000)?,
            "joins_per_second" => self.joins_per_second = number(value, 1, 1000)?,
            // Everything after `=`, trimmed; it cannot contain `#`, which starts a comment.
            "password" => value.clone_into(&mut self.password),
            "host_password" => {
                // What a bridge can send: anything else would never match what one gives.
                if !is_sendable_host_password(value.as_bytes()) {
                    return Err(format!(
                        "the host password must be at most {MAX_HOST_PASSWORD_LENGTH} plain \
                         characters (letters, digits, punctuation and spaces)"
                    ));
                }
                value.clone_into(&mut self.host_password);
            }
            "ban_file" if !value.is_empty() => self.ban_file = Some(PathBuf::from(value)),
            "ban_file" => self.ban_file = None,
            "key_file" if !value.is_empty() => self.key_file = Some(PathBuf::from(value)),
            "key_file" => self.key_file = None,
            "progress" => self.progress = Keeping::parse(value)?,
            "mods_folder" if !value.is_empty() => self.mods_folder = Some(PathBuf::from(value)),
            "mods_folder" => self.mods_folder = None,
            "listen" => {
                self.standalone.listen = value.parse().map_err(|_| {
                    format!("listen is an address and port, such as 0.0.0.0:41313, not {value}")
                })?;
            }
            "invite_address" if value.contains(char::is_whitespace) => {
                return Err("invite_address is one name or address, with no spaces".to_owned());
            }
            "invite_address" => value.clone_into(&mut self.standalone.invite_address),
            "open_port" => self.standalone.open_port = yes_or_no(key, value)?,
            "log_file" if !value.is_empty() => {
                self.standalone.log_file = Some(PathBuf::from(value));
            }
            "log_file" => self.standalone.log_file = None,
            "reports" => self.standalone.reports = yes_or_no(key, value)?,
            _ => return Err(format!("unknown setting {key}")),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Config, Keeping, PATH_SETTINGS, SECRET_SETTINGS, SETTINGS, STANDALONE, Standalone,
    };
    use b3313_protocol::{GameSettings, Knockback, Rule, Rules};
    use std::time::Duration;

    #[test]
    fn the_secret_and_path_settings_are_settings() {
        for key in SECRET_SETTINGS.iter().chain(&PATH_SETTINGS) {
            let known = SETTINGS.iter().chain(&STANDALONE).any(|s| s.key == *key);
            assert!(known, "{key}");
        }
    }

    #[test]
    fn settings_override_defaults_and_comments_are_ignored() {
        let config = Config::parse(
            "# Small private game\n\
             max_players = 4\n\
             \n\
             player_timeout_seconds=10   # slow links\n\
             min_hit_interval_ms = 300\n",
        );
        let expected = Config {
            max_players: 4,
            player_timeout: Duration::from_secs(10),
            min_hit_interval: Duration::from_millis(300),
            ..Config::default()
        };
        assert_eq!(config, Ok(expected));
        assert_eq!(Config::parse(""), Ok(Config::default()));
    }

    #[test]
    fn the_player_limit_is_the_protocols_in_the_help_and_the_check() {
        let help = super::SETTINGS
            .iter()
            .find(|setting| setting.key == "max_players")
            .map(|setting| setting.help);
        let limit = b3313_protocol::MAX_PLAYERS;
        assert!(help.is_some_and(|help| help.contains(&format!("(1-{limit})"))));
        assert!(Config::parse(&format!("max_players = {limit}")).is_ok());
        assert!(Config::parse(&format!("max_players = {}", limit + 1)).is_err());
    }

    #[test]
    fn a_file_saved_with_a_mark_at_its_start_is_read_all_the_same() {
        // As Notepad's "UTF-8 with BOM" writes one.
        let config = Config::parse("\u{feff}# Settings\nmax_players = 4\n");
        assert_eq!(config.map(|config| config.max_players).ok(), Some(4));
    }

    #[test]
    fn the_example_file_is_valid_and_shows_the_defaults() {
        let example = include_str!("../server.example.conf");
        assert_eq!(Config::parse(example), Ok(Config::default()));
        // Kept identical, so the example documents every setting `format` knows.
        assert_eq!(example.replace("\r\n", "\n"), Config::default().format());
    }

    #[test]
    fn a_formatted_config_reads_back_with_every_setting_changed() {
        let changed = Config {
            max_players: 3,
            player_timeout: Duration::from_secs(9),
            max_hit_distance: 612.5,
            min_hit_interval: Duration::from_millis(40),
            flag_speed: 9100.0,
            jump_distance: 1500.0,
            jumps_per_minute: 7,
            packets_per_second: 200,
            joins_per_second: 2,
            password: "open sesame".to_owned(),
            host_password: "my own".to_owned(),
            ban_file: Some("bans here.txt".into()),
            bans: Vec::new(),
            key_file: Some("my server.key".into()),
            key: None,
            progress: Keeping::Own,
            // Named by whoever runs the server, not by its settings file.
            progress_folder: None,
            rules: Rules::ALLOWED
                .with(Rule::Warps, false)
                .with(Rule::Bots, false)
                .with(Rule::Hits, false),
            game_settings: GameSettings {
                bumping: false,
                knockback: Knockback::Weak,
                stay_on_star: true,
                pause_anywhere: true,
                nametags: false,
            },
            mods_folder: Some("my mods".into()),
            standalone: Standalone {
                listen: "[::]:5000".parse().unwrap_or(super::DEFAULT_LISTEN),
                invite_address: "home.example:6000".to_owned(),
                open_port: false,
                log_file: Some("logs/server log.txt".into()),
                reports: true,
            },
        };
        assert_eq!(Config::parse(&changed.format()), Ok(changed));
    }

    #[test]
    fn what_becomes_of_progress_is_one_of_three_words() {
        assert_eq!(Config::default().progress, Keeping::Forget);
        for keeping in Keeping::ALL {
            let line = format!("progress = {}", keeping.word());
            let read = Config::parse(&line).map(|config| config.progress);
            assert_eq!(read, Ok(keeping));
        }
        // In any case of its letters, as a person may type it.
        let read = Config::parse("progress = Own").map(|config| config.progress);
        assert_eq!(read, Ok(Keeping::Own));
        let refused = Config::parse("progress = yes").err();
        assert!(
            refused.is_some_and(|error| error.message.contains("forget, keep or own")),
            "a word of the setting it replaced is not taken for one of these"
        );
    }

    /// Every rule a session has is a setting of its own, allowed unless the file says no.
    #[test]
    fn each_rule_is_allowed_unless_its_setting_says_no() {
        for rule in Rule::ALL {
            let key = format!("allow_{}", rule.word());
            assert!(
                super::SETTINGS.iter().any(|setting| setting.key == key),
                "{key}"
            );
            assert!(Config::default().rules.allows(rule), "{key}");
            let off = Config::parse(&format!("{key} = no")).map(|config| config.rules);
            assert_eq!(off, Ok(Rules::ALLOWED.with(rule, false)), "{key}");
            assert!(Config::parse(&format!("{key} = maybe")).is_err(), "{key}");
        }
        assert!(Config::parse("allow_dancing = no").is_err());
    }

    #[test]
    fn a_game_setting_reads_its_own_words_and_no_others() {
        let config = Config::parse("knockback = Strong\non_star = stay\nnametags = no\n");
        let read = config.map(|config| config.game_settings);
        assert_eq!(
            read.map(|settings| (settings.knockback, settings.stay_on_star, settings.nametags)),
            Ok((Knockback::Strong, true, false))
        );
        for line in ["knockback = yes", "on_star = no", "bumping = stay"] {
            assert!(Config::parse(line).is_err(), "{line}");
        }
    }

    #[test]
    fn yes_and_no_are_written_as_people_write_them() {
        let config = Config::parse("open_port = Off\nreports = on\n");
        let standalone = config.map(|config| config.standalone).ok();
        assert_eq!(
            standalone.as_ref().map(|s| (s.open_port, s.reports)),
            Some((false, true))
        );
        let refused = Config::parse("open_port = maybe")
            .err()
            .map(|error| error.message);
        assert!(refused.is_some_and(|message| message.contains("yes or no")));
    }

    #[test]
    fn set_refuses_values_a_file_could_not_hold() {
        let mut config = Config::default();
        for (key, value, fragment) in [
            ("password", "a#b", "#"),
            ("password", " padded", "space"),
            ("ban_file", "bans.txt ", "space"),
            ("colour", "red", "unknown"),
        ] {
            let message = config.set(key, value).err().unwrap_or_default();
            assert!(message.contains(fragment), "{key} = {value:?}: {message}");
        }
        assert_eq!(config, Config::default(), "refused values change nothing");
        assert_eq!(config.set("password", "fine"), Ok(()));
        assert_eq!(config.password, "fine");
    }

    #[test]
    fn mistakes_are_reported_with_their_line() {
        for (text, line, fragment) in [
            ("max_players = 17", 1, "outside"),
            ("\nmax_players = many", 2, "not a number"),
            ("max_player = 4", 1, "unknown setting"),
            ("max_players 4", 1, "expected"),
            ("max_players = 4\nmax_players = 5", 2, "twice"),
            ("max_hit_distance = 1e9", 1, "outside"),
            ("flag_speed = nan", 1, "outside"),
            ("host_password = pässword", 1, "plain characters"),
        ] {
            let error = Config::parse(text).err();
            assert_eq!(error.as_ref().map(|e| e.line), Some(line), "{text}");
            let message = error.map_or_default(|e| e.message);
            assert!(message.contains(fragment), "{text}: {message}");
        }
    }
}
