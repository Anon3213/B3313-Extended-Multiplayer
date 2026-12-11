//! The player's own settings as the panel saves them (`panel.conf` in `files::folder`), for
//! `b3313-bridge`, which plays with them wherever its command line says nothing else, as the
//! panel would. The panel writes the file (`panel/src/preferences.rs`), and a test of the
//! panel's checks that this reads what it writes.

use crate::server_mods::{Choices, Taking, from_hex};
use crate::text::ChatSize;
use crate::typing::{
    DEFAULT_CHAT_KEY, DEFAULT_CHAT_LINES, DEFAULT_CHAT_SECONDS, DEFAULT_MAP_KEY, chat_key,
    chat_lines, chat_seconds,
};
use b3313_protocol::Outfit;
use b3313_protocol::secure::split_join_code;
use std::path::PathBuf;

/// The server the player joined last, as the panel lists it first among its recent ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastServer {
    /// Its address, or its join code once its key is known.
    pub address: String,
    /// Kept only if the player let the panel remember them.
    pub password: Option<String>,
    pub host_password: Option<String>,
}

impl LastServer {
    /// Whether `server`, an address or a join code, is this server: at the same address, and
    /// with the same key where both name one. The panel saves a join code once it knows the
    /// key, so the text alone would miss the address typed as it was first joined.
    #[must_use]
    pub fn is(&self, server: &str) -> bool {
        let (place, key) = split_join_code(server).unwrap_or((server, None));
        let (kept_place, kept_key) =
            split_join_code(&self.address).unwrap_or((self.address.as_str(), None));
        place == kept_place && (key.is_none() || kept_key.is_none() || key == kept_key)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent on/off preferences of the player's, each its own switch"
)]
pub struct PlayerSettings {
    /// The multiplayer ROM the player plays.
    pub rom: Option<PathBuf>,
    /// Their Super Mario 64 ROM and B3313 patch, which the ROM is built again from when it is
    /// older than this program.
    pub sources: Option<(PathBuf, PathBuf)>,
    /// The recompiled game they play in place of Parallel Launcher's emulator, if they chose it.
    pub recomp: Option<PathBuf>,
    /// Empty leaves the name to the server.
    pub name: String,
    pub outfit: Option<Outfit>,
    pub chat_key: Option<char>,
    pub chat_seconds: u8,
    pub chat_lines: u8,
    pub chat_on_hover: bool,
    pub chat_size: ChatSize,
    pub minimap: bool,
    pub map_key: Option<char>,
    pub health: bool,
    pub timer: bool,
    pub bot_port: Option<u16>,
    /// What they do with the Lua mods a server offers, and what they chose of those offered
    /// before: `server_mods`, and a `mod_taken` or `mod_refused` line for each mod's hash.
    pub server_mods: Taking,
    pub mod_choices: Choices,
    pub last_server: Option<LastServer>,
}

impl Default for PlayerSettings {
    fn default() -> Self {
        Self {
            rom: None,
            sources: None,
            recomp: None,
            name: String::new(),
            outfit: None,
            chat_key: Some(DEFAULT_CHAT_KEY),
            chat_seconds: DEFAULT_CHAT_SECONDS,
            chat_lines: DEFAULT_CHAT_LINES,
            chat_on_hover: false,
            chat_size: ChatSize::default(),
            minimap: true,
            map_key: Some(DEFAULT_MAP_KEY),
            health: true,
            timer: true,
            bot_port: None,
            server_mods: Taking::default(),
            mod_choices: Choices::new(),
            last_server: None,
        }
    }
}

