//! What a bridge and a server say to each other as a join begins, besides the handshake: which
//! save the bridge's game plays, and which the server's session wants played.
//!
//! A server may keep the save its players play (its settings' `progress = own`). A player's
//! own save is then never to be played there, so their program asks the server its terms
//! before it starts the game, starts it with a save apart from the player's, and says so as it
//! joins. All of it rides in the handshake's two payloads, with each side's `Features`.

use crate::features::Features;

/// What a bridge says in its first handshake message: what it can do, and the save its game
/// plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Opening {
    pub features: Features,
    pub claim: Claim,
}

impl Opening {
    /// The features, then the claim.
    #[must_use]
    pub fn encode(self) -> Vec<u8> {
        let mut bytes = self.features.to_bytes().to_vec();
        bytes.extend_from_slice(&self.claim.encode());
        bytes
    }

    /// Reads what `encode` wrote. Too short to hold the features is none, and the player's own
    /// save, as any claim this program does not know is.
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Self {
        match bytes.split_first_chunk::<4>() {
            Some((features, claim)) => Self {
                features: Features::from_bytes(*features),
                claim: Claim::decode(claim),
            },
            None => Self {
                features: Features::NONE,
                claim: Claim::OwnSave,
            },
        }
    }
}

/// What a server asks of whoever joins its session of one game.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Terms {
    /// The save the game must have been started with to play here: the server's own, by its
    /// number, which is another once the server's owner has emptied the save. None where
    /// players play their own saves. Never 0, which on the wire is none.
    pub save: Option<u64>,
    /// How many mods the server offers to players who lack them (`offers`). With any, the
    /// server keeps the channel of this asking, to ask it for them over.
    pub mods: u8,
}

impl Terms {
    /// The terms as a packet of kind `kind` carries them, after its header: the kind, the
    /// save's number, or 0, which is no save's, where none is the server's, and the mods
    /// offered.
    pub(crate) fn encode(self, kind: u8) -> [u8; 10] {
        let mut bytes = [kind; 10];
        if let Some(number) = bytes.get_mut(1..9) {
            number.copy_from_slice(&self.save.unwrap_or(0).to_be_bytes());
        }
        if let Some(mods) = bytes.last_mut() {
            *mods = self.mods;
        }
        bytes
    }

    /// Reads the save's number and the mods offered as `encode` wrote them.
    pub(crate) const fn decode(number: [u8; 8], mods: u8) -> Self {
        let save = u64::from_be_bytes(number);
        Self {
            save: if save == 0 { None } else { Some(save) },
            mods,
        }
    }
}

/// What a bridge says in its first handshake message, of the save its game plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claim {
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

    /// The claim as the first handshake message carries it.
    #[must_use]
    pub fn encode(self) -> Vec<u8> {
        match self {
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
            (Self::OwnSave | Self::Ask, None) => Standing::Fits,
            (Self::ServerSave(played), Some(wanted)) if played == wanted => Standing::Fits,
            _ => Standing::OtherSave,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Claim, Standing, Terms};

    const OWN: Terms = Terms {
        save: None,
        mods: 0,
    };
    const SERVERS: Terms = Terms {
        save: Some(7),
        mods: 3,
    };

    #[test]
    fn a_claim_reads_back() {
        let claims = [Claim::Ask, Claim::OwnSave, Claim::ServerSave(u64::MAX - 1)];
        for claim in claims {
            assert_eq!(Claim::decode(&claim.encode()), claim);
        }
        assert_eq!(Claim::of(OWN), Claim::OwnSave);
        assert_eq!(Claim::of(SERVERS), Claim::ServerSave(7));
    }

    #[test]
    fn what_is_not_known_is_taken_for_the_players_own_save() {
        // Nothing, a kind a newer program may say, and a server's save cut short or run over.
        for unknown in [
            &[][..],
            &[9],
            &[3],
            &[3, 0, 0, 0],
            &[3; 12],
            &[1, 1],
            &[2, 0],
        ] {
            assert_eq!(Claim::decode(unknown), Claim::OwnSave, "{unknown:?}");
        }
    }

    #[test]
    fn only_the_save_a_session_wants_is_played_in_it() {
        // Where players play their own saves, a game that plays its player's own does.
        assert_eq!(Claim::OwnSave.standing(OWN), Standing::Fits);
        // But not a game started with a server's save, whose progress would never reach the
        // player's own.
        assert_eq!(Claim::ServerSave(7).standing(OWN), Standing::OtherSave);

        // Where the save is the server's, only a game started with that very save.
        assert_eq!(Claim::ServerSave(7).standing(SERVERS), Standing::Fits);
        assert_eq!(Claim::ServerSave(8).standing(SERVERS), Standing::OtherSave);
        assert_eq!(Claim::OwnSave.standing(SERVERS), Standing::OtherSave);
    }
}
