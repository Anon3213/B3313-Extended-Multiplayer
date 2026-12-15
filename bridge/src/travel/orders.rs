//! What Mario can be sent to do, the chat's commands that send him, who sent him, and the
//! words each sender is told.

use super::places::check_place;

/// Where to send Mario.
#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    /// To `area` of `level`, or to where the level starts if none is named.
    Warp { level: i16, area: Option<u8> },
    /// To the area another player is in now, and beside them, by their name.
    Goto(String),
    /// After another player, by their name, until stopped.
    Follow(String),
    /// On foot to a point of the area he is in.
    Go([f32; 3]),
    /// Out of the area he is in by its warp node of this id, to wherever that leads, as the
    /// game takes him when he walks through the door or into the painting that has it.
    Exit(u8),
    /// Nowhere: whatever he was sent to do ends, and the controller is the player's again.
    Stop,
}

impl Order {
    /// Whether it sends Mario elsewhere as no player could walk, which a session that turned
    /// warps off (`b3313_protocol::Rule::Warps`) forbids: all but walking, and stopping. A
    /// follow walks while its player is near, and warps after them when they are not.
    #[must_use]
    pub const fn warps(&self) -> bool {
        matches!(
            self,
            Self::Warp { .. } | Self::Goto(_) | Self::Follow(_) | Self::Exit(_)
        )
    }
}

/// What a player or a bot is told of a warp asked for while the session has warps turned off.
pub const WARPS_TURNED_OFF: &str = "Warps are turned off in this session: /warp, /goto and \
                                    /follow, and a bot's warp, goto, follow, exit and teleport, \
                                    do nothing until they are allowed again.";

/// What the sender of a warp under way is told as warps are turned off.
pub const STOPPED_FOR_WARPS: &str = "Stopped: warps were turned off in this session.";

/// What a player or a bot is told of a warp, and the sender of one under way as it stops,
/// while a game the session plays holds warps off, which it does until it ends.
pub const WARPS_OFF_FOR_GAME: &str = "Warps are off until the game ends.";
pub const STOPPED_FOR_GAME: &str = "Stopped: warps are off until the game ends.";

/// What a line typed for the chat asks of this player's own game, if it is one of the
/// commands the bridge carries out itself: None for any other line, which goes to the server.
/// A command with something wrong in it is the words that say what.
#[must_use]
pub fn command(line: &str) -> Option<Result<Order, String>> {
    let mut words = line.split_whitespace();
    let name = words.next()?.to_ascii_lowercase();
    let rest: Vec<&str> = words.collect();
    let player = rest.join(" ");
    let order = match name.as_str() {
        "/warp" => warp_command(&rest),
        "/goto" | "/follow" if player.is_empty() => Err(format!("Usage: {name} <player>")),
        "/goto" => Ok(Order::Goto(player)),
        "/follow" => Ok(Order::Follow(player)),
        "/stop" => Ok(Order::Stop),
        _ => return None,
    };
    Some(order)
}

/// The chat's help for these commands, `/map` (`crate::people`) and `/track`
/// (`crate::tracking`), which the server's own `/help` does not know of.
pub const COMMANDS_HELP: &str = "In your own game: /warp <level> [area], /goto <player>, \
                                 /follow <player>, /stop, /map (shows or hides the minimap), \
                                 /track <player> (marks them out on it), /timer show \
                                 or /timer hide (the timer and everyone's stars).";

/// The commands the bridge reads itself (`command`, and `crate::people` for the rest), by
/// their words without the slash, each with a line that says what it does, options in square
/// brackets as the server's do (`b3313_protocol::commands`). `/timer` is the server's too: the
/// bridge takes only `show` and `hide` of it, and sends the rest on.
pub const BRIDGE_COMMANDS: [(&str, &str); 7] = [
    ("warp", "to a level and area"),
    ("goto", "to a player"),
    ("follow", "after a player"),
    ("stop", "ends a warp, goto or follow"),
    ("map", "shows or hides the minimap"),
    ("track", "marks a player out on the minimap"),
    ("timer", "the timer and stars in the list [show|hide]"),
];

fn warp_command(words: &[&str]) -> Result<Order, String> {
    const USAGE: &str = "Usage: /warp <level> [area], as /warp 9 or /warp 9 2.";
    let (level, area) = match words {
        [level] => (*level, None),
        [level, area] => (*level, Some(*area)),
        _ => return Err(USAGE.to_owned()),
    };
    let level = level.parse().map_err(|_| USAGE.to_owned())?;
    let area = area
        .map(|area| area.parse().map_err(|_| USAGE.to_owned()))
        .transpose()?;
    check_place(level, area)?;
    Ok(Order::Warp { level, area })
}

/// Who sent an order, to be told how it went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The player, with a command in the chat.
    Chat,
    /// A bot, by the ticket its request was given.
    Bot(u32),
    /// The player, with a hunter's `/goto` to a runner, which a hunt lets through though warps
    /// are held off (`b3313_protocol::Hunt::may_stalk`).
    Stalk,
    /// The game the session plays, which sends the player somewhere though warps are held off
    /// (`b3313_protocol::WhereAmI`).
    Game,
}

impl Origin {
    /// Whether an order of this sender's goes on though the session has warps turned off: a
    /// hunter's to a runner, and the game's own.
    #[must_use]
    pub const fn passes_warps_off(self) -> bool {
        matches!(self, Self::Stalk | Self::Game)
    }
}

/// How an order went, once it has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub origin: Origin,
    pub done: bool,
    pub words: String,
}
