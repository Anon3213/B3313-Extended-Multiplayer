//! The chat commands the game's Lua mods gave, as the game says them in a `ChatCommands`
//! frame. The game is the PC's own program, but a mod may be any file a player was given, so
//! the frame is checked as input from outside: its size, its count and each name.

use std::io;

/// The most commands kept; the rest of a longer list is let go.
pub const COMMANDS_MOST: usize = 64;
/// The most bytes of a command's name; a longer name is not a command here.
pub const NAME_MOST: usize = 32;

/// A chat command of a mod.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModCommand {
    /// The word typed after the slash, in the case the mod gave it.
    pub name: String,
    /// What the mod says the command does, which may name the options that follow it in
    /// square brackets (`crate::typing`'s Tab offers them).
    pub about: String,
}

/// The commands of a frame's body, after its kind: for each one, its name's length in a byte
/// and the name, then its description's length and the description. Of a name that is empty,
/// longer than `NAME_MOST`, or not printable ASCII without a space or slash, and of one whose
/// name came before, the entry is let go: a mod's list is the game's to keep tidy, and one odd
/// name is no reason to lose the rest.
///
/// # Errors
/// Fails for a body that ends within an entry.
pub fn parse(body: &[u8]) -> io::Result<Vec<ModCommand>> {
    let mut commands: Vec<ModCommand> = Vec::new();
    let mut rest = body;
    while !rest.is_empty() {
        let (name, after_name) = take_text(rest)?;
        let (about, after_about) = take_text(after_name)?;
        rest = after_about;
        let is_name = !name.is_empty()
            && name.len() <= NAME_MOST
            && name
                .iter()
                .all(|&byte| byte.is_ascii_graphic() && byte != b'/');
        let name = String::from_utf8_lossy(name).into_owned();
        let known = commands
            .iter()
            .any(|command| command.name.eq_ignore_ascii_case(&name));
        if is_name && !known && commands.len() < COMMANDS_MOST {
            let about = String::from_utf8_lossy(about)
                .chars()
                .map(|character| {
                    if character.is_control() {
                        ' '
                    } else {
                        character
                    }
                })
                .collect();
            commands.push(ModCommand { name, about });
        }
    }
    Ok(commands)
}

/// The text at the start of `bytes`, its length in a byte before it, and what follows.
fn take_text(bytes: &[u8]) -> io::Result<(&[u8], &[u8])> {
    let truncated = || io::Error::other("a chat commands frame ends within an entry");
    let (&length, rest) = bytes.split_first().ok_or_else(truncated)?;
    rest.split_at_checked(usize::from(length))
        .ok_or_else(truncated)
}

#[cfg(test)]
mod tests {
    use super::{COMMANDS_MOST, ModCommand, NAME_MOST, parse};

    fn entry(name: &str, about: &str) -> Vec<u8> {
        let mut bytes = vec![u8::try_from(name.len()).unwrap_or(0)];
        bytes.extend_from_slice(name.as_bytes());
        bytes.push(u8::try_from(about.len()).unwrap_or(0));
        bytes.extend_from_slice(about.as_bytes());
        bytes
    }

    fn command(name: &str, about: &str) -> ModCommand {
        ModCommand {
            name: name.to_owned(),
            about: about.to_owned(),
        }
    }

    #[test]
    fn entries_are_read_in_order_and_none_is_a_list_of_none() {
        let body = [entry("score", "shows [a|b]"), entry("Fly", "")].concat();
        assert_eq!(
            parse(&body).ok(),
            Some(vec![command("score", "shows [a|b]"), command("Fly", "")])
        );
        assert_eq!(parse(&[]).ok(), Some(Vec::new()));
    }

    #[test]
    fn an_entry_cut_short_is_an_error() {
        let whole = entry("score", "shows");
        for cut in 1..whole.len() {
            assert!(
                parse(whole.get(..cut).unwrap_or_default()).is_err(),
                "{cut}"
            );
        }
    }

    #[test]
    fn a_name_that_cannot_be_typed_is_let_go_and_the_rest_kept() {
        let long = "x".repeat(NAME_MOST + 1);
        let body = [
            entry("", "empty"),
            entry("has space", "space"),
            entry("/slash", "slash"),
            entry("caf\u{e9}", "not ASCII"),
            entry(&long, "long"),
            entry("good", "kept"),
            entry("GOOD", "same name"),
        ]
        .concat();
        assert_eq!(parse(&body).ok(), Some(vec![command("good", "kept")]));
    }

    #[test]
    fn no_more_commands_are_kept_than_the_most_and_control_characters_become_spaces() {
        let body: Vec<u8> = (0..COMMANDS_MOST + 5)
            .flat_map(|number| entry(&format!("c{number}"), "a\tb\nc"))
            .collect();
        let commands = parse(&body).unwrap_or_default();
        assert_eq!(commands.len(), COMMANDS_MOST);
        assert_eq!(commands.first().map(|c| c.about.as_str()), Some("a b c"));
    }
}
