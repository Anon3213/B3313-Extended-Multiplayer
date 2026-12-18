//! What a session plays by (`b3313_protocol::GameSettings`), as its server keeps it: begun from
//! the settings, changed by the host or the server's owner, and sent whole to every bridge that
//! listed `Feature::Settings`, which hands them to its game. The server enforces none of them:
//! each is how a player's own game plays, so a game changed to ignore them plays its own way.

use crate::rules::Told;
use b3313_protocol::{GameSettings, Setting};

/// A session's game settings, and a number raised at each change, which says who has been sent
/// them.
#[derive(Debug)]
pub(crate) struct SessionSettings {
    settings: GameSettings,
    version: u64,
}

impl Default for SessionSettings {
    fn default() -> Self {
        Self::new(GameSettings::DEFAULT)
    }
}

impl SessionSettings {
    /// Settings to begin with, which every player is to be sent.
    pub(crate) const fn new(settings: GameSettings) -> Self {
        Self {
            settings,
            version: 1,
        }
    }

    pub(crate) const fn get(&self) -> GameSettings {
        self.settings
    }

    /// Gives `setting` the value a word names.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, if the word is no value of the setting, or the
    /// setting has it already.
    pub(crate) fn set(&mut self, setting: Setting, word: &str) -> Result<(), String> {
        let changed = self.settings.with(setting, word).ok_or_else(|| {
            format!(
                "{word} is no value of {}; it takes {}.",
                setting.word(),
                setting.values()
            )
        })?;
        if changed == self.settings {
            return Err(format!(
                "{} is {} already.",
                setting.word(),
                self.settings.value(setting)
            ));
        }
        self.settings = changed;
        self.version += 1;
        Ok(())
    }

    /// Whether the player `told` is due the settings now, as `SessionRules::is_due` says of
    /// the rules.
    pub(crate) fn is_due(&self, told: &mut Told, resend: bool, quiet_resend: bool) -> bool {
        told.is_due(self.version, resend, quiet_resend)
    }
}

/// What the chat tells everyone when `who` changed a setting.
pub(crate) fn changed(who: &str, setting: Setting, settings: GameSettings) -> String {
    format!(
        "{who} set {} to {} ({}).",
        setting.word(),
        settings.value(setting),
        setting.covers()
    )
}

/// What `/settings` says: each setting and its value, a line to each three, as a line of the
/// chat is short.
pub(crate) fn listing(settings: GameSettings) -> Vec<String> {
    let each: Vec<String> = Setting::ALL
        .iter()
        .map(|&setting| format!("{} {}", setting.word(), settings.value(setting)))
        .collect();
    each.chunks(3).map(|three| three.join(", ")).collect()
}

#[cfg(test)]
mod tests {
    use super::{SessionSettings, Told, changed, listing};
    use b3313_protocol::{GameSettings, MAX_MESSAGE_LENGTH, MAX_NAME_LENGTH, Setting};

    #[test]
    fn a_change_is_sent_and_a_change_to_nothing_or_to_no_value_is_refused() {
        let mut settings = SessionSettings::default();
        let mut told = Told::default();
        assert!(
            settings.is_due(&mut told, false, false),
            "new to the player"
        );
        assert!(!settings.is_due(&mut told, false, false));
        assert!(
            settings
                .set(Setting::Bumping, "yes")
                .is_err_and(|why| why.contains("yes already"))
        );
        assert!(
            settings
                .set(Setting::Knockback, "yes")
                .is_err_and(|why| why.contains("weak/normal/strong"))
        );
        assert!(!settings.is_due(&mut told, false, false), "nothing changed");
        assert_eq!(settings.set(Setting::Knockback, "Strong"), Ok(()));
        assert_eq!(settings.get().value(Setting::Knockback), "strong");
        assert!(settings.is_due(&mut told, false, false), "changed");
    }

    #[test]
    fn what_the_chat_says_of_the_settings_fits_a_line() {
        let longest_name = "W".repeat(MAX_NAME_LENGTH);
        for setting in Setting::ALL {
            let line = changed(&longest_name, setting, GameSettings::DEFAULT);
            assert!(line.len() <= MAX_MESSAGE_LENGTH, "{line}");
        }
        let lines = listing(GameSettings::DEFAULT);
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|line| line.len() <= MAX_MESSAGE_LENGTH));
        assert_eq!(
            lines.first().map(String::as_str),
            Some("bumping yes, knockback normal, on_star leave")
        );
    }
}
