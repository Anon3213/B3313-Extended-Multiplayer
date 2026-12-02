//! What a session allows (`b3313_protocol::Rules`), as its server keeps it: begun from the
//! settings, changed by the host or the server's owner, and sent whole to every player's bridge,
//! which is what obeys it. The server cannot see what a bridge does in its own game: a warp
//! there is a change of level or area like a painting's, which it cannot tell apart, so a
//! bridge changed to ignore the rules can, and the rules bind the honest.

use crate::session::take_resend;
use b3313_protocol::{Rule, Rules};

/// A session's rules, and a number raised at each change, which says who has been sent them.
#[derive(Debug)]
pub(crate) struct SessionRules {
    rules: Rules,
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
        Self { rules, version: 1 }
    }

    pub(crate) const fn get(&self) -> Rules {
        self.rules
    }

    /// Allows `rule` or turns it off.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, if it is so already.
    pub(crate) fn set(&mut self, rule: Rule, allowed: bool) -> Result<(), String> {
        if self.rules.allows(rule) == allowed {
            return Err(format!(
                "{} {} already.",
                capitalized(rule.word()),
                standing(allowed)
            ));
        }
        self.rules = self.rules.with(rule, allowed);
        self.version += 1;
        Ok(())
    }

    /// Whether the player `told` is due the rules now: when they change, a few times after,
    /// and then on `quiet_resend` ticks, as the roster is resent. `resend` says this tick is
    /// one for resending.
    pub(crate) fn is_due(&self, told: &mut Told, resend: bool, quiet_resend: bool) -> bool {
        if told.version < self.version {
            told.version = self.version;
            told.resends = crate::SETTLING_RESENDS;
            return true;
        }
        resend && (take_resend(&mut told.resends) || quiet_resend)
    }
}

/// Which rules a player was last sent, and how many times they are still to be sent again.
#[derive(Debug, Default)]
pub(crate) struct Told {
    version: u64,
    resends: u8,
}

fn capitalized(word: &str) -> String {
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

/// What `/rules` says, and `status`: each rule and whether it is allowed.
pub(crate) fn listing(rules: Rules) -> String {
    let each: Vec<String> = Rule::ALL
        .iter()
        .map(|&rule| format!("{} {}", rule.word(), standing(rules.allows(rule))))
        .collect();
    format!("{}.", capitalized(&each.join("; ")))
}

/// What a player who joins is told of the rules, if any is turned off: nothing otherwise.
pub(crate) fn for_joiner(rules: Rules) -> Option<String> {
    let off: Vec<&str> = rules.turned_off().map(Rule::word).collect();
    // Every rule's word is a plural, as warps and bots are.
    (!off.is_empty()).then(|| {
        format!(
            "In this session, {} are turned off; /rules says what is allowed.",
            off.join(" and ")
        )
    })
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
        assert_eq!(
            listing(Rules::ALLOWED.with(Rule::Bots, false)),
            "Warps are allowed; bots are turned off."
        );
    }
}
