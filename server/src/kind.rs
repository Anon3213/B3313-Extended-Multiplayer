//! What kind of thing each line of a server's log tells: the panel filters and colors its Log
//! by it, and `b3313-server` tags its lines with it and leaves the routine reports out unless
//! asked for them.

use crate::Event;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Players joining and leaving, and the server starting and stopping.
    Session,
    /// Kicks, bans and unbans, and changes of role: moderators and the host.
    Moderation,
    /// Unusual movement, or progress faster than play allows, which may be cheating.
    Flag,
    /// Hits and shared progress.
    Gameplay,
    /// What is said in the chat, commands included.
    Chat,
    /// The regular link, movement and tick reports, and the answers to `list`, `status` and
    /// `bans`.
    Report,
    /// Something that failed: a command of the server's owner, or a file that could not be
    /// read or kept.
    Problem,
}

impl Kind {
    pub const ALL: [Self; 7] = [
        Self::Session,
        Self::Moderation,
        Self::Flag,
        Self::Gameplay,
        Self::Chat,
        Self::Report,
        Self::Problem,
    ];

    /// Its place in `ALL`.
    #[must_use]
    pub fn index(self) -> usize {
        match self {
            Self::Session => 0,
            Self::Moderation => 1,
            Self::Flag => 2,
            Self::Gameplay => 3,
            Self::Chat => 4,
            Self::Report => 5,
            Self::Problem => 6,
        }
    }

    /// What a list of entries shows until the user chooses: everything but the routine
    /// reports, which would bury the rest.
    #[must_use]
    pub fn shown_by_default() -> Vec<Self> {
        Self::ALL
            .into_iter()
            .filter(|kind| *kind != Self::Report)
            .collect()
    }

    /// Kinds as the panel's preferences save them, as `flag+problem`, in `ALL`'s order.
    #[must_use]
    pub fn format_list(kinds: &[Self]) -> String {
        let keys: Vec<&str> = Self::ALL
            .into_iter()
            .filter(|kind| kinds.contains(kind))
            .map(Self::key)
            .collect();
        keys.join("+")
    }

    /// Reads what `format_list` writes, leaving out keys it does not know.
    #[must_use]
    pub fn parse_list(text: &str) -> Vec<Self> {
        Self::ALL
            .into_iter()
            .filter(|kind| text.split('+').any(|key| key.trim() == kind.key()))
            .collect()
    }

    /// How the panel's preferences save it, and the tag before a line of `b3313-server`'s log.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Moderation => "moderation",
            Self::Flag => "flag",
            Self::Gameplay => "gameplay",
            Self::Chat => "chat",
            Self::Report => "report",
            Self::Problem => "problem",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Session => "Session",
            Self::Moderation => "Moderation",
            Self::Flag => "Flags",
            Self::Gameplay => "Gameplay",
            Self::Chat => "Chat",
            Self::Report => "Reports",
            Self::Problem => "Problems",
        }
    }

    /// What entries of this kind are, as their filter explains on hover.
    #[must_use]
    pub fn description(self) -> &'static str {
        match self {
            Self::Session => "Players joining and leaving, and the server starting and stopping",
            Self::Moderation => {
                "Kicks, bans and unbans, and moderators and the host appointed and removed"
            }
            Self::Flag => {
                "Unusual movement, or progress faster than play allows, which may be cheating"
            }
            Self::Gameplay => {
                "Hits between players, progress everyone shares, and games such as hide-and-seek"
            }
            Self::Chat => "What players and the server's owner say in the chat, commands included",
            Self::Report => {
                "Each player's link and movement, and the server's tick times, every 10 \
                 seconds, and the answers to list, status and bans"
            }
            Self::Problem => "Something that failed, such as a file that could not be saved",
        }
    }

    #[must_use]
    pub fn of(event: &Event) -> Self {
        match event {
            Event::Joined(..)
            | Event::Left(_)
            | Event::TimedOut(_)
            | Event::WorldSet(_)
            | Event::WorldRefused(_)
            | Event::Named(..)
            // Nothing is wrong but the version of the game they chose.
            | Event::WrongGame { .. }
            | Event::Ended
            | Event::ModsOffered(_)
            | Event::ProgressKept(_)
            | Event::SaveNotPlayed { .. } => Self::Session,
            Event::ProgressNotKept(trouble) | Event::StarsNotKept(trouble)
                if trouble.is_over() =>
            {
                Self::Session
            }
            Event::Kicked(_)
            | Event::Banned(..)
            | Event::AddressBanned(_)
            | Event::Unbanned(_)
            | Event::RoleChanged(..)
            | Event::RulesChanged { .. }
            | Event::ProgressReset => Self::Moderation,
            Event::Flagged(..)
            | Event::CoinsRefused(_)
            | Event::ProgressRefused(..)
            | Event::HostPasswordWrong(_)
            | Event::HostRefused(..)
            | Event::StarRefused(_) => Self::Flag,
            Event::Chat { .. } => Self::Chat,
            Event::Hit { .. }
            | Event::HitRejected { .. }
            | Event::ProgressAdded(..)
            | Event::Game(_)
            | Event::Timer(_)
            | Event::Settings(_) => Self::Gameplay,
            Event::Link(..)
            | Event::Movement(..)
            | Event::Ticks(_)
            | Event::Players(_)
            | Event::Status(_)
            | Event::Bans(_) => Self::Report,
            Event::CommandFailed(_) | Event::ProgressNotKept(_) | Event::StarsNotKept(_) => {
                Self::Problem
            }
        }
    }
}
