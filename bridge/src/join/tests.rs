use super::{
    Hosting, copy_rom, current_rom, headline, host_password_for, is_own_server, not_joined,
    plays_servers_save,
};
use crate::game_setup::{Built, GAMES, Game};
use crate::session::HEADLINE_MOST;
use b3313_protocol::Terms;
use b3313_protocol::secure::{SecureError, ServerKey};
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

/// A folder of this test's own, empty, with the player's two files named in it. Nothing
/// reads those two here: what rebuilds the game is the test's.
fn scratch(name: &str) -> (PathBuf, (PathBuf, PathBuf)) {
    let folder = std::env::temp_dir().join(format!("b3313-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let _ = std::fs::create_dir_all(&folder);
    let sources = (folder.join("sm64.z64"), folder.join("b3313.bps"));
    (folder, sources)
}

/// Two of the games the panel builds: the one a test's ROM is, and another.
fn two_games() -> (&'static Game, &'static Game) {
    match GAMES.as_slice() {
        [first, second, ..] => (first, second),
        _ => unreachable!("the panel builds more than one game"),
    }
}

fn never_rebuilt(_: &Path, _: &Path) -> Result<Built, String> {
    unreachable!("this ROM is not one to build again")
}

/// The recompiled game this program downloads is said not to play a version it does not,
/// before it is started; a program the player chose themself is left to say so itself.
#[cfg(windows)]
#[test]
fn the_downloaded_recompiled_game_is_not_started_for_a_version_it_does_not_play() {
    use crate::recomp_download::RELEASE;
    let Some(folder) = crate::files::folder() else {
        return;
    };
    let program = folder
        .join("recomp")
        .join(format!("B3313Recompiled-{}-windows-x64", RELEASE.version))
        .join("B3313LiveRecompiled.exe");
    for game in &GAMES {
        let Some(rom) = game.rom_path() else {
            continue;
        };
        let refused = super::recomp_cannot_play(&program, &rom);
        assert_eq!(refused.is_some(), !RELEASE.plays(game.number()), "{game:?}");
        let by_hand = super::recomp_cannot_play(Path::new("Game.exe"), &rom);
        assert_eq!(by_hand, None);
    }
    // Nor is a ROM the panel did not build judged.
    assert_eq!(
        super::recomp_cannot_play(&program, Path::new("mine.z64")),
        None
    );
}

/// A session keeps only the start of the ROM, and that is enough to find the game by.
#[test]
fn the_rom_a_session_keeps_finds_the_game() -> std::io::Result<()> {
    use crate::ram::testing::{FakeProcess, rom, run_game};
    let code = rom();
    let mut whole = code.clone();
    whole.resize(4 << 20, 0xEE);
    let kept = super::rom_for_session(whole);
    assert!(kept.len() < 4 << 20);
    let process = FakeProcess::new(0, 0x0080_0000);
    run_game(&process, 0x0010_0000, &code)?;
    let found = crate::ram::attach(&process, &kept, crate::ram::Search::Everything)?;
    assert_eq!(found.base(), 0x0010_0000);
    Ok(())
}

#[test]
fn a_bots_copy_of_the_rom_is_made_once_and_again_when_the_rom_changes() -> std::io::Result<()> {
    let (folder, _) = scratch("bot-copy");
    let rom = folder.join("game.z64");
    let copy = folder.join("bots").join("game-bot1.z64");
    std::fs::write(&rom, b"first")?;
    copy_rom(&rom, &copy).map_err(std::io::Error::other)?;
    assert_eq!(std::fs::read(&copy)?, b"first");

    // A copy as long as the ROM, and written since, is kept as it is.
    std::fs::write(&copy, b"FIRST")?;
    copy_rom(&rom, &copy).map_err(std::io::Error::other)?;
    assert_eq!(std::fs::read(&copy)?, b"FIRST");

    // A ROM built anew is copied again.
    std::fs::write(&rom, b"second one")?;
    copy_rom(&rom, &copy).map_err(std::io::Error::other)?;
    assert_eq!(std::fs::read(&copy)?, b"second one");
    Ok(())
}

#[test]
fn a_rom_the_player_chose_themself_is_taken_as_it_is() -> std::io::Result<()> {
    let (folder, sources) = scratch("own-rom");
    let rom = folder.join("mine.z64");
    std::fs::write(&rom, b"whatever the player built")?;
    let taken = current_rom(&rom, None, Some(&sources), never_rebuilt);
    assert_eq!(
        taken.as_deref(),
        Ok(b"whatever the player built".as_slice())
    );
    Ok(())
}

#[test]
fn an_older_panels_game_is_built_again_and_the_new_one_played() -> std::io::Result<()> {
    let (folder, sources) = scratch("rebuilt");
    let (game, _) = two_games();
    let rom = folder.join("game.z64");
    std::fs::write(&rom, b"built by an older panel")?;
    let rebuild = |sm64: &Path, patch: &Path| {
        // From the player's two files, and over the old game.
        assert_eq!((sm64, patch), (sources.0.as_path(), sources.1.as_path()));
        std::fs::write(&rom, b"built anew").map_err(|error| error.to_string())?;
        Ok(Built {
            rom: rom.clone(),
            game,
        })
    };
    let taken = current_rom(&rom, Some(game), Some(&sources), rebuild);
    assert_eq!(taken.as_deref(), Ok(b"built anew".as_slice()));
    Ok(())
}

#[test]
fn a_game_that_another_versions_patch_cannot_renew_is_not_played() -> std::io::Result<()> {
    let (folder, sources) = scratch("other-patch");
    let (game, other) = two_games();
    let rom = folder.join("game.z64");
    std::fs::write(&rom, b"built by an older panel")?;
    // The patch chosen is the other version's, so that is the game built, elsewhere.
    let rebuild = |_: &Path, _: &Path| {
        let built = folder.join("other game.z64");
        std::fs::write(&built, b"the other version").map_err(|error| error.to_string())?;
        Ok(Built {
            rom: built,
            game: other,
        })
    };
    let Err(refusal) = current_rom(&rom, Some(game), Some(&sources), rebuild) else {
        unreachable!("the old game must not be played as though it were new");
    };
    // Both versions are named, so the player knows which patch to choose.
    assert!(refusal.contains(game.name()), "{refusal}");
    assert!(refusal.contains(other.name()), "{refusal}");
    Ok(())
}

#[test]
fn an_older_panels_game_with_nothing_to_build_it_from_is_refused() -> std::io::Result<()> {
    let (folder, _) = scratch("no-sources");
    let (game, _) = two_games();
    let rom = folder.join("game.z64");
    std::fs::write(&rom, b"built by an older panel")?;
    let refused = current_rom(&rom, Some(game), None, never_rebuilt);
    assert!(refused.is_err_and(|message| message.contains("Set the game up again")));
    Ok(())
}

fn address(text: &str) -> SocketAddr {
    text.parse()
        .unwrap_or_else(|_| unreachable!("the test's address"))
}

#[test]
fn a_servers_save_is_played_only_by_a_game_started_for_it() {
    let own = Terms::default();
    let servers = Terms {
        save: Some(7),
        mods: 0,
    };
    // Where players play their own, a game is joined with as it is, running or not.
    assert_eq!(plays_servers_save(own, None), Ok(false));
    assert_eq!(plays_servers_save(own, Some(41)), Ok(false));
    // Where the save is the server's, the game is started with it.
    assert_eq!(plays_servers_save(servers, None), Ok(true));
    // And one already running, which was not, is not joined with: the player is told to
    // close it, and why, so that their own save is never played there.
    let running = plays_servers_save(servers, Some(41));
    let Err((headline, reason, _)) = running else {
        unreachable!("a game with some other save was to be joined with");
    };
    assert_eq!(headline, headline::CLOSE_THE_GAME);
    assert!(
        reason.contains("Close the emulator") && reason.contains("not touched"),
        "{reason}"
    );
}

#[test]
fn what_happened_to_a_session_is_said_in_few_enough_words_for_the_sidebar() {
    for headline in headline::ALL {
        let length = headline.chars().count();
        assert!((1..=HEADLINE_MOST).contains(&length), "{headline}");
    }
    // A join that failed is told by what failed, where the panel can tell.
    let wrong_password = io::Error::new(
        io::ErrorKind::PermissionDenied,
        crate::client::WrongPassword,
    );
    assert_eq!(not_joined(&wrong_password).0, headline::WRONG_PASSWORD);
    // The same kind of error from the system, as Linux refusing the emulator's memory, is
    // no wrong password.
    let not_allowed = io::Error::new(io::ErrorKind::PermissionDenied, "ptrace_scope");
    assert_eq!(not_joined(&not_allowed).0, headline::COULD_NOT_JOIN);
    let full = io::Error::other("the session is full");
    let (headline, reason, _) = not_joined(&full);
    assert_eq!(headline, headline::COULD_NOT_JOIN);
    assert_eq!(reason, "Could not join: the session is full.");
}

#[test]
fn only_this_pcs_own_server_is_sent_the_host_password() -> Result<(), SecureError> {
    let hosting = Hosting {
        address: address("0.0.0.0:41313"),
        key: ServerKey::generate()?.public(),
        host_password: String::new(),
    };
    assert!(is_own_server(address("127.0.0.1:41313"), None, &hosting));
    assert!(is_own_server(address("[::1]:41313"), None, &hosting));
    // Another server on this PC, and one on another PC at the same port: 203.0.113.0/24 is
    // kept for documentation, so it is no address of this PC.
    assert!(!is_own_server(address("127.0.0.1:41314"), None, &hosting));
    assert!(!is_own_server(address("203.0.113.7:41313"), None, &hosting));
    // The player's own invite: the address others reach the server at, with its key.
    let public = address("203.0.113.7:41313");
    assert!(is_own_server(public, Some(hosting.key), &hosting));
    let another = ServerKey::generate()?.public();
    assert!(!is_own_server(public, Some(another), &hosting));
    Ok(())
}

#[test]
fn the_host_password_typed_goes_to_any_server_but_this_panels_own() -> Result<(), SecureError> {
    let typed = || "given by its owner".to_owned();
    // Someone else's server: what the player typed, or nothing if they typed nothing.
    assert_eq!(host_password_for(None, typed()), "given by its owner");
    assert_eq!(host_password_for(None, String::new()), "");
    // This panel's own: the password it was started with, whatever is in the field.
    let own = Hosting {
        address: address("127.0.0.1:41313"),
        key: ServerKey::generate()?.public(),
        host_password: "made up by the panel".to_owned(),
    };
    assert_eq!(
        host_password_for(Some(own), typed()),
        "made up by the panel"
    );
    Ok(())
}

/// A host password the server could never take is refused before the server is asked or
/// a game started, in the words a session would refuse it with.
#[test]
fn a_host_password_that_cannot_be_sent_is_refused_before_anything_starts() -> io::Result<()> {
    let (folder, _) = scratch("unsendable-host-password");
    let rom = folder.join("game.z64");
    std::fs::write(&rom, [0; 0x1040])?;
    // A server that is there and never answers, which a join would wait out.
    let silent = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    let request = super::Request {
        rom,
        sources: None,
        pid: None,
        recomp: None,
        server_mods: super::Taking::Ask,
        mod_choices: super::Choices::new(),
        server: silent.local_addr()?.to_string(),
        password: String::new(),
        host_password: "é".to_owned(),
        name: String::new(),
        outfit: None,
        chat_key: None,
        chat_seconds: 8,
        chat_lines: 6,
        chat_on_hover: false,
        chat_size: crate::text::ChatSize::Normal,
        minimap: true,
        map_key: None,
        health: true,
        timer: true,
        bot_port: None,
        hosting: None,
        bot_of: None,
    };
    let (notify, notices) = std::sync::mpsc::channel();
    let heard = super::Heard {
        typed: std::sync::mpsc::channel().1,
        choices: std::sync::mpsc::channel().1,
        notify,
    };
    let started = std::time::Instant::now();
    let ready = request.ready(&std::sync::atomic::AtomicBool::new(false), &heard);
    let _ = std::fs::remove_dir_all(&folder);

    let Err((_, reason, _)) = ready else {
        return Err(io::Error::other("ready to join"));
    };
    assert!(
        reason.contains("The host password may hold only"),
        "{reason}"
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    assert!(notices.try_recv().is_err(), "something was started");
    Ok(())
}
