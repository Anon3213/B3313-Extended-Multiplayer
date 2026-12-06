//! A player's role in a session, as every list of players marks it and explains it.

use crate::icons::{IconName, icon};
use crate::theme::Theme;
use b3313_protocol::Role;

/// What a role is, in a sentence, for whoever points at its mark. The server's owner is not
/// among them: that is whoever runs the server, from outside the session, and has no role
/// in it.
pub(super) const fn role_meaning(role: Role) -> &'static str {
    match role {
        Role::Host => {
            "host: the player in charge of the session, who can remove anyone, appoint \
             moderators and end it with /end"
        }
        Role::Moderator => {
            "moderator: appointed by the host, and can remove ordinary players with /kick and \
             /ban"
        }
        Role::Player => "player",
    }
}

/// The mark of a host or a moderator beside their name: a crown or a shield, so the shape tells
/// them apart as well as the color. None for an ordinary player.
pub(super) fn role_icon(theme: &Theme, role: Role) -> Option<gpui::Svg> {
    match role {
        Role::Host => Some(icon(IconName::Crown, 13., theme.warning)),
        Role::Moderator => Some(icon(IconName::Shield, 13., theme.accent)),
        Role::Player => None,
    }
}
