//! A session's rules: what its players may do beyond play itself, as each session's host or
//! the server's owner decides. The server sends them whole to every bridge (`Packet::Rules`).
//! Who enforces each is the rule's own: warps and bots happen in a player's own game, which
//! the server cannot see, so each player's own bridge obeys them, and a bridge changed to
//! ignore them can, so they bind the honest, as a rule of a game does; hits between players
//! pass through the server, which refuses them itself, so they bind everyone.
//!
//! A rule more is a row of `Rule::ALL` and a bit of its own; what each program does to obey
//! it is its own.

/// Something a session allows its players, unless it is turned off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Rule {
    /// Mario sent elsewhere by his own bridge as no player could walk: `/warp`, `/goto` and
    /// `/follow` in the chat, and a bot's `warp`, `goto`, `follow`, `exit` and `teleport`.
    Warps,
    /// A program playing a player's game through its bridge's bot API, the MCP server's and
    /// the panel's bot games among them.
    Bots,
    /// A player's punch, kick or trip landing on another player. Turned off, the server
    /// refuses every hit but those a game being played makes something of, as a hunter's on a
    /// runner.
    Hits,
    /// The recompiled game's mods sharing their tables and messages between the games that run
    /// them (`crate::mods`). Turned off, the server shares nothing of any mod.
    Mods,
    /// A game writing a mod's tables beyond its own player's. Turned off, the server takes a
    /// game's writes to its own player's table alone, and to the global table only from the
    /// game that is the mod's authority.
    ModWrites,
}

impl Rule {
    /// Every rule, in the order they are listed.
    pub const ALL: [Self; 5] = [
        Self::Warps,
        Self::Bots,
        Self::Hits,
        Self::Mods,
        Self::ModWrites,
    ];

    /// The rule's bit in `Rules`, which is set while it is turned off.
    const fn bit(self) -> u8 {
        match self {
            Self::Warps => 1,
            Self::Bots => 2,
            Self::Hits => 4,
            Self::Mods => 8,
            Self::ModWrites => 16,
        }
    }

    /// The word the chat's commands, the console's and the settings name it by.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Warps => "warps",
            Self::Bots => "bots",
            Self::Hits => "hits",
            Self::Mods => "mods",
            Self::ModWrites => "modwrites",
        }
    }

    /// The rule a word names, in any case of its letters.
    #[must_use]
    pub fn named(word: &str) -> Option<Self> {
        let word = word.trim();
        Self::ALL
            .into_iter()
            .find(|rule| rule.word().eq_ignore_ascii_case(word))
    }

    /// What the rule covers, in a few words after its name, as a player reads it.
    #[must_use]
    pub const fn covers(self) -> &'static str {
        match self {
            Self::Warps => "/warp, /goto, /follow and bots' warps",
            Self::Bots => "programs playing a game, bot games among them",
            Self::Hits => "players' hits on each other, but those a game counts",
            Self::Mods => "the recompiled game's mods sharing what they keep",
            Self::ModWrites => "a game writing a mod's tables beyond its own player's",
        }
    }
}

/// What a session allows: each rule turned on, as at first, or off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rules {
    /// A bit for each rule turned off.
    off: u8,
}

impl Rules {
    /// Everything allowed, as a session is unless its server's settings or its host say
    /// otherwise.
    pub const ALLOWED: Self = Self { off: 0 };

    /// Whether `rule` is allowed.
    #[must_use]
    pub const fn allows(self, rule: Rule) -> bool {
        self.off & rule.bit() == 0
    }

    /// These rules with `rule` allowed or not.
    #[must_use]
    pub const fn with(self, rule: Rule, allowed: bool) -> Self {
        let off = if allowed {
            self.off & !rule.bit()
        } else {
            self.off | rule.bit()
        };
        Self { off }
    }

    /// The rules turned off, in `Rule::ALL`'s order.
    pub fn turned_off(self) -> impl Iterator<Item = Rule> {
        Rule::ALL
            .into_iter()
            .filter(move |&rule| !self.allows(rule))
    }

    /// The byte that carries them on the wire.
    pub(crate) const fn bits(self) -> u8 {
        self.off
    }

    /// The rules a byte on the wire carries, if every bit set in it is a rule's.
    pub(crate) fn from_bits(bits: u8) -> Option<Self> {
        let known = Rule::ALL.iter().fold(0, |all, rule| all | rule.bit());
        (bits & !known == 0).then_some(Self { off: bits })
    }
}

#[cfg(test)]
mod tests {
    use super::{Rule, Rules};

    #[test]
    fn each_rule_is_turned_off_and_on_apart_from_the_others() {
        let rules = Rules::ALLOWED.with(Rule::Warps, false);
        assert!(!rules.allows(Rule::Warps));
        assert!(rules.allows(Rule::Bots));
        let both = rules.with(Rule::Bots, false);
        assert_eq!(
            both.turned_off().collect::<Vec<_>>(),
            [Rule::Warps, Rule::Bots]
        );
        assert!(both.allows(Rule::Hits));
        let back = both.with(Rule::Warps, true).with(Rule::Hits, false);
        assert_eq!(
            back.turned_off().collect::<Vec<_>>(),
            [Rule::Bots, Rule::Hits]
        );
        let none = back.with(Rule::Bots, true).with(Rule::Hits, true);
        assert_eq!(none, Rules::default());
    }

    #[test]
    fn a_rule_is_named_by_its_word_in_any_case_and_no_other() {
        for rule in Rule::ALL {
            assert_eq!(Rule::named(rule.word()), Some(rule));
            assert_eq!(Rule::named(&rule.word().to_uppercase()), Some(rule));
        }
        assert_eq!(Rule::named("warp"), None);
        assert_eq!(Rule::named(""), None);
    }

    #[test]
    fn only_the_bits_of_rules_read_as_rules() {
        let every = Rule::ALL
            .iter()
            .fold(Rules::ALLOWED, |rules, &rule| rules.with(rule, false));
        assert_eq!(Rules::from_bits(every.bits()), Some(every));
        assert_eq!(Rules::from_bits(0x80), None);
    }
}
