//! The server settings being edited, checked by the server's own rules, and the file they are
//! kept in.

use b3313_server::Config;
use b3313_server::config::{SETTINGS, Standalone};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    /// Shown with the unit it counts in.
    Number {
        unit: &'static str,
    },
    /// Masked unless the user shows it.
    Password,
    Path,
    /// One of a few words, each chosen with a button: not a field to type in.
    Choice(&'static [Choice]),
}

/// One of the words a setting may be, as the editor offers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    /// The word a settings file has for it.
    pub value: &'static str,
    pub label: &'static str,
    /// What choosing it does, said under the buttons while it is the one chosen, and on hover.
    pub meaning: &'static str,
}

/// What a server does with what each version's players get together: the setting `progress`,
/// by the words `b3313_server::config::Keeping` has for it, which a test holds these to.
const PROGRESS: [Choice; 3] = [
    Choice {
        value: "forget",
        label: "Forgotten when the server stops",
        meaning: "What each version's players get together (stars, keys, switches and doors) is \
                  added to each player's own save, and given to whoever joins. The server \
                  forgets it when it stops.",
    },
    Choice {
        value: "keep",
        label: "Kept by the server",
        meaning: "As above, and the server also keeps it in a file beside its key, one for each \
                  version, so whoever joins is still given it after the server stops and starts \
                  again.",
    },
    Choice {
        value: "own",
        label: "The server's own save",
        meaning: "The save played here is this server's. Each player's game is started with a \
                  save of the server's that begins empty and is filled in as they join, and is \
                  closed when they leave; their own save is never touched. Emptying it starts \
                  everyone from nothing.",
    },
];

/// Whether players may warp about in their own games: the setting `allow_warps`.
const WARPS: [Choice; 2] = [
    Choice {
        value: "yes",
        label: "Allowed",
        meaning: "Players may warp about in their own games: /warp, /goto and /follow in the \
                  chat, and a bot's warps. The host can turn them off for a session with \
                  /forbid warps.",
    },
    Choice {
        value: "no",
        label: "Turned off",
        meaning: "Each player's own program refuses /warp, /goto and /follow, and a bot's \
                  warps, until the host allows them with /allow warps. A program changed to \
                  ignore it can, so this binds players who play fair.",
    },
];

/// Whether a program may play a player's game: the setting `allow_bots`.
const BOTS: [Choice; 2] = [
    Choice {
        value: "yes",
        label: "Allowed",
        meaning: "A program on a player's PC may play their game: a bot, Claude through the MCP \
                  server, or the panel's bot games. The host can turn them off for a session \
                  with /forbid bots.",
    },
    Choice {
        value: "no",
        label: "Turned off",
        meaning: "Each player's own program lets no bot play, and starts no bot game, until the \
                  host allows them with /allow bots. A program changed to ignore it can, so \
                  this binds players who play fair.",
    },
];

/// Whether players' hits land on one another: the setting `allow_hits`.
const HITS: [Choice; 2] = [
    Choice {
        value: "yes",
        label: "Allowed",
        meaning: "Players' punches, kicks and trips land on one another. The host can turn them \
                  off for a session with /forbid hits.",
    },
    Choice {
        value: "no",
        label: "Turned off",
        meaning: "The server refuses players' hits on one another, but those a game being played \
                  counts, as a hunter's on a runner, until the host allows them with /allow hits. \
                  The server does it itself, so no player's program can get around it.",
    },
];

/// Whether the recompiled game's mods share what they keep: the setting `allow_mods`.
const MODS: [Choice; 2] = [
    Choice {
        value: "yes",
        label: "Shared",
        meaning: "Games that run the same Lua mod in the recompiled game share its tables and \
                  messages, as in sm64coopdx. The host can turn it off for a session with \
                  /forbid mods.",
    },
    Choice {
        value: "no",
        label: "Turned off",
        meaning: "The server shares nothing of any mod, and each game plays its mods alone, \
                  until the host allows them with /allow mods. The server does it itself, so no \
                  player's program can get around it.",
    },
];

