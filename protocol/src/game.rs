//! The versions of B3313 the mod plays, by the number each game's ROM marks itself with.
//!
//! Players in one session must all play the same one: the levels differ between them. The
//! numbers are decided in `scripts/game_versions.py`, which a test there keeps equal to this
//! table, reading it as text: keep each entry in the form of those below.

/// One version of B3313 this program knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Game {
    /// What the game's ROM tells its bridge, and a bridge a server: never `OTHER`.
    pub number: u8,
    /// The short word it goes by where its long name will not do: at the start of a line of a
    /// server's log, of a command its owner types for that game's session, and of a file kept
    /// for it. The key of `scripts/game_versions.py`.
    pub word: &'static str,
    /// Its name, after "B3313".
    pub name: &'static str,
}

/// No number: a game this program does not know, whose players share one session of a server.
pub const OTHER: u8 = 0;

pub const A2AE: Game = Game {
    number: 1,
    word: "a2ae",
    name: "Unabandoned A2 Anniversary Edition",
};
pub const V102H3: Game = Game {
    number: 2,
    word: "v102h3",
    name: "1.0.2 hotfix 3",
};
pub const V102H3UA: Game = Game {
    number: 3,
    word: "v102h3ua",
    name: "1.0.2 hotfix 3 with Unabandoned tweaks",
};

/// Every game this program knows.
pub const GAMES: &[Game] = &[A2AE, V102H3, V102H3UA];

/// The game numbered `number`, if this program knows it.
#[must_use]
pub const fn known(number: u8) -> Option<&'static Game> {
    let mut rest = GAMES;
    while let [game, others @ ..] = rest {
        if game.number == number {
            return Some(game);
        }
        rest = others;
    }
    None
}

/// The name of the game numbered `number`, if this program knows it.
#[must_use]
pub fn name(number: u8) -> Option<&'static str> {
    known(number).map(|game| game.name)
}

/// The game numbered `number` in words for a player or the server's owner: a newer program may
/// know games this one does not, so a number without a name is still said.
#[must_use]
pub fn describe(number: u8) -> String {
    name(number).map_or_else(
        || format!("a version of B3313 this program does not know (number {number})"),
        |name| format!("B3313 {name}"),
    )
}

/// The word for the games this program does not know, which share one session of a server.
pub const OTHER_WORD: &str = "other";

/// The word of the game numbered `number`: `OTHER_WORD` for a game this program does not know.
#[must_use]
pub const fn word(number: u8) -> &'static str {
    match known(number) {
        Some(game) => game.word,
        None => OTHER_WORD,
    }
}

/// Every game's word in a row, and then `OTHER_WORD`, for help that names them.
#[must_use]
pub fn words() -> String {
    let words: Vec<&str> = GAMES.iter().map(|game| game.word).collect();
    format!("{}, or {OTHER_WORD}", words.join(", "))
}

/// The game a word names, in any case of its letters: `OTHER` for `OTHER_WORD`, the games not
/// known.
#[must_use]
pub fn by_word(typed: &str) -> Option<u8> {
    if typed.eq_ignore_ascii_case(OTHER_WORD) {
        return Some(OTHER);
    }
    GAMES
        .iter()
        .find(|game| game.word.eq_ignore_ascii_case(typed))
        .map(|game| game.number)
}

#[cfg(test)]
mod tests {
    use super::{GAMES, OTHER, OTHER_WORD, by_word, describe, known, name, word, words};

    #[test]
    fn every_game_has_a_word_of_its_own_that_names_it_back() {
        for (index, game) in GAMES.iter().enumerate() {
            let its = word(game.number);
            assert_ne!(its, OTHER_WORD, "game {} has no word", game.number);
            assert_eq!(by_word(its), Some(game.number));
            assert_eq!(by_word(&its.to_ascii_uppercase()), Some(game.number));
            let earlier = GAMES.iter().take(index);
            assert!(earlier.into_iter().all(|other| other.word != its));
            assert!(words().contains(its));
        }
        assert_eq!(word(OTHER), OTHER_WORD);
        assert_eq!(word(200), OTHER_WORD);
        assert_eq!(by_word(OTHER_WORD), Some(OTHER));
        assert_eq!(by_word("kick"), None);
        assert!(words().ends_with(OTHER_WORD));
    }

    #[test]
    fn every_game_has_its_own_number_and_none_is_other() {
        for (index, game) in GAMES.iter().enumerate() {
            assert_ne!(game.number, OTHER, "0 means no game is known");
            assert_eq!(known(game.number), Some(game));
            let earlier = GAMES.iter().take(index);
            assert!(earlier.into_iter().all(|other| other.number != game.number));
        }
    }

    #[test]
    fn a_known_game_is_named_and_an_unknown_one_is_said_by_its_number() {
        for game in GAMES {
            assert_eq!(name(game.number), Some(game.name));
            assert_eq!(describe(game.number), format!("B3313 {}", game.name));
        }
        assert_eq!(name(OTHER), None);
        assert_eq!(name(200), None);
        assert!(describe(200).contains("200"), "{}", describe(200));
    }
}
