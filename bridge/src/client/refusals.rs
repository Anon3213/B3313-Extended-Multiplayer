//! Why a join was refused or given up, each its own error, so that whoever joined can tell
//! them apart and say each in the player's words.

use b3313_protocol::secure::PublicKey;
use b3313_protocol::{RejectReason, game};
use std::fmt;
use std::io;

/// Why a join was given up though the server answered and knew the password: it is not the
/// server the player meant, whose key they had from a join code or an earlier join.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WrongServer {
    pub expected: PublicKey,
    pub met: PublicKey,
}

impl fmt::Display for WrongServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the server that answered is not the one expected: its key is {}, and the one \
             expected is {}. If its owner set it up anew or moved it to another PC, ask them \
             for its new join code",
            self.met, self.expected
        )
    }
}

impl std::error::Error for WrongServer {}

/// The two keys, if `error` is a join given up because another server answered.
#[must_use]
pub fn wrong_server(error: &io::Error) -> Option<WrongServer> {
    error.get_ref()?.downcast_ref().copied()
}

/// Why a join was refused by the server: the session's password was wrong, or the server keeps
/// out for a minute a network that showed it a few wrong ones. Its own type, as other refusals
/// share its kind, `PermissionDenied`: on Linux, the emulator's memory that the system will not
/// let the bridge read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WrongPassword;

impl fmt::Display for WrongPassword {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A server refuses an address whose network showed it a few wrong passwords just now
        // in the same words, whatever password comes from it: someone else may share it.
        f.write_str(
            "the session password is wrong, or was tried wrong too often from your network just \
             now; if it is right, wait a minute and try again",
        )
    }
}

impl std::error::Error for WrongPassword {}

/// Whether `error` is the server refusing the session's password.
#[must_use]
pub fn is_wrong_password(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(<dyn std::error::Error + Send + Sync>::is::<WrongPassword>)
}

/// Why a join was refused by the server: it runs another version of the protocol, newer than
/// this bridge's or older.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct OtherVersion {
    pub(super) newer: bool,
}

impl fmt::Display for OtherVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.newer {
            "the server runs a newer version of B3313 Extended Multiplayer than yours; update \
             yours to join"
        } else {
            "the server runs an older version of B3313 Extended Multiplayer than yours; its \
             owner needs to update it"
        })
    }
}

impl std::error::Error for OtherVersion {}

/// Why a join was refused by the server: its session has every place taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SessionFull;

impl fmt::Display for SessionFull {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the session is full")
    }
}

impl std::error::Error for SessionFull {}

/// Whether `error` is the server refusing a player for a session with every place taken.
#[must_use]
pub fn is_session_full(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(<dyn std::error::Error + Send + Sync>::is::<SessionFull>)
}

/// Whether `error` says this PC has no network to reach the server over just now.
pub(crate) fn is_no_network(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NetworkUnreachable
            | io::ErrorKind::HostUnreachable
            | io::ErrorKind::NetworkDown
            | io::ErrorKind::AddrNotAvailable
    )
}

/// What a player is told whose game is the version of B3313 numbered `own`, on being refused
/// by a session that plays the one numbered `session`.
fn wrong_game(session: u8, own: u8) -> String {
    format!(
        "this session is playing {}, and your game is {}; everyone in a session must play the \
         same version of B3313",
        game::describe(session),
        game::describe(own)
    )
}

/// Why a join was refused by the server: its session wants another save played than the game
/// has (`b3313_protocol::joining`). The server keeps the save its players play and the game
/// was not started with it as it now is, as after its owner emptied it; or the game was
/// started with a server's save and the session's players play their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OtherSave;

impl fmt::Display for OtherSave {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "the game was not started with the save this server's session plays, which may \
             have been emptied or changed by its owner since; join again, and the game is \
             started with the right one",
        )
    }
}

impl std::error::Error for OtherSave {}

/// Whether `error` is the server refusing the save the game plays.
#[must_use]
pub fn is_other_save(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(<dyn std::error::Error + Send + Sync>::is::<OtherSave>)
}

/// Why the server's reply did not let a player of `game` in, as the join's error.
pub(super) fn refusal(reason: RejectReason, game: u8) -> io::Error {
    match reason {
        RejectReason::Full => io::Error::other(SessionFull),
        RejectReason::WrongGame(session) => io::Error::other(wrong_game(session, game)),
        RejectReason::OtherSave => io::Error::other(OtherSave),
        // Said outside the handshake, never in its reply.
        RejectReason::WrongVersion | RejectReason::WrongPassword => {
            io::Error::other("the server's answer made no sense")
        }
    }
}
