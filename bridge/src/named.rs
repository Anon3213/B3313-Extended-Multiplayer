//! The player a command names, as a player types one: `/track`, `/goto` and `/follow` find
//! them alike, each among the players it can reach.

use b3313_protocol::PlayerId;

/// Why no one player is the one named.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Unnamed<'a> {
    /// A number, as `/list` shows, that none of them has.
    NoNumber(u8),
    /// A name none of them has or begins with.
    NoName,
    /// The names of those whose names all begin so.
    Several(Vec<&'a str>),
}

/// The one of `players` that `wanted` names: by the number `/list` shows, as the server's own
/// commands take one, else by name whatever the case, else the only one whose name begins so.
pub(crate) fn find<'a, T>(
    players: &'a [T],
    wanted: &str,
    number_of: impl Fn(&T) -> PlayerId,
    name_of: impl Fn(&'a T) -> &'a str,
) -> Result<&'a T, Unnamed<'a>> {
    let wanted = wanted.trim();
    if let Ok(number) = wanted.parse::<u8>() {
        return (players.iter())
            .find(|player| number_of(player).get() == number)
            .ok_or(Unnamed::NoNumber(number));
    }
    if let Some(exact) =
        (players.iter()).find(|player| name_of(player).eq_ignore_ascii_case(wanted))
    {
        return Ok(exact);
    }
    let lower = wanted.to_ascii_lowercase();
    let begun: Vec<&T> = (players.iter())
        .filter(|player| name_of(player).to_ascii_lowercase().starts_with(&lower))
        .collect();
    match begun.as_slice() {
        [only] => Ok(only),
        [] => Err(Unnamed::NoName),
        several => Err(Unnamed::Several(
            several.iter().map(|player| name_of(player)).collect(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{Unnamed, find};
    use b3313_protocol::PlayerId;

    fn players() -> Vec<(PlayerId, &'static str)> {
        [(0, "Mario"), (3, "Luigi"), (4, "Luis"), (7, "Peach")]
            .into_iter()
            .filter_map(|(number, name)| Some((PlayerId::new(number)?, name)))
            .collect()
    }

    fn named(wanted: &str) -> Result<&'static str, Unnamed<'static>> {
        let players = players().leak();
        find(players, wanted, |player| player.0, |player| player.1).map(|player| player.1)
    }

    #[test]
    fn a_player_is_found_by_number_by_name_or_by_how_the_name_begins() {
        assert_eq!(named("3"), Ok("Luigi"));
        assert_eq!(named("lUiGi"), Ok("Luigi"));
        assert_eq!(named(" pea "), Ok("Peach"));
        // A whole name is that player's, though another's name begins with it too.
        assert_eq!(named("Luis"), Ok("Luis"));
    }

    #[test]
    fn a_name_that_fits_none_or_several_says_so() {
        assert_eq!(named("5"), Err(Unnamed::NoNumber(5)));
        assert_eq!(named("Toad"), Err(Unnamed::NoName));
        assert_eq!(named("Lu"), Err(Unnamed::Several(vec!["Luigi", "Luis"])));
    }
}