/// Whether a game may write any of a mod's tables: the setting `allow_modwrites`.
const MOD_WRITES: [Choice; 2] = [
    Choice {
        value: "yes",
        label: "Any table",
        meaning: "A game running a mod writes any of its tables, as in sm64coopdx. The host can \
                  turn it off for a session with /forbid modwrites.",
    },
    Choice {
        value: "no",
        label: "Its own",
        meaning: "The server takes a game's writes to its own player's table alone, and to the \
                  mod's global table only from the game longest in the mod, so no game changes \
                  another's state, until the host allows it with /allow modwrites.",
    },
];

/// A choice of yes or no for one of the game's settings, as the editor offers it: `yes` and
/// `no` each with what it does, which the setting `key` (a `b3313_protocol::Setting`) names.
const fn yes_no(yes: &'static str, no: &'static str) -> [Choice; 2] {
    [
        Choice {
            value: "yes",
            label: "Yes",
            meaning: yes,
        },
        Choice {
            value: "no",
            label: "No",
            meaning: no,
        },
    ]
}

/// How the game plays, each the host's to change for a session with `/setting`; each player's
/// own game plays by them.
const BUMPING: [Choice; 2] = yes_no(
    "Players push each other, as in sm64coopdx.",
    "Players pass through each other.",
);
const PAUSE_ANYWHERE: [Choice; 2] = yes_no(
    "Players pause where the game does not allow it.",
    "The game allows pausing where it always did.",
);
const SKIP_INTRO: [Choice; 2] = yes_no(
    "Players' games skip the game's opening.",
    "Players' games play the game's opening.",
);
const NAMETAGS: [Choice; 2] = yes_no(
    "Players' names are drawn over them in each other's games.",
    "No names are drawn over the players.",
);
const KNOCKBACK: [Choice; 3] = [
    Choice {
        value: "weak",
        label: "Weak",
        meaning: "A player's hit throws another less far than the game's own.",
    },
    Choice {
        value: "normal",
        label: "Normal",
        meaning: "A player's hit throws another as far as the game's own.",
    },
    Choice {
        value: "strong",
        label: "Strong",
        meaning: "A player's hit throws another farther than the game's own.",
    },
];
const ON_STAR: [Choice; 2] = [
    Choice {
        value: "leave",
        label: "Leave the level",
        meaning: "A star takes a player out of the level, as the game does.",
    },
    Choice {
        value: "stay",
        label: "Stay in it",
        meaning: "A player stays in the level after a star.",
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field {
    /// The setting's key in a config file.
    pub key: &'static str,
    pub label: &'static str,
    pub kind: FieldKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Group {
    pub title: &'static str,
    /// Said under the title, where the group as a whole wants a word.
    pub detail: Option<&'static str>,
    pub fields: &'static [Field],
}

/// Under "Advanced": why its settings are there and not with the others, for a user who
/// hosts from the panel and would otherwise wonder what to type.
const ADVANCED_DETAIL: &str = "Leave these as they are unless you run a server without this \
    panel. When you host here and join on Play, the panel makes you the host by itself, with a \
    host password it makes up and never shows. To let another player be the host, pass the role \
    on with /host <player> in the chat, or name them with /host <player> in the Server chat: no \
    password is needed for either.";

const fn number(key: &'static str, label: &'static str, unit: &'static str) -> Field {
    Field {
        key,
        label,
        kind: FieldKind::Number { unit },
    }
}

/// How the editor lays the settings out; every one of `SETTINGS` appears once.
pub const GROUPS: [Group; 8] = [
    Group {
        title: "Session",
        detail: None,
        fields: &[
            number("max_players", "Player limit", "players"),
            number("player_timeout_seconds", "Timeout", "seconds"),
            Field {
                key: "password",
                label: "Password",
                kind: FieldKind::Password,
            },
            Field {
                key: "progress",
                label: "Shared progress",
                kind: FieldKind::Choice(&PROGRESS),
            },
            Field {
                key: "allow_warps",
                label: "Warps",
                kind: FieldKind::Choice(&WARPS),
            },
            Field {
                key: "allow_bots",
                label: "Bots",
                kind: FieldKind::Choice(&BOTS),
            },
        ],
    },
    Group {
        title: "Combat",
        detail: None,
        fields: &[
            Field {
                key: "allow_hits",
                label: "Hits between players",
                kind: FieldKind::Choice(&HITS),
            },
            number("max_hit_distance", "Hit reach", "units"),
            number("min_hit_interval_ms", "Time between hits", "ms"),
        ],
    },
    Group {
        title: "Game settings",
        detail: Some(
            "How the game plays in a session, as sm64coopdx's host settings do. Each player's own game plays by them, and the host changes them for a session with /setting.",
        ),
        fields: &[
            Field {
                key: "bumping",
                label: "Bumping",
                kind: FieldKind::Choice(&BUMPING),
            },
            Field {
                key: "knockback",
                label: "Knockback",
                kind: FieldKind::Choice(&KNOCKBACK),
            },
            Field {
                key: "on_star",
                label: "After a star",
                kind: FieldKind::Choice(&ON_STAR),
            },
            Field {
                key: "pause_anywhere",
                label: "Pause anywhere",
                kind: FieldKind::Choice(&PAUSE_ANYWHERE),
            },
            Field {
                key: "skip_intro",
                label: "Skip the intro",
                kind: FieldKind::Choice(&SKIP_INTRO),
            },
            Field {
                key: "nametags",
                label: "Nametags",
                kind: FieldKind::Choice(&NAMETAGS),
            },
        ],
    },
    Group {
        title: "Mods",
        detail: None,
        fields: &[
            Field {
                key: "allow_mods",
                label: "Mods' shared data",
                kind: FieldKind::Choice(&MODS),
            },
            Field {
                key: "allow_modwrites",
                label: "Who writes a mod's tables",
                kind: FieldKind::Choice(&MOD_WRITES),
            },
        ],
    },
    Group {
        title: "Movement checks",
        detail: None,
        fields: &[
            number("flag_speed", "Flag speed", "units/s"),
            number("jump_distance", "Jump distance", "units"),
            number("jumps_per_minute", "Jumps allowed", "per minute"),
        ],
    },
    Group {
        title: "Rate limits",
        detail: None,
        fields: &[
            number("packets_per_second", "Messages per player", "per second"),
            number("joins_per_second", "Join attempts", "per second"),
        ],
    },
    Group {
        title: "Bans",
        detail: None,
        fields: &[Field {
            key: "ban_file",
            label: "Ban file",
            kind: FieldKind::Path,
        }],
    },
    Group {
        title: "Advanced",
        detail: Some(ADVANCED_DETAIL),
        fields: &[
            Field {
                key: "host_password",
                label: "Host password",
                kind: FieldKind::Password,
            },
            Field {
                key: "key_file",
                label: "Key file",
                kind: FieldKind::Path,
            },
            Field {
                key: "mods_folder",
                label: "Mods offered",
                kind: FieldKind::Path,
            },
        ],
    },
];

/// What a setting does, as one paragraph.
#[must_use]
pub fn help(key: &str) -> String {
    SETTINGS
        .iter()
        .find(|setting| setting.key == key)
        .map_or_default(|setting| setting.help.replace('\n', " "))
}

type Values = BTreeMap<&'static str, String>;

fn values_of(config: &Config) -> Values {
    SETTINGS
        .iter()
        .map(|setting| (setting.key, config.value(setting.key).unwrap_or_default()))
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsForm {
    values: Values,
    /// As last opened or saved, to tell whether there is anything to save.
    saved: Values,
    path: Option<PathBuf>,
    /// The settings only `b3313-server` reads, which the form does not show: kept as the file
    /// had them, so a file both run from is saved whole.
    standalone: Standalone,
}

impl SettingsForm {
    /// A form showing `config`, not yet saved anywhere.
    #[must_use]
    pub fn new(config: &Config) -> Self {
        let values = values_of(config);
        Self {
            saved: values.clone(),
            values,
            path: None,
            standalone: config.standalone.clone(),
        }
    }

    /// Reads a config file.
    ///
    /// # Errors
    /// Fails, naming the file and the line, if it cannot be read or holds an invalid setting.
    pub fn open(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        let config =
            Config::parse(&text).map_err(|error| format!("{}: {error}", path.display()))?;
        Ok(Self {
            path: Some(path.to_owned()),
            ..Self::new(&config)
        })
    }

    #[must_use]
    pub fn value(&self, key: &str) -> &str {
        self.values.get(key).map_or("", String::as_str)
    }

    pub fn set(&mut self, key: &str, text: &str) {
        if let Some(value) = self.values.get_mut(key) {
            text.clone_into(value);
        }
    }

    /// The fields whose values the server would refuse, with why.
    #[must_use]
    pub fn errors(&self) -> BTreeMap<&'static str, String> {
        let mut config = Config::default();
        self.values
            .iter()
            .filter_map(|(&key, value)| Some((key, config.set(key, value).err()?)))
            .collect()
    }

    /// The settings as the server would take them.
    ///
    /// # Errors
    /// Fails, with the first refused field's message, if any value is invalid.
    pub fn config(&self) -> Result<Config, String> {
        let mut config = Config {
            standalone: self.standalone.clone(),
            ..Config::default()
        };
        for (key, value) in &self.values {
            config.set(key, value)?;
        }
        Ok(config)
    }

    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.values != self.saved
    }

    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Writes the settings to `path`, which becomes the form's file.
    ///
    /// # Errors
    /// Fails if a value is invalid, so no file is written that the server would refuse, or if
    /// the file cannot be written.
    pub fn save_as(&mut self, path: &Path) -> Result<(), String> {
        let config = self.config()?;
        crate::preferences::replace_file(path, &config.format())
            .map_err(|error| format!("cannot save {}: {error}", path.display()))?;
        self.path = Some(path.to_owned());
        self.saved = self.values.clone();
        Ok(())
    }

    /// Puts back the values last opened or saved.
    pub fn revert(&mut self) {
        self.values = self.saved.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::{FieldKind, GROUPS, SettingsForm, help};
    use b3313_protocol::{Rule, Rules, Setting};
    use b3313_server::Config;
    use b3313_server::config::{Keeping, SETTINGS};
    use std::path::PathBuf;

    #[test]
    fn a_choice_offers_every_word_its_setting_takes_and_no_other() {
        let fields = GROUPS.iter().flat_map(|group| group.fields);
        let choices: Vec<_> = fields
            .filter_map(|field| match field.kind {
                FieldKind::Choice(choices) => Some((field.key, choices)),
                _ => None,
            })
            .collect();
        let offered_for = |key: &str| -> Vec<&str> {
            let found = choices.iter().find(|(field, _)| *field == key);
            let offered = found.map_or(&[][..], |(_, offered)| *offered);
            offered.iter().map(|choice| choice.value).collect()
        };
        assert_eq!(offered_for("progress"), Keeping::ALL.map(Keeping::word));
        // Each rule of a session is a choice of yes or no, and nothing else is one.
        let rules: Vec<String> = Rule::ALL
            .iter()
            .map(|rule| format!("allow_{}", rule.word()))
            .collect();
        for key in &rules {
            assert_eq!(offered_for(key), ["yes", "no"], "{key}");
        }
        // Each setting of the game is a choice of the words it takes, and no other.
        for setting in Setting::ALL {
            let words: Vec<&str> = setting.values().split('/').collect();
            assert_eq!(offered_for(setting.word()), words, "{}", setting.word());
        }
        let game = Setting::ALL.len();
        assert_eq!(choices.len(), 1 + rules.len() + game, "{choices:?}");
        // Each is a value the settings take, and a new form shows the default as chosen.
        for (key, _) in &choices {
            for word in offered_for(key) {
                let mut form = SettingsForm::new(&Config::default());
                form.set(key, word);
                assert!(form.config().is_ok(), "{key} = {word}");
            }
        }
        let form = SettingsForm::new(&Config::default());
        assert_eq!(form.value("progress"), Keeping::default().word());
        for key in &rules {
            assert_eq!(form.value(key), "yes", "{key}");
        }
        // Chosen, a rule is turned off in the settings the server is given.
        let mut form = SettingsForm::new(&Config::default());
        form.set("allow_bots", "no");
        let rules = form.config().map(|config| config.rules);
        assert_eq!(rules, Ok(Rules::ALLOWED.with(Rule::Bots, false)));
    }

    /// A field the editor masks or offers a file for is one the server says is a secret or a
    /// path, so that a report hides it.
    #[test]
    fn the_editors_secrets_and_paths_are_the_servers() {
        use b3313_server::config::{PATH_SETTINGS, SECRET_SETTINGS};
        for field in GROUPS.iter().flat_map(|group| group.fields) {
            let path = PATH_SETTINGS.contains(&field.key);
            let secret = SECRET_SETTINGS.contains(&field.key);
            assert_eq!(field.kind == FieldKind::Path, path, "{}", field.key);
            assert_eq!(field.kind == FieldKind::Password, secret, "{}", field.key);
        }
    }

    #[test]
    fn the_editor_shows_every_setting_once() {
        let mut shown: Vec<&str> = GROUPS
            .iter()
            .flat_map(|group| group.fields.iter().map(|field| field.key))
            .collect();
        shown.sort_unstable();
        let mut known: Vec<&str> = SETTINGS.iter().map(|setting| setting.key).collect();
        known.sort_unstable();
        assert_eq!(shown, known);
        assert!(help("flag_speed").contains("per second within one level"));
        assert!(!help("password").contains('\n'));
    }

    #[test]
    fn refused_values_are_reported_by_field_and_block_the_config() {
        let mut form = SettingsForm::new(&Config::default());
        form.set("max_players", "17");
        form.set("password", "has#hash");
        let errors = form.errors();
        let keys: Vec<&str> = errors.keys().copied().collect();
        assert_eq!(keys, ["max_players", "password"]);
        assert!(form.config().is_err());

        form.set("max_players", "4");
        form.set("password", "ok");
        let config = form.config();
        assert_eq!(config.map(|c| c.max_players), Ok(4));
        assert!(form.errors().is_empty());
    }

    /// A file path no other test uses, removed when dropped.
    struct ScratchFile(PathBuf);

    impl ScratchFile {
        fn new(name: &str) -> Self {
            let file = format!("b3313-panel-{name}-{}.conf", std::process::id());
            Self(std::env::temp_dir().join(file))
        }
    }

    impl Drop for ScratchFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn saved_settings_open_again_and_edits_mark_the_form_unsaved() -> Result<(), String> {
        let file = ScratchFile::new("round-trip");
        let mut form = SettingsForm::new(&Config::default());
        assert!(!form.is_dirty());
        form.set("max_players", "6");
        form.set("ban_file", "bans.txt");
        assert!(form.is_dirty());
        form.save_as(&file.0)?;
        assert!(!form.is_dirty());
        assert_eq!(form.path(), Some(file.0.as_path()));

        let opened = SettingsForm::open(&file.0)?;
        assert_eq!(opened, form);
        let config = opened.config()?;
        assert_eq!(config.max_players, 6);
        assert_eq!(config.ban_file, Some("bans.txt".into()));

        form.set("max_players", "7");
        form.revert();
        assert_eq!(form.value("max_players"), "6");
        Ok(())
    }

    #[test]
    fn settings_only_b3313_server_reads_are_saved_as_the_file_had_them() -> Result<(), String> {
        let file = ScratchFile::new("standalone");
        let written = std::fs::write(&file.0, "listen = 0.0.0.0:5000\nreports = yes\n");
        assert!(written.is_ok());
        let mut form = SettingsForm::open(&file.0)?;
        form.set("max_players", "6");
        form.save_as(&file.0)?;
        let saved = SettingsForm::open(&file.0)?.config()?;
        assert_eq!(saved.max_players, 6);
        assert_eq!(saved.standalone.listen.port(), 5000);
        assert!(saved.standalone.reports);
        Ok(())
    }

    #[test]
    fn invalid_settings_are_neither_saved_nor_opened() {
        let file = ScratchFile::new("invalid");
        let mut form = SettingsForm::new(&Config::default());
        form.set("joins_per_second", "0");
        assert!(form.save_as(&file.0).is_err());
        assert!(!file.0.exists(), "nothing written");

        let written = std::fs::write(&file.0, "max_players = 4\nmax_players = 5\n");
        assert!(written.is_ok());
        let error = SettingsForm::open(&file.0).err().unwrap_or_default();
        assert!(error.contains("line 2"), "{error}");
    }
}
