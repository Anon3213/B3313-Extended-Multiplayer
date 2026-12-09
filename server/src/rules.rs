//! What a session allows (`b3313_protocol::Rules`), as its server keeps it: begun from the
//! settings, changed by the host or the server's owner, and sent whole to every player's bridge.
//! The bridge obeys warps and bots: the server cannot see what a bridge does in its own game,
//! where a warp is a change of level or area like a painting's, which it cannot tell apart, so
//! a bridge changed to ignore those rules can, and they bind the honest. Hits pass through the
//! server, which refuses them itself while they are turned off (`Session::judge_hit`), but
//! those the game being played counts (`crate::mode::Game::counts_hit`).

use crate::session::take_resend;
use b3313_protocol::{Rule, Rules};

/// A session's rules, and a number raised at each change, which says who has been sent them.
///
/// The rules are as the settings, the host and the server's owner chose them, and a game being
/// played (`crate::mode`) may hold some off over that choice while it runs: the bridges are
/// sent what is allowed now, and the choice is as it was once the game ends.
#[derive(Debug)]
pub(crate) struct SessionRules {
    chosen: Rules,
    /// The rules turned off here are held off, whatever was chosen.
    held_off: Rules,
    version: u64,
}

impl Default for SessionRules {
    fn default() -> Self {
        Self::new(Rules::ALLOWED)
    }
}

impl SessionRules {
    /// Rules to begin with, which every player is to be sent.
    pub(crate) const fn new(rules: Rules) -> Self {
        Self {
            chosen: rules,
            held_off: Rules::ALLOWED,
            version: 1,
        }
    }

    /// What the session allows now: what was chosen, less what is held off.
    pub(crate) fn get(&self) -> Rules {
        (self.held_off.turned_off()).fold(self.chosen, |rules, rule| rules.with(rule, false))
    }

    /// Whether `rule` is held off over what was chosen.
    pub(crate) const fn is_held_off(&self, rule: Rule) -> bool {
        !self.held_off.allows(rule)
    }

    /// Holds the rules `off` turns off off, and lets go of any held before that it does not;
    /// the players are sent the rules again if what is allowed changed.
    pub(crate) fn hold_off(&mut self, off: Rules) {
        let before = self.get();
        self.held_off = off;
        if self.get() != before {
            self.version += 1;
        }
    }

    /// Allows `rule` or turns it off, as chosen: what is held off stays off until it is let go.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, if it is so already.
    pub(crate) fn set(&mut self, rule: Rule, allowed: bool) -> Result<(), String> {
        if self.chosen.allows(rule) == allowed {
            return Err(format!(
                "{} {} already.",
                capitalized(rule.word()),
                standing(allowed)
            ));
        }
        self.chosen = self.chosen.with(rule, allowed);
        self.version += 1;
        Ok(())
    }

    /// Whether the player `told` is due the rules now: when they change, a few times after,
    /// and then on `quiet_resend` ticks, as the roster is resent. `resend` says this tick is
    /// one for resending.
    pub(crate) fn is_due(&self, told: &mut Told, resend: bool, quiet_resend: bool) -> bool {
        told.is_due(self.version, resend, quiet_resend)
    }
}

/// Which version of something sent whole a player was last sent, as of the rules or the game
/// played, and how many times it is still to be sent again.
#[derive(Debug, Default)]
pub(crate) struct Told {
    version: u64,
    resends: u8,
}

impl Told {
    /// Whether the player is due what is at `version` now: when it changes, a few times after,
    /// and then on `quiet_resend` ticks, as the roster is resent. `resend` says this tick is
    /// one for resending.
    pub(crate) fn is_due(&mut self, version: u64, resend: bool, quiet_resend: bool) -> bool {
        if self.version < version {
            self.version = version;
            self.resends = crate::SETTLING_RESENDS;
            return true;
        }
        resend && (take_resend(&mut self.resends) || quiet_resend)
    }
}

pub(crate) fn capitalized(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

const fn standing(allowed: bool) -> &'static str {
    if allowed {
        "are allowed"
    } else {
        "are turned off"
    }
}

/// What the chat tells everyone when `who` changed a rule.
pub(crate) fn changed(who: &str, rule: Rule, allowed: bool) -> String {
    if allowed {
        format!("{who} allowed {} again.", rule.word())
    } else {
        format!("{who} turned off {} ({}).", rule.word(), rule.covers())
    }
}

/// What `/rules` says, and `status`: the rules allowed, then those turned off, so that a line
/// of the chat holds them all.
pub(crate) fn listing(rules: Rules) -> String {
    let (allowed, off): (Vec<Rule>, Vec<Rule>) =
        Rule::ALL.iter().partition(|&&rule| rules.allows(rule));
    let words = |rules: &[Rule]| {
        let words: Vec<&str> = rules.iter().map(|rule| rule.word()).collect();
        listed(&words, "and")
    };
    match (allowed.is_empty(), off.is_empty()) {
        (_, true) => format!("Allowed: {}.", words(&allowed)),
        (true, _) => format!("Turned off: {}.", words(&off)),
        _ => format!("Allowed: {}. Turned off: {}.", words(&allowed), words(&off)),
    }
}

