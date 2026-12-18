//! The words of the server's chat commands, kept where the bridge can read them too: a bridge
//! sends a typed `/name` that is none of the server's, and none of its own, to the game's Lua
//! mods, and the chat's Tab completes names and options from the same words. The server's
//! table of commands (`b3313_server::commands`) is held to this list by a test, so the two
//! cannot differ unseen.

/// A command of the server's chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServerCommand {
    /// The command's word without its slash, then any others that mean the same.
    pub names: &'static [&'static str],
    /// One line saying what it does, as the server's `/help` does. Options that may follow
    /// the word are in square brackets, as `[start|stop]`, which the chat's Tab offers.
    pub about: &'static str,
}

const fn command(names: &'static [&'static str], about: &'static str) -> ServerCommand {
    ServerCommand { names, about }
}

/// Every command of the server's chat, whoever may give it.
pub const SERVER_COMMANDS: [ServerCommand; 23] = [
    command(&["help"], "what the commands do"),
    command(&["list"], "who is here"),
    command(&["kick"], "removes a player"),
    command(&["ban"], "removes a player for good"),
    command(&["mod"], "makes a player a moderator"),
    command(&["unmod"], "makes a moderator a player again"),
    command(&["host"], "passes the host's role on to a player"),
    command(&["color", "colour"], "your colors"),
    command(&["name"], "renames you"),
    command(&["rules"], "what this session allows"),
    command(&["allow"], "lets players do what a rule covers"),
    command(&["forbid"], "turns off what a rule covers"),
    command(&["settings"], "how the game plays in this session"),
    command(
        &["setting"],
        "changes how the game plays [bumping|knockback|on_star|pause_anywhere|skip_intro|nametags]",
    ),
    command(&["ping", "mark"], "marks you on others' minimaps"),
    command(&["hide"], "starts hide-and-seek"),
    command(&["race"], "starts a star race"),
    command(&["hunt"], "starts a hunt of runners and hunters"),
    command(&["whereami"], "starts finding your way to a place"),
    command(&["tag"], "starts a game of tag"),
    command(&["timer"], "the time and stars this run [start|stop|reset]"),
    command(&["endgame"], "ends the game early"),
    command(&["end"], "ends the session for everyone"),
];
