//! What the recompiled game's own menu has of the session, and what the player does there.
//!
//! The menu is the game's (its `src/lua/lua_menu`), and all it knows of the session it is given
//! here, over the link (`crate::mod_link`): what the menus are made of once (`lists_frame`: the
//! outfits, the rules, the levels a warp may go to), and how things stand each time that
//! changes (`State`). What the player does there comes back as one of three things (`FromGame`):
//!
//! - a line, as if typed in the chat, which is how the menu kicks, starts a game, warps or
//!   renames. The server judges it by the player's role as it judges any line, so the menu can
//!   do nothing that a player who types could not, and a changed game gains nothing by it;
//! - a setting of the player's own (`Change`), as how many rows the chat shows, which whoever
//!   keeps the player's settings is told of (`session::Event::Personal`);
//! - whether the menu is open, while which the keys are the menu's and not the chat's.

use crate::game_mode::GameMode;
use crate::mailbox::RemoteSlot;
use crate::session::Options;
use crate::text::ChatSize;
use crate::travel;
use crate::typing::{CHAT_LINES_MAX, CHAT_LINES_MIN, CHAT_SECONDS_MAX, CHAT_SECONDS_MIN, chat_key};
use b3313_protocol::{Mode, Outfit, PlayerId, Rules, rules::Rule};

/// The settings, by the number a `Change` names each by.
pub(crate) const SET_MINIMAP: u8 = 0;
pub(crate) const SET_TIMER: u8 = 1;
pub(crate) const SET_LARGE_CHAT: u8 = 2;
pub(crate) const SET_CHAT_ON_HOVER: u8 = 3;
pub(crate) const SET_CHAT_LINES: u8 = 4;
pub(crate) const SET_CHAT_SECONDS: u8 = 5;
pub(crate) const SET_CHAT_KEY: u8 = 6;
pub(crate) const SET_MAP_KEY: u8 = 7;

/// The flags of a state: the settings that are on or off.
pub(crate) const FLAG_MINIMAP: u8 = 1;
pub(crate) const FLAG_TIMER: u8 = 2;
pub(crate) const FLAG_LARGE_CHAT: u8 = 4;
pub(crate) const FLAG_CHAT_ON_HOVER: u8 = 8;

/// The game played, as a state says it.
pub(crate) const GAME_NONE: u8 = 0;
pub(crate) const GAME_HIDE_AND_SEEK: u8 = 1;
pub(crate) const GAME_RACE: u8 = 2;
pub(crate) const GAME_HUNT: u8 = 3;
pub(crate) const GAME_WHERE_AM_I: u8 = 4;
pub(crate) const GAME_TAG: u8 = 5;

/// In place of an outfit's number, that the server has not listed the player yet.
pub(crate) const OUTFIT_UNKNOWN: u8 = 255;

/// How the player has the game show the chat, the minimap and the timer, and the keys that
/// open the chat and show the minimap: what they may set in the panel before a session, and in
/// the recompiled game's menu during one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Personal {
    pub minimap: bool,
    pub timer: bool,
    pub chat_size: ChatSize,
    pub chat_on_hover: bool,
    pub chat_lines: u8,
    pub chat_seconds: u8,
    pub chat_key: Option<char>,
    pub map_key: Option<char>,
}

impl Personal {
    /// Those a session begins with.
    pub(crate) fn of(options: &Options) -> Self {
        Self {
            minimap: options.minimap,
            timer: options.timer,
            chat_size: options.chat_size,
            chat_on_hover: options.chat_on_hover,
            chat_lines: options.chat_lines.clamp(CHAT_LINES_MIN, CHAT_LINES_MAX),
            chat_seconds: options.chat_seconds,
            chat_key: options.chat_key,
            map_key: options.map_key,
        }
    }

