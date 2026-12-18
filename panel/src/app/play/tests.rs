use super::{
    PlayState, Standing, bot_noted, ended_noted, hit_noted, keep_changed, outfit_chosen_in_game,
    sentence,
};
use b3313_bridge::assist::BotNotice;
use b3313_protocol::{HitKind, Outfit, PlayerId};

/// A setting changed in the game's menu is kept; one it left alone keeps what the panel chose
/// meanwhile, rather than going back to what the session began with.
#[test]
fn only_what_the_games_menu_changed_is_kept() {
    let mut lines_chosen_here = 6;
    keep_changed(&mut lines_chosen_here, 3, &3);
    assert_eq!(lines_chosen_here, 6);
    keep_changed(&mut lines_chosen_here, 8, &3);
    assert_eq!(lines_chosen_here, 8);
}

/// What a crash report keeps of what the session told the page names no player, server or
/// folder, which the page shows and a report, meant to be shared, must not.
#[test]
fn what_a_report_keeps_of_the_session_names_nobody_and_no_folder() {
    let Some(player) = PlayerId::new(3) else {
        unreachable!("the test's player number");
    };
    let why = r"Could not open D:\Rosalina\bots: the port 41400 is in use";
    let noted = [
        ended_noted(
            "Game not started",
            r"Could not start D:\Rosalina\B3313LiveRecompiled.exe at rosalina-home.org",
        ),
        bot_noted(&BotNotice::Unavailable(why.to_owned())),
        bot_noted(&BotNotice::Listening(([127, 0, 0, 1], 41400).into())),
        hit_noted(player, HitKind::Punch, true),
        hit_noted(player, HitKind::Kick, false),
    ];
    for noted in &noted {
        for private in ["Rosalina", "rosalina", "D:", "127.0.0.1"] {
            assert!(!noted.as_str().contains(private), "{noted:?}");
        }
    }
    // What names nobody stays, to tell what happened.
    assert!(noted[0].as_str().contains("Game not started"));
    assert!(noted[2].as_str().contains("41400"));
    assert_eq!(noted[3].as_str(), "Player 3 punched you");
    assert_eq!(noted[4].as_str(), "You kicked player 3");
}

#[test]
fn only_an_outfit_the_player_chose_in_the_game_is_kept_for_the_next_session() {
    let (Some(orange), Some(green), Some(pink), Some(player)) = (
        Outfit::named("orange"),
        Outfit::named("green"),
        Outfit::named("pink"),
        PlayerId::new(3),
    ) else {
        unreachable!("the test's outfits and player number");
    };
    let by_number = Outfit::of_player(player);
    // Each as the first told in a session.
    let chosen = |kept, worn| outfit_chosen_in_game(kept, worn, player, &mut None);
    // /color green, over an outfit chosen before or over none.
    assert_eq!(chosen(Some(pink), green), Some(green));
    assert_eq!(chosen(None, green), Some(green));
    // What is kept already, and what the server gives by the number to one who never chose.
    assert_eq!(chosen(Some(green), green), None);
    assert_eq!(chosen(None, by_number), None);
    // The seekers' orange, chosen by /color while no game is played, is the player's too;
    // a game's dressing is never told as their own (`Event::OwnOutfit`).
    assert_eq!(chosen(Some(green), orange), Some(orange));
    assert_eq!(chosen(Some(orange), green), Some(green));
}

/// Joined again under another number, as after the server started again, the player asks
/// for what they wore, the outfit of the number before, which they never chose.
#[test]
fn the_outfit_given_by_an_earlier_number_is_not_taken_for_a_choice() {
    let (Some(green), Some(first), Some(second)) =
        (Outfit::named("green"), PlayerId::new(3), PlayerId::new(4))
    else {
        unreachable!("the test's outfit and player numbers");
    };
    let given_first = Outfit::of_player(first);
    assert_ne!(given_first, Outfit::of_player(second));
    let mut given = None;
    assert_eq!(
        outfit_chosen_in_game(None, given_first, first, &mut given),
        None
    );
    assert_eq!(
        outfit_chosen_in_game(None, given_first, second, &mut given),
        None
    );
    // /color green, under the new number: the player's own.
    assert_eq!(
        outfit_chosen_in_game(None, green, second, &mut given),
        Some(green)
    );
}

#[test]
fn a_state_reads_the_same_everywhere_and_names_what_the_session_plays() {
    let until = std::time::Instant::now();
    let Some(player) = PlayerId::new(1) else {
        unreachable!("the test's player number");
    };
    let states = [
        PlayState::Idle,
        PlayState::WaitingForGame,
        PlayState::Joining,
        PlayState::Reconnecting { until },
        PlayState::Playing {
            player,
            since: until,
        },
        PlayState::Ended {
            headline: "Password refused",
            reason: String::new(),
            left: false,
            detail: None,
        },
        PlayState::Ended {
            headline: "",
            reason: String::new(),
            left: true,
            detail: None,
        },
    ];
    for state in &states {
        let recomp = state.words(true);
        assert!(!recomp.headline.is_empty() && !recomp.meaning.is_empty());
        // The recompiled game runs in no RetroArch.
        assert!(!recomp.meaning.contains("RetroArch"), "{state:?}");
        assert_eq!(recomp.standing, state.words(false).standing, "{state:?}");
    }
    assert!(
        PlayState::WaitingForGame
            .words(false)
            .meaning
            .contains("RetroArch")
    );
    // Marked as the sidebar marks it: on the way in, in, out by choice, or put out.
    let standings: Vec<Standing> = states.iter().map(|s| s.words(false).standing).collect();
    assert_eq!(
        standings,
        [
            Standing::Out,
            Standing::Busy,
            Standing::Busy,
            Standing::Busy,
            Standing::Playing,
            Standing::Failed,
            Standing::Out,
        ]
    );
    assert_eq!(sentence("you left the session"), "You left the session.");
}
