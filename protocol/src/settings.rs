//! A session's game settings: how the game itself plays, as each session's host or the server's
//! owner decides, and as sm64coopdx's host settings do. The server sends them whole to every
//! bridge that listed `Feature::Settings` (`Packet::Settings`), and each bridge hands them to
//! its game. Unlike a rule, no program refuses anything for them: each player's own game
//! plays by them, and a game changed to ignore them plays its own way.
//!
//! A setting more is a variant of `Setting`, a field of `GameSettings` and a place in each of
//! the functions below; its bit or byte on the wire is its own.

/// How hard a player's hit throws another player.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Knockback {
    Weak,
    #[default]
    Normal,
    Strong,
}

impl Knockback {
    const fn code(self) -> u8 {
        match self {
            Self::Normal => 0,
            Self::Weak => 1,
            Self::Strong => 2,
        }
    }

    const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Normal),
            1 => Some(Self::Weak),
            2 => Some(Self::Strong),
            _ => None,
        }
    }

    const fn word(self) -> &'static str {
        match self {
            Self::Weak => "weak",
            Self::Normal => "normal",
            Self::Strong => "strong",
        }
    }
}

/// One of the settings, by the word the chat's commands, the console's and the server's
/// settings file name it by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Setting {
    /// Players pushing each other.
    Bumping,
    /// How hard a player's hit throws another.
    Knockback,
    /// Whether a star takes a player out of the level.
    OnStar,
    /// Pausing where the game does not allow it.
    PauseAnywhere,
    /// Skipping the game's opening.
    SkipIntro,
    /// Names drawn over the other players.
    Nametags,
}

impl Setting {
    /// Every setting, in the order they are listed.
    pub const ALL: [Self; 6] = [
        Self::Bumping,
        Self::Knockback,
        Self::OnStar,
        Self::PauseAnywhere,
        Self::SkipIntro,
        Self::Nametags,
    ];

    /// The word the setting is named by.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Bumping => "bumping",
            Self::Knockback => "knockback",
            Self::OnStar => "on_star",
            Self::PauseAnywhere => "pause_anywhere",
            Self::SkipIntro => "skip_intro",
            Self::Nametags => "nametags",
        }
    }

    /// The setting a word names, in any case of its letters.
    #[must_use]
    pub fn named(word: &str) -> Option<Self> {
        let word = word.trim();
        Self::ALL
            .into_iter()
            .find(|setting| setting.word().eq_ignore_ascii_case(word))
    }

    /// What the setting covers, in a few words after its name, as a player reads it.
    #[must_use]
    pub const fn covers(self) -> &'static str {
        match self {
            Self::Bumping => "players pushing each other",
            Self::Knockback => "how hard a player's hit throws another",
            Self::OnStar => "leaving the level after a star, or staying in it",
            Self::PauseAnywhere => "pausing where the game does not allow it",
            Self::SkipIntro => "skipping the game's opening",
            Self::Nametags => "names drawn over the players",
        }
    }

    /// The values the setting takes, as the commands list them.
    #[must_use]
    pub const fn values(self) -> &'static str {
        match self {
            Self::Bumping | Self::PauseAnywhere | Self::SkipIntro | Self::Nametags => "yes/no",
            Self::Knockback => "weak/normal/strong",
            Self::OnStar => "leave/stay",
        }
    }
}

/// How the game plays in a session. Each is as the game plays on its own, unless a session's
/// server settings or its host say otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is one setting of its own, as a host sets it, and goes to the game as a bit"
)]
pub struct GameSettings {
    pub bumping: bool,
    pub knockback: Knockback,
    /// Whether a player stays in the level after a star, rather than leaving it.
    pub stay_on_star: bool,
    pub pause_anywhere: bool,
    pub skip_intro: bool,
    pub nametags: bool,
}

/// In the first byte on the wire, a bit is set for a setting's choice that is not its default.
const BUMPING_OFF: u8 = 1;
const STAY_ON_STAR: u8 = 2;
const PAUSE_ANYWHERE: u8 = 4;
const SKIP_INTRO: u8 = 8;
const NAMETAGS_OFF: u8 = 16;
const KNOWN_FLAGS: u8 = BUMPING_OFF | STAY_ON_STAR | PAUSE_ANYWHERE | SKIP_INTRO | NAMETAGS_OFF;

impl GameSettings {
    /// The game as it plays on its own, which a bridge keeps until a server tells it more.
    pub const DEFAULT: Self = Self {
        bumping: true,
        knockback: Knockback::Normal,
        stay_on_star: false,
        pause_anywhere: false,
        skip_intro: false,
        nametags: true,
    };