    /// These with `change` made; none if it names no setting, or a value that setting cannot
    /// have, as the game is a program of its own whose word is checked like any other's.
    pub(crate) fn with(self, change: Change) -> Option<Self> {
        let Change { setting, value } = change;
        let on = match value {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        };
        // No key is 0, and any other is the character it types.
        let key = match value {
            0 => Some(None),
            _ => chat_key(char::from(value).encode_utf8(&mut [0; 4])).map(Some),
        };
        Some(match setting {
            SET_MINIMAP => Self {
                minimap: on?,
                ..self
            },
            SET_TIMER => Self { timer: on?, ..self },
            SET_LARGE_CHAT => Self {
                chat_size: if on? {
                    ChatSize::Large
                } else {
                    ChatSize::Normal
                },
                ..self
            },
            SET_CHAT_ON_HOVER => Self {
                chat_on_hover: on?,
                ..self
            },
            SET_CHAT_LINES if (CHAT_LINES_MIN..=CHAT_LINES_MAX).contains(&value) => Self {
                chat_lines: value,
                ..self
            },
            SET_CHAT_SECONDS if (CHAT_SECONDS_MIN..=CHAT_SECONDS_MAX).contains(&value) => Self {
                chat_seconds: value,
                ..self
            },
            // One key cannot do both: the chat's would always win.
            SET_CHAT_KEY if key?.is_none() || key? != self.map_key => Self {
                chat_key: key?,
                ..self
            },
            SET_MAP_KEY if key?.is_none() || key? != self.chat_key => Self {
                map_key: key?,
                ..self
            },
            _ => return None,
        })
    }

    fn flags(self) -> u8 {
        [
            (self.minimap, FLAG_MINIMAP),
            (self.timer, FLAG_TIMER),
            (self.chat_size == ChatSize::Large, FLAG_LARGE_CHAT),
            (self.chat_on_hover, FLAG_CHAT_ON_HOVER),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .fold(0, |flags, (_, flag)| flags | flag)
    }
}

/// A setting changed in the game's menu: its number (`SET_MINIMAP` and the rest) and its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    pub setting: u8,
    pub value: u8,
}

/// What the player did in the game's menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FromGame {
    /// A line for the chat, or a command.
    Say(String),
    Set(Change),
    /// The menu was opened, or closed.
    Open(bool),
}

/// The menu as the bridge knows it.
#[derive(Debug, Default)]
pub(crate) struct Menu {
    pub open: bool,
    /// How the session stands as the menu was last told it.
    pub told: Option<State>,
}

/// How the session stands, as the menu shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct State {
    pub me: PlayerId,
    pub outfit: Option<Outfit>,
    pub rules: Rules,
    pub game: u8,
    pub personal: Personal,
    /// The number of each player the list has, by the slot it names them by: a command names
    /// a player by number, as two may have the same name.
    pub numbers: Vec<(RemoteSlot, PlayerId)>,
}

impl State {
    /// The frame's body, after its kind: the player's number, their outfit, a bit for each
    /// rule turned off in `Rule::ALL`'s order, the game, the settings' flags, the chat's rows
    /// and seconds, the two keys (0 for none), then for each player their slot and number.
    pub(crate) fn body(&self) -> Vec<u8> {
        let off = (Rule::ALL.into_iter().enumerate())
            .filter(|&(_, rule)| !self.rules.allows(rule))
            .fold(0, |bits, (place, _)| bits | 1_u8 << place);
        let key = |key: Option<char>| key.and_then(|key| u8::try_from(key).ok()).unwrap_or(0);
        let mut body = vec![
            self.me.get(),
            self.outfit.map_or(OUTFIT_UNKNOWN, Outfit::code),
            off,
            self.game,
            self.personal.flags(),
            self.personal.chat_lines,
            self.personal.chat_seconds,
            key(self.personal.chat_key),
            key(self.personal.map_key),
        ];
        for (slot, player) in &self.numbers {
            body.extend_from_slice(&[slot.index(), player.get()]);
        }
        body
    }
}

/// The number a state says the game played by.
pub(crate) const fn game_number(game: &GameMode) -> u8 {
    match game.mode() {
        None => GAME_NONE,
        Some(Mode::HideAndSeek(_)) => GAME_HIDE_AND_SEEK,
        Some(Mode::Race(_)) => GAME_RACE,
        Some(Mode::Hunt(_)) => GAME_HUNT,
        Some(Mode::WhereAmI(_)) => GAME_WHERE_AM_I,
        Some(Mode::Tag(_)) => GAME_TAG,
    }
}