/// What a player who joins is told of the rules, if any is turned off: nothing otherwise.
pub(crate) fn for_joiner(rules: Rules) -> Option<String> {
    let off: Vec<&str> = rules.turned_off().map(Rule::word).collect();
    // Every rule's word is a plural, as warps and bots are.
    (!off.is_empty()).then(|| {
        format!(
            "In this session, {} are turned off; /rules says what is allowed.",
            listed(&off, "and")
        )
    })
}

/// Words as a sentence lists them: "warps, bots and hits", with `and` or another word last.
pub(crate) fn listed(words: &[&str], last_joined_by: &str) -> String {
    match words.split_last() {
        Some((last, before)) if !before.is_empty() => {
            format!("{} {last_joined_by} {last}", before.join(", "))
        }
        Some((last, _)) => (*last).to_owned(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::{SessionRules, Told, changed, for_joiner, listing};
    use b3313_protocol::{MAX_MESSAGE_LENGTH, MAX_NAME_LENGTH, Rule, Rules};

    #[test]
    fn a_change_is_sent_at_once_then_again_and_a_change_to_nothing_is_refused() {
        let mut rules = SessionRules::default();
        let mut told = Told::default();
        assert!(rules.is_due(&mut told, false, false), "new to the player");
        assert!(!rules.is_due(&mut told, false, false));
        assert!(
            rules
                .set(Rule::Warps, true)
                .is_err_and(|why| why.contains("allowed already"))
        );
        assert_eq!(rules.set(Rule::Warps, false), Ok(()));
        assert!(!rules.get().allows(Rule::Warps));
        assert!(rules.is_due(&mut told, false, false), "changed");
        let resent = (0..10)
            .filter(|_| rules.is_due(&mut told, true, false))
            .count();
        assert_eq!(resent, usize::from(crate::SETTLING_RESENDS));
        assert!(
            rules.is_due(&mut told, true, true),
            "and now and then after"
        );
    }

    /// A game holds warps off over what the host chose, who may still change that choice;
    /// the choice is as it was, or as last made, once the game lets go.
    #[test]
    fn a_rule_held_off_is_sent_off_and_the_choice_comes_back_after() {
        let warps_off = Rules::ALLOWED.with(Rule::Warps, false);
        let mut rules = SessionRules::new(Rules::ALLOWED.with(Rule::Bots, false));
        let mut told = Told::default();
        rules.is_due(&mut told, false, false);
        rules.hold_off(warps_off);
        assert!(rules.is_due(&mut told, false, false), "sent at once");
        assert_eq!(rules.get(), warps_off.with(Rule::Bots, false));
        assert!(rules.is_held_off(Rule::Warps) && !rules.is_held_off(Rule::Bots));
        // Held off again: nothing new to send.
        rules.hold_off(warps_off);
        assert!(!rules.is_due(&mut told, false, false));
        // The host turns warps off themself meanwhile, and bots on.
        assert_eq!(rules.set(Rule::Warps, false), Ok(()));
        assert_eq!(rules.set(Rule::Bots, true), Ok(()));
        rules.hold_off(Rules::ALLOWED);
        assert_eq!(rules.get(), warps_off, "as the host last chose");
        rules.hold_off(warps_off);
        rules.hold_off(Rules::ALLOWED);
        assert_eq!(rules.set(Rule::Warps, true), Ok(()));
        assert_eq!(rules.get(), Rules::ALLOWED);
    }

    #[test]
    fn what_the_chat_says_of_the_rules_fits_a_line() {
        let longest_name = "W".repeat(MAX_NAME_LENGTH);
        for rule in Rule::ALL {
            for allowed in [false, true] {
                let line = changed(&longest_name, rule, allowed);
                assert!(line.len() <= MAX_MESSAGE_LENGTH, "{line}");
            }
        }
        let off = Rule::ALL
            .iter()
            .fold(Rules::ALLOWED, |rules, &rule| rules.with(rule, false));
        for line in [listing(off), for_joiner(off).unwrap_or_default()] {
            assert!(line.len() <= MAX_MESSAGE_LENGTH, "{line}");
        }
        assert_eq!(for_joiner(Rules::ALLOWED), None, "nothing to say");
        let warps = for_joiner(Rules::ALLOWED.with(Rule::Warps, false));
        assert!(warps.is_some_and(|line| line.contains("warps are turned off")));
        assert!(for_joiner(off).is_some_and(|line| {
            line.contains("warps, bots, hits, mods and modwrites are turned off")
        }));
        let two = for_joiner(
            Rules::ALLOWED
                .with(Rule::Bots, false)
                .with(Rule::Hits, false),
        );
        assert!(two.is_some_and(|line| line.contains(" bots and hits are turned off")));
        assert_eq!(
            listing(Rules::ALLOWED.with(Rule::Bots, false)),
            "Allowed: warps, hits, mods and modwrites. Turned off: bots."
        );
        assert_eq!(
            listing(Rules::ALLOWED),
            "Allowed: warps, bots, hits, mods and modwrites."
        );
        assert_eq!(
            listing(off),
            "Turned off: warps, bots, hits, mods and modwrites."
        );
    }
}
