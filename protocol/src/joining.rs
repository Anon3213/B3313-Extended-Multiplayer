//! What a bridge and a server say to each other as a join begins, besides the handshake: which
//! save the bridge's game plays, and which the server's session wants played.
//!
//! A server may keep the save its players play (its settings' `progress = own`). A player's
//! own save is then never to be played there, so their program asks the server its terms
//! before it starts the game, starts it with a save apart from the player's, and says so as it
//! joins. All of it rides in the handshake's two payloads, which programs of before left
//! empty or never read: what the programs tell each other is otherwise as it was, and those of
//! before and after still join each other wherever no save is the server's.

/// What a server asks of whoever joins its session of one game.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Terms {
    /// The save the game must have been started with to play here: the server's own, by its
    /// number, which is another once the server's owner has emptied the save. None where
    /// players play their own saves. Never 0, which on the wire is none.
    pub save: Option<u64>,
}

impl Terms {
    /// The terms as a packet of kind `kind` carries them, after its header: the kind, and
    /// the save's number, or 0, which is no save's, where none is the server's.
    pub(crate) fn encode(self, kind: u8) -> [u8; 9] {
        let mut bytes = [kind; 9];
        if let Some((_, number)) = bytes.split_first_mut() {
            number.copy_from_slice(&self.save.unwrap_or(0).to_be_bytes());
        }
        bytes
    }

    /// Reads the save's number as `encode` wrote it.
    pub(crate) const fn decode(number: [u8; 8]) -> Self {
        let save = u64::from_be_bytes(number);
        Self {
            save: if save == 0 { None } else { Some(save) },
        }
    }
}

/// What a bridge says in its first handshake message, of the save its game plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claim {
    /// Nothing: a program of before these were said, whose game plays the player's own save
    /// and which could not have done otherwise.
    Legacy,
    /// It is not joining yet: it asks the terms, to start its game by them.
    Ask,
    /// Its game plays the player's own save.
    OwnSave,
    /// Its game was started with the server's save of this number.
    ServerSave(u64),
}

/// How a claim stands with a session's terms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// The game plays the save the session wants played.
    Fits,
    /// The session's save is the server's, and the program is too old to play any save but
    /// the player's own.
    Outdated,
    /// The game plays another save than the session wants: the player's own where the server's
    /// is wanted, or a server's where the player's own is, or a server's save since emptied.
    OtherSave,
}

const CLAIM_ASK: u8 = 1;
const CLAIM_OWN_SAVE: u8 = 2;
const CLAIM_SERVER_SAVE: u8 = 3;

impl Claim {
    /// What a game started by `terms` is to say as it joins.
    #[must_use]
    pub const fn of(terms: Terms) -> Self {
        match terms.save {
            Some(save) => Self::ServerSave(save),
            None => Self::OwnSave,
        }
    }

    /// The claim as the first handshake message carries it: nothing at all for `Legacy`.
    #[must_use]
    pub fn encode(self) -> Vec<u8> {
        match self {
            Self::Legacy => Vec::new(),
            Self::Ask => vec![CLAIM_ASK],
            Self::OwnSave => vec![CLAIM_OWN_SAVE],
            Self::ServerSave(save) => {
                let mut bytes = vec![CLAIM_SERVER_SAVE];
                bytes.extend_from_slice(&save.to_be_bytes());
                bytes
            }
        }
    }

    /// Reads what a first handshake message carried. Something this program does not know,
    /// as a newer one may say, is taken for the player's own save: the newer program's
    /// player then joins where that is played, and is told so where it is not.
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Self {
        match bytes {
            [] => Self::Legacy,
            [CLAIM_ASK] => Self::Ask,
            [CLAIM_SERVER_SAVE, save @ ..] => match <[u8; 8]>::try_from(save) {
                Ok(save) => Self::ServerSave(u64::from_be_bytes(save)),
                Err(_) => Self::OwnSave,
            },
            _ => Self::OwnSave,
        }
    }

    /// How a bridge that says this stands with a session that asks `terms`. `Ask` joins
    /// nothing, and is answered before this is looked at.
    #[must_use]
    pub fn standing(self, terms: Terms) -> Standing {
        match (self, terms.save) {
            (Self::Legacy | Self::OwnSave | Self::Ask, None) => Standing::Fits,
            (Self::ServerSave(played), Some(wanted)) if played == wanted => Standing::Fits,
            (Self::Legacy, Some(_)) => Standing::Outdated,
            _ => Standing::OtherSave,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Claim, Standing, Terms};

    const OWN: Terms = Terms { save: None };
    const SERVERS: Terms = Terms { save: Some(7) };

    #[test]
    fn a_claim_reads_back_and_a_program_of_before_says_nothing() {
        let claims = [
            Claim::Legacy,
            Claim::Ask,
            Claim::OwnSave,
            Claim::ServerSave(u64::MAX - 1),
        ];
        for claim in claims {
            assert_eq!(Claim::decode(&claim.encode()), claim);
        }
        assert_eq!(Claim::Legacy.encode(), Vec::<u8>::new());
        assert_eq!(Claim::of(OWN), Claim::OwnSave);
        assert_eq!(Claim::of(SERVERS), Claim::ServerSave(7));
    }

    #[test]
    fn what_is_not_known_is_taken_for_the_players_own_save() {
        // A kind a newer program may say, and a server's save cut short or run over.
        for unknown in [&[9_u8][..], &[3], &[3, 0, 0, 0], &[3; 12], &[1, 1], &[2, 0]] {
            assert_eq!(Claim::decode(unknown), Claim::OwnSave, "{unknown:?}");
        }
    }

    #[test]
    fn only_the_save_a_session_wants_is_played_in_it() {
        // Where players play their own saves, any program does, of before or after.
        assert_eq!(Claim::Legacy.standing(OWN), Standing::Fits);
        assert_eq!(Claim::OwnSave.standing(OWN), Standing::Fits);
        // But not a game started with a server's save, whose progress would never reach the
        // player's own.
        assert_eq!(Claim::ServerSave(7).standing(OWN), Standing::OtherSave);

        // Where the save is the server's, only a game started with that very save.
        assert_eq!(Claim::ServerSave(7).standing(SERVERS), Standing::Fits);
        assert_eq!(Claim::ServerSave(8).standing(SERVERS), Standing::OtherSave);
        assert_eq!(Claim::OwnSave.standing(SERVERS), Standing::OtherSave);
        // And a program of before cannot be, which is told another way.
        assert_eq!(Claim::Legacy.standing(SERVERS), Standing::Outdated);
    }
}