/// What the menus are made of, the same for a whole session, for a game numbered `game`
/// (`b3313_protocol::game`): the outfits (how many, then each one's name, its length in a byte
/// before it, and the colors of its cap and its overalls), the rules (how many, then each one's
/// word and what it covers, a length before each), then the levels a warp may go to, a byte
/// each, to the end.
pub(crate) fn lists_body(game: u8) -> Vec<u8> {
    fn put(body: &mut Vec<u8>, text: &str) {
        let bytes = text.as_bytes();
        let length = bytes.len().min(usize::from(u8::MAX));
        body.push(u8::try_from(length).unwrap_or(u8::MAX));
        body.extend_from_slice(bytes.get(..length).unwrap_or_default());
    }
    let mut body = Vec::new();
    let outfits: Vec<Outfit> = Outfit::all().collect();
    body.push(u8::try_from(outfits.len()).unwrap_or(0));
    for outfit in outfits {
        put(&mut body, outfit.name());
        body.extend_from_slice(&outfit.cap());
        body.extend_from_slice(&outfit.overalls());
    }
    body.push(u8::try_from(Rule::ALL.len()).unwrap_or(0));
    for rule in Rule::ALL {
        put(&mut body, rule.word());
        put(&mut body, rule.covers());
    }
    body.extend(
        (travel::warp_levels(game).into_iter()).filter_map(|level| u8::try_from(level).ok()),
    );
    body
}

#[cfg(test)]
mod tests {
    use super::{
        Change, FLAG_LARGE_CHAT, FLAG_MINIMAP, Personal, SET_CHAT_KEY, SET_CHAT_LINES,
        SET_LARGE_CHAT, SET_MAP_KEY, SET_MINIMAP, State, lists_body,
    };
    use crate::mailbox::RemoteSlot;
    use crate::text::ChatSize;
    use b3313_protocol::{Outfit, PlayerId, Rules, rules::Rule};

    const USUAL: Personal = Personal {
        minimap: true,
        timer: false,
        chat_size: ChatSize::Normal,
        chat_on_hover: false,
        chat_lines: 6,
        chat_seconds: 8,
        chat_key: Some('t'),
        map_key: None,
    };

    const fn change(setting: u8, value: u8) -> Change {
        Change { setting, value }
    }

    #[test]
    fn a_change_is_made_only_to_a_value_the_setting_can_have() {
        let with = |setting, value| USUAL.with(change(setting, value));
        assert_eq!(
            with(SET_MINIMAP, 0),
            Some(Personal {
                minimap: false,
                ..USUAL
            })
        );
        assert_eq!(
            with(SET_LARGE_CHAT, 1).map(|now| now.chat_size),
            Some(ChatSize::Large)
        );
        assert_eq!(with(SET_CHAT_KEY, 0).map(|now| now.chat_key), Some(None));
        assert_eq!(
            with(SET_MAP_KEY, b'N').map(|now| now.map_key),
            Some(Some('n'))
        );
        for (setting, value) in [
            (SET_MINIMAP, 2),
            (SET_CHAT_LINES, 0),
            (SET_CHAT_LINES, 7),
            (SET_CHAT_KEY, b'/'),
            (SET_MAP_KEY, 0xE9),
            (SET_MAP_KEY, b't'),
            (99, 1),
        ] {
            assert_eq!(with(setting, value), None, "{setting} {value}");
        }
    }

    #[test]
    fn a_state_is_written_in_its_order() {
        let (Some(me), Some(other), Some(slot)) =
            (PlayerId::new(3), PlayerId::new(7), RemoteSlot::new(2))
        else {
            return assert!(PlayerId::new(3).is_some(), "the numbers are in range");
        };
        let state = State {
            me,
            outfit: Outfit::from_code(4),
            rules: Rules::ALLOWED.with(Rule::Hits, false),
            game: 0,
            personal: Personal {
                chat_size: ChatSize::Large,
                ..USUAL
            },
            numbers: vec![(slot, other)],
        };
        let flags = FLAG_MINIMAP | FLAG_LARGE_CHAT;
        assert_eq!(state.body(), [3, 4, 0b100, 0, flags, 6, 8, b't', 0, 2, 7]);
    }

    /// The lists go in one frame, whatever the game, and end with its levels.
    #[test]
    fn the_lists_fit_a_frame() {
        for game in 0..=3 {
            let body = lists_body(game);
            assert!(
                body.len() < b3313_protocol::MAX_BUNDLE_SIZE,
                "{}",
                body.len()
            );
            assert_eq!(body.first(), Some(&16));
            assert!(body.last().is_some_and(|&level| level > 0));
        }
    }
}