    /// The two bytes that carry them on the wire, and into the game's mailbox: the flags of
    /// the choices that are not the default, then the knockback's code.
    #[must_use]
    pub const fn encode(self) -> [u8; 2] {
        let mut flags = 0;
        if !self.bumping {
            flags |= BUMPING_OFF;
        }
        if self.stay_on_star {
            flags |= STAY_ON_STAR;
        }
        if self.pause_anywhere {
            flags |= PAUSE_ANYWHERE;
        }
        if self.skip_intro {
            flags |= SKIP_INTRO;
        }
        if !self.nametags {
            flags |= NAMETAGS_OFF;
        }
        [flags, self.knockback.code()]
    }

    /// The settings two bytes on the wire carry, if no bit is set that is no setting's and the
    /// knockback is one.
    #[must_use]
    pub const fn decode(bytes: [u8; 2]) -> Option<Self> {
        let [flags, knockback] = bytes;
        if flags & !KNOWN_FLAGS != 0 {
            return None;
        }
        let Some(knockback) = Knockback::from_code(knockback) else {
            return None;
        };
        Some(Self {
            bumping: flags & BUMPING_OFF == 0,
            knockback,
            stay_on_star: flags & STAY_ON_STAR != 0,
            pause_anywhere: flags & PAUSE_ANYWHERE != 0,
            skip_intro: flags & SKIP_INTRO != 0,
            nametags: flags & NAMETAGS_OFF == 0,
        })
    }

    /// The word of `setting`'s value now.
    #[must_use]
    pub const fn value(self, setting: Setting) -> &'static str {
        const fn yes_no(on: bool) -> &'static str {
            if on { "yes" } else { "no" }
        }
        match setting {
            Setting::Bumping => yes_no(self.bumping),
            Setting::Knockback => self.knockback.word(),
            Setting::OnStar => {
                if self.stay_on_star {
                    "stay"
                } else {
                    "leave"
                }
            }
            Setting::PauseAnywhere => yes_no(self.pause_anywhere),
            Setting::SkipIntro => yes_no(self.skip_intro),
            Setting::Nametags => yes_no(self.nametags),
        }
    }

    /// These settings with `setting` given the value a word names, in any case of its letters;
    /// none if the word is no value of that setting.
    #[must_use]
    pub fn with(self, setting: Setting, word: &str) -> Option<Self> {
        let word = word.trim().to_ascii_lowercase();
        let yes_no = match word.as_str() {
            "yes" => Some(true),
            "no" => Some(false),
            _ => None,
        };
        let mut next = self;
        match setting {
            Setting::Bumping => next.bumping = yes_no?,
            Setting::Knockback => {
                next.knockback = match word.as_str() {
                    "weak" => Knockback::Weak,
                    "normal" => Knockback::Normal,
                    "strong" => Knockback::Strong,
                    _ => return None,
                };
            }
            Setting::OnStar => {
                next.stay_on_star = match word.as_str() {
                    "leave" => false,
                    "stay" => true,
                    _ => return None,
                };
            }
            Setting::PauseAnywhere => next.pause_anywhere = yes_no?,
            Setting::SkipIntro => next.skip_intro = yes_no?,
            Setting::Nametags => next.nametags = yes_no?,
        }
        Some(next)
    }
}

impl Default for GameSettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[cfg(test)]
mod tests {
    use super::{GameSettings, Knockback, Setting};

    #[test]
    fn the_default_is_no_flags_and_normal_knockback() {
        assert_eq!(GameSettings::DEFAULT.encode(), [0, 0]);
    }

    #[test]
    fn every_choice_reads_back() {
        let all = GameSettings {
            bumping: false,
            knockback: Knockback::Strong,
            stay_on_star: true,
            pause_anywhere: true,
            skip_intro: true,
            nametags: false,
        };
        assert_eq!(all.encode(), [31, 2]);
        assert_eq!(GameSettings::decode(all.encode()), Some(all));
        assert_eq!(
            GameSettings::decode([0, 1]).map(|settings| settings.knockback),
            Some(Knockback::Weak)
        );
    }

    #[test]
    fn an_unknown_bit_or_knockback_is_refused() {
        assert_eq!(GameSettings::decode([32, 0]), None);
        assert_eq!(GameSettings::decode([0, 3]), None);
    }

    #[test]
    fn a_setting_is_named_and_set_in_any_case() {
        assert_eq!(Setting::named(" On_Star "), Some(Setting::OnStar));
        assert_eq!(Setting::named("rules"), None);
        let set = GameSettings::DEFAULT.with(Setting::Knockback, "STRONG");
        assert_eq!(set.map(|s| s.knockback), Some(Knockback::Strong));
        assert_eq!(GameSettings::DEFAULT.with(Setting::Knockback, "yes"), None);
        assert_eq!(GameSettings::DEFAULT.with(Setting::Bumping, "stay"), None);
        for setting in Setting::ALL {
            assert_eq!(
                GameSettings::DEFAULT.with(setting, GameSettings::DEFAULT.value(setting)),
                Some(GameSettings::DEFAULT)
            );
        }
    }
}