impl PlayerSettings {
    /// Reads the settings from the panel's file, or the defaults where it has none: as the
    /// panel does, a value it cannot read keeps its default.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        let (mut sm64_rom, mut patch) = (None, None);
        let flag = |value: &str, kept: bool| match value {
            "true" => true,
            "false" => false,
            _ => kept,
        };
        for (key, value) in text
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(key, value)| (key.trim(), value.trim()))
        {
            match key {
                "rom" if !value.is_empty() => settings.rom = Some(PathBuf::from(value)),
                "recomp" if !value.is_empty() => settings.recomp = Some(PathBuf::from(value)),
                "sm64_rom" if !value.is_empty() => sm64_rom = Some(PathBuf::from(value)),
                "b3313_patch" if !value.is_empty() => patch = Some(PathBuf::from(value)),
                "player_name" => value.clone_into(&mut settings.name),
                "player_color" => settings.outfit = Outfit::named(value),
                "chat_key" => settings.chat_key = chat_key(value),
                "chat_seconds" => {
                    settings.chat_seconds = chat_seconds(value).unwrap_or(settings.chat_seconds);
                }
                "chat_lines" => {
                    settings.chat_lines = chat_lines(value).unwrap_or(settings.chat_lines);
                }
                "chat_on_hover" => settings.chat_on_hover = flag(value, settings.chat_on_hover),
                "chat_size" => settings.chat_size = ChatSize::named(value).unwrap_or_default(),
                "minimap" => settings.minimap = flag(value, settings.minimap),
                "map_key" => settings.map_key = chat_key(value),
                "health" => settings.health = flag(value, settings.health),
                "timer" => settings.timer = flag(value, settings.timer),
                "bot_port" => settings.bot_port = value.parse().ok().filter(|&port| port != 0),
                "server_mods" => {
                    settings.server_mods = Taking::from_word(value).unwrap_or_default();
                }
                "mod_taken" | "mod_refused" => {
                    if let Some(hash) = from_hex(value) {
                        settings.mod_choices.insert(hash, key == "mod_taken");
                    }
                }
                // The first is the last joined; the passwords are of the server before them.
                "server" if !value.is_empty() && settings.last_server.is_none() => {
                    settings.last_server = Some(LastServer {
                        address: value.to_owned(),
                        password: None,
                        host_password: None,
                    });
                }
                "server" => break,
                "server_password" if !value.is_empty() => {
                    if let Some(server) = &mut settings.last_server {
                        server.password = Some(value.to_owned());
                    }
                }
                "server_host_password" if !value.is_empty() => {
                    if let Some(server) = &mut settings.last_server {
                        server.host_password = Some(value.to_owned());
                    }
                }
                _ => {}
            }
        }
        settings.sources = sm64_rom.zip(patch);
        settings
    }

    /// The settings the panel saved on this PC, or the defaults if it saved none.
    #[must_use]
    pub fn load() -> Self {
        crate::files::folder()
            .and_then(|folder| crate::files::read_settings(&folder.join("panel.conf")).ok())
            .map_or_else(Self::default, |text| Self::parse(&text))
    }
}

#[cfg(test)]
mod tests {
    use super::{LastServer, PlayerSettings};
    use crate::server_mods::{Choices, Taking};
    use b3313_protocol::secure::ServerKey;

    #[test]
    fn the_last_server_is_the_first_with_its_own_passwords() {
        let settings = PlayerSettings::parse(
            "server = here:1#KEY\nserver_password = in\nserver = there:2\n\
             server_password = other\n",
        );
        let first = LastServer {
            address: "here:1#KEY".to_owned(),
            password: Some("in".to_owned()),
            host_password: None,
        };
        assert_eq!(settings.last_server, Some(first));
    }

    #[test]
    fn the_last_server_is_known_by_its_address_with_or_without_its_key() -> Result<(), String> {
        let key = || {
            ServerKey::generate()
                .map(|key| key.public().to_string())
                .map_err(|error| error.to_string())
        };
        let (one, other) = (key()?, key()?);
        let last = LastServer {
            address: format!("here:1#{one}"),
            password: None,
            host_password: None,
        };
        assert!(last.is("here:1"));
        assert!(last.is(&format!("here:1#{one}")));
        assert!(
            !last.is(&format!("here:1#{other}")),
            "another server at that address"
        );
        assert!(!last.is("there:1"));
        Ok(())
    }

    #[test]
    fn what_cannot_be_read_keeps_its_default() {
        let settings = PlayerSettings::parse("chat_lines = 99\nminimap = maybe\nnot a line\n");
        assert_eq!(settings, PlayerSettings::default());
        let settings = PlayerSettings::parse("chat_key = off\nbot_port = 0\nsm64_rom = a.z64\n");
        assert_eq!(settings.chat_key, None);
        assert_eq!(settings.bot_port, None);
        assert_eq!(settings.sources, None, "a patch is needed too");
    }

    #[test]
    fn the_mods_offered_are_taken_as_the_player_chose_each_last() {
        let taken = "ab".repeat(32);
        let refused = "cd".repeat(32);
        let settings = PlayerSettings::parse(&format!(
            "server_mods = take\nmod_taken = {taken}\nmod_refused = {refused}\n\
             mod_taken = not a hash\nmod_refused = {taken}\n"
        ));
        assert_eq!(settings.server_mods, Taking::Take);
        let chosen = Choices::from([([0xAB; 32], false), ([0xCD; 32], false)]);
        assert_eq!(settings.mod_choices, chosen);
        let unknown = PlayerSettings::parse("server_mods = always\n");
        assert_eq!(unknown.server_mods, Taking::Ask);
    }
}
