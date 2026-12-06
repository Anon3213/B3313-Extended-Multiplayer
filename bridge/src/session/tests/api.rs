//! What a session is given and what it says of how it ended.

use crate::session::testing::options;
use crate::session::{End, HEADLINE_MOST, Options};
use b3313_protocol::RemoveReason;
use std::io;
use std::net::Ipv4Addr;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;

#[test]
fn a_session_says_at_every_join_which_save_its_game_was_started_with() {
    use crate::client::Playing;
    use b3313_protocol::Claim;
    let server = (Ipv4Addr::LOCALHOST, 1).into();
    // The player's own, unless the game was started for a server that keeps its own.
    let own = options(server);
    let claim = Claim::OwnSave;
    assert_eq!(own.playing(2), Playing { game: 2, claim });
    let servers = Options {
        save: Some(7),
        ..options(server)
    };
    let claim = Claim::ServerSave(7);
    assert_eq!(servers.playing(3), Playing { game: 3, claim });
}

/// A host password the server could never take is refused before the game is looked for,
/// in words the player can act on.
#[test]
fn a_host_password_that_cannot_be_sent_is_refused_before_joining() -> io::Result<()> {
    let server = (Ipv4Addr::LOCALHOST, 9).into();
    let (_input, inputs) = mpsc::channel();
    let with = |host_password: String| Options {
        host_password,
        ..options(server)
    };
    for password in ["x".repeat(65), "tab\there".to_owned(), "é".to_owned()] {
        let ran = super::run(&with(password), &AtomicBool::new(false), &inputs, |_| {});
        let Err(error) = ran else {
            return Err(io::Error::other(format!("ran as {ran:?}")));
        };
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(error.to_string(), super::HOST_PASSWORD_UNSENDABLE);
    }
    assert!(with("x".repeat(64)).check().is_ok());
    assert!(with(String::new()).check().is_ok(), "none at all");
    Ok(())
}

#[test]
fn every_way_a_session_ends_is_said_in_few_enough_words_for_the_sidebar() {
    let failed = || io::Error::other("the system's own words, however long they are");
    let ends = [
        End::Left,
        End::GameClosed(failed()),
        End::OtherGame,
        End::ServerSilent,
        End::Removed(RemoveReason::Kicked),
        End::Removed(RemoveReason::Banned),
        End::Removed(RemoveReason::Ended),
        End::Removed(RemoveReason::Restarting),
        End::Refused(failed()),
        End::NetworkFailing(failed()),
    ];
    for end in ends {
        let headline = end.headline();
        let length = headline.chars().count();
        assert!((1..=HEADLINE_MOST).contains(&length), "{headline}");
        // A few words of its own, not the sentence cut short.
        assert!(!headline.ends_with('.'), "{headline}");
    }
}
