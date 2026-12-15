use super::window::SIDEBAR_SNAP_WIDTH;
use super::{
    Passwords, Preferences, RECENT_FILES, SIDEBAR_WIDTH_DEFAULT, SIDEBAR_WIDTH_MAX,
    SIDEBAR_WIDTH_MIN, TOOLTIP_SECONDS_DEFAULT, WindowPlacement, dragged_sidebar, sidebar_width,
};
use super::{SavedServer, StartPage};
use crate::columns::Widths;
use crate::dashboard::{Kind, LogColumn, PlayerColumn};
use crate::format::RateUnit;
use crate::overview_layout::{OverviewLayout, PanelKind};
use crate::page_layout::{ArrangedPage, PageLayouts};
use crate::sort::{Sort, SortOrder};
use b3313_bridge::player::{LastServer, PlayerSettings};
use b3313_bridge::server_mods::{Choices, Taking};

#[test]
fn the_command_line_bridge_reads_the_player_settings_written_here() {
    let saved = |address: &str, password: &str| SavedServer {
        address: address.to_owned(),
        password: Some(password.to_owned()),
        host_password: Some("crown".to_owned()),
        unknown: Vec::new(),
    };
    let preferences = Preferences {
        rom: Some("game.z64".into()),
        sm64_rom: Some("sm64.z64".into()),
        b3313_patch: Some("b3313.bps".into()),
        recomp: Some(r"recomp\Game.exe".into()),
        player_name: "Luigi".to_owned(),
        player_outfit: Outfit::named("green"),
        chat_key: Some('y'),
        chat_seconds: 15,
        chat_lines: 3,
        chat_on_hover: true,
        chat_size: ChatSize::Large,
        minimap: false,
        map_key: None,
        timer: false,
        bot_port: Some(33200),
        server_mods: Taking::Never,
        mod_choices: Choices::from([([1; 32], true), ([2; 32], false)]),
        servers: vec![saved("here:1", "in"), saved("there:2", "other")],
        ..Preferences::default()
    };
    let read = PlayerSettings::parse(&preferences.format());
    let expected = PlayerSettings {
        rom: Some("game.z64".into()),
        sources: Some(("sm64.z64".into(), "b3313.bps".into())),
        recomp: Some(r"recomp\Game.exe".into()),
        name: "Luigi".to_owned(),
        outfit: Outfit::named("green"),
        chat_key: Some('y'),
        chat_seconds: 15,
        chat_lines: 3,
        chat_on_hover: true,
        chat_size: ChatSize::Large,
        minimap: false,
        map_key: None,
        timer: false,
        bot_port: Some(33200),
        server_mods: Taking::Never,
        mod_choices: Choices::from([([1; 32], true), ([2; 32], false)]),
        last_server: Some(LastServer {
            address: "here:1".to_owned(),
            password: Some("in".to_owned()),
            host_password: Some("crown".to_owned()),
        }),
    };
    assert_eq!(read, expected);
    // And the defaults are the same defaults.
    assert_eq!(
        PlayerSettings::parse(&Preferences::default().format()),
        PlayerSettings::default()
    );
}
use crate::theme::{Mode, ThemeName};
use crate::zoom::Zoom;
use b3313_bridge::text::ChatSize;
use b3313_protocol::Outfit;
use b3313_protocol::secure::{SecureError, ServerKey, join_code};
use std::path::{Path, PathBuf};

fn passwords<'a>(session: &'a str, host: &'a str) -> Passwords<'a> {
    Passwords { session, host }
}

#[test]
fn large_chat_and_a_bots_port_read_back_and_are_off_unless_named() {
    let mut preferences = Preferences {
        chat_size: ChatSize::Large,
        bot_port: Some(40000),
        ..Preferences::default()
    };
    assert_eq!(Preferences::parse(&preferences.format()), preferences);
    preferences.bot_port = None;
    assert_eq!(Preferences::parse(&preferences.format()).bot_port, None);
    assert_eq!(Preferences::parse("").bot_port, None);
    assert_eq!(Preferences::parse("bot_port = 0\n").bot_port, None);
    assert_eq!(
        Preferences::parse("chat_size = huge\n").chat_size,
        ChatSize::Normal
    );
}

#[test]
fn fewer_chat_lines_and_the_chat_on_hover_read_back_and_hover_is_off_unless_named() {
    let preferences = Preferences {
        chat_lines: 2,
        chat_on_hover: true,
        ..Preferences::default()
    };
    assert_eq!(Preferences::parse(&preferences.format()), preferences);
    let usual = Preferences::parse("");
    assert_eq!((usual.chat_lines, usual.chat_on_hover), (6, false));
    assert_eq!(Preferences::parse("chat_lines = 9\n").chat_lines, 6);
}

#[test]
fn the_minimap_is_shown_unless_turned_off_and_its_key_is_m_unless_named() {
    let usual = Preferences::parse("");
    assert_eq!((usual.minimap, usual.map_key), (true, Some('m')));
    assert!(usual.timer, "the timer is shown unless turned off");
    let off = Preferences {
        minimap: false,
        map_key: None,
        timer: false,
        ..Preferences::default()
    };
    assert_eq!(Preferences::parse(&off.format()), off);
    // The health switch of earlier versions in a saved file changes no setting, in either
    // parser; the panel keeps a line it does not know, as it does of a newer version's.
    let old = format!("health = false\n{}", off.format());
    let read = Preferences::parse(&old);
    assert_eq!(
        read.unknown,
        [("health".to_owned(), "false".to_owned())],
        "kept, not acted on"
    );
    assert_eq!(
        Preferences {
            unknown: Vec::new(),
            ..read
        },
        off
    );
    assert_eq!(
        PlayerSettings::parse(&old),
        PlayerSettings::parse(&off.format())
    );
    assert_eq!(Preferences::parse("map_key = N\n").map_key, Some('n'));
}

#[test]
fn preferences_read_back_and_anything_odd_keeps_its_default() {
    let mut preferences = Preferences {
        zoom: Zoom::default().larger().larger(),
        theme: ThemeName::Sepia,
        mode: Mode::Light,
        clock_24h: Some(true),
        window: Some(WindowPlacement {
            maximized: true,
            x: -1200.,
            y: 40.,
            width: 1400.,
            height: 900.,
        }),
        tooltip_seconds: 8,
        sidebar_width: 300,
        sidebar_collapsed: true,
        overview: {
            let mut overview = OverviewLayout::default();
            overview.add(PanelKind::Log);
            overview.move_to(PanelKind::Log, 1);
            overview
        },
        pages: {
            let mut pages = PageLayouts::default();
            pages
                .of_mut(ArrangedPage::Players)
                .nudge("chat", true, &["chat", "table"]);
            pages
                .of_mut(ArrangedPage::Preferences)
                .nudge("reset", false, &["shortcuts", "reset"]);
            pages
        },
        alerts: false,
        alert_sound: true,
        reopen_settings: false,
        start_server: true,
        streamer_mode: true,
        open_port: false,
        listen_address: Some("0.0.0.0:41313".to_owned()),
        invite_name: Some("home.example.org".to_owned()),
        recent_files: Vec::new(),
        seen_crash: Some("crash-2026-11-09-140322".to_owned()),
        alert_kinds: Vec::new(),
        message_seconds: 15,
        confirm_stop: false,
        remember_views: false,
        player_sort: Sort::by(PlayerColumn::Loss).select(PlayerColumn::Loss),
        log_sort: Sort::by(LogColumn::Kind),
        ban_order: SortOrder::Descending,
        log_kinds: vec![Kind::Flag],
        rate_unit: RateUnit::Bits,
        compact: true,
        start_page: StartPage::Log,
        rom: Some(PathBuf::from(r"C:\games\b3313 mp.z64")),
        sm64_rom: Some(PathBuf::from(r"C:\games\Super Mario 64 (USA).z64")),
        b3313_patch: Some(PathBuf::from(r"C:\games\b3313 a2ae.bps")),
        player_name: "Luigi the 2nd".to_owned(),
        player_outfit: Outfit::named("teal"),
        chat_key: Some('y'),
        chat_seconds: 30,
        servers: Vec::new(),
        // The columns' widths, the chat's size and the bot's port: their own tests.
        ..Preferences::default()
    };
    preferences.remember_server("example.net:41313", Some(passwords("a=b c", "")));
    // With a host password too, and with one alone, for a server anyone may join.
    preferences.remember_server("203.0.113.9:41313", Some(passwords("in", "a = crown")));
    preferences.remember_server("open.example:41313", Some(passwords("", "crown")));
    preferences.remember_server("192.168.1.20:41313", None);
    preferences.remember_file(Path::new(r"C:\servers\a b.conf"));
    preferences.remember_file(Path::new(r"C:\servers\other.conf"));
    assert_eq!(Preferences::parse(&preferences.format()), preferences);
    // Turned off, the chat's key stays off, where a file without it has the usual one.
    preferences.chat_key = None;
    assert_eq!(Preferences::parse(&preferences.format()).chat_key, None);
    assert_eq!(Preferences::parse("").chat_key, Some('t'));
    // A time for the chat that cannot be chosen leaves the usual one.
    assert_eq!(Preferences::parse("chat_seconds = 1\n").chat_seconds, 8);
    let odd = Preferences::parse(
        "zoom_percent = 133\ntheme = plaid\nalerts = maybe\nmode = dim\nclock = 13h\n\
         window = windowed 1 2 -3 4\ntooltip_seconds = 99\nsidebar_width = 20\n\
         sidebar_collapsed = yes\nmessage_seconds = 2\nplayer_sort = loss\n\
         rate_unit = nibbles\ndensity = cozy\nstart_page = nowhere\nban_order = up\n",
    );
    assert_eq!(odd, Preferences::default());
    assert_eq!(Preferences::parse(""), Preferences::default());
    // A file from before these preferences existed keeps its size.
    let older = Preferences::parse("zoom_percent = 150\n");
    assert_eq!(older.zoom.percent(), 150);
    assert_eq!(older.theme, ThemeName::Blue);
    assert!(older.alerts);
    assert!(
        !older.streamer_mode,
        "streamer mode is off unless turned on"
    );
    assert_eq!(older.tooltip_seconds, TOOLTIP_SECONDS_DEFAULT);
    assert_eq!(older.sidebar_width, SIDEBAR_WIDTH_DEFAULT);
    assert!(!older.sidebar_collapsed);
    // From when tooltips were only on or off.
    assert_eq!(Preferences::parse("tooltips = false\n").tooltip_seconds, 0);
    assert_eq!(
        Preferences::parse("tooltips = true\n").tooltip_seconds,
        TOOLTIP_SECONDS_DEFAULT
    );
}

/// An older panel opened beside a newer one saves its preferences too, and must not erase
/// the newer one's.
#[test]
fn settings_of_a_newer_panel_are_written_back_as_they_were() {
    let newer = "# The control panel's own preferences.\ntheme = red\n\
                 future_sound = chime\nrom =\nrecent_file = a.conf\n\
                 future_list = a = b\nfuture_list = c\n# commented = out\n";
    let read = Preferences::parse(newer);
    assert_eq!(read.theme, ThemeName::Red);
    let kept = [
        ("future_sound", "chime"),
        ("future_list", "a = b"),
        ("future_list", "c"),
    ]
    .map(|(key, value)| (key.to_owned(), value.to_owned()));
    // Known settings, even empty ones, are not taken for a newer panel's; nor is a comment.
    assert_eq!(read.unknown, kept);
    let written = read.format();
    assert!(
        written.contains("future_sound = chime\nfuture_list = a = b\nfuture_list = c\n"),
        "{written}"
    );
    assert_eq!(Preferences::parse(&written), read);
    assert_eq!(read.reset().unknown, kept);
}

/// A newer panel's setting written after a server line is that server's, as its passwords
/// are: written back after the same server, never after another, and never as the first
/// server's when it came before them all.
#[test]
fn settings_of_a_newer_panel_stay_with_the_server_they_follow() {
    let newer = "future_sound = chime\nserver = a:1\nserver_password = one\n\
                 future_color = red\nserver = b:2\nfuture_color = blue\n";
    let mut read = Preferences::parse(newer);
    let pair = |key: &str, value: &str| vec![(key.to_owned(), value.to_owned())];
    assert_eq!(read.unknown, pair("future_sound", "chime"));
    let of_servers: Vec<_> = read.servers.iter().map(|s| s.unknown.clone()).collect();
    assert_eq!(
        of_servers,
        [pair("future_color", "red"), pair("future_color", "blue")]
    );
    let written = read.format();
    assert!(
        written.contains(
            "server = a:1\nserver_password = one\nfuture_color = red\n\
             server = b:2\nfuture_color = blue\n"
        ),
        "{written}"
    );
    assert_eq!(Preferences::parse(&written), read);
    // Joined again, the server keeps what the newer panel keeps with it.
    read.remember_server("b:2", None);
    let remembered: Vec<_> = read.servers.iter().map(|s| s.unknown.clone()).collect();
    assert_eq!(
        remembered,
        [pair("future_color", "blue"), pair("future_color", "red")]
    );
}

#[test]
fn column_widths_are_kept_and_resetting_gives_the_usual_ones_back() {
    let mut preferences = Preferences::default();
    preferences.player_widths.set(PlayerColumn::Player, 210.);
    preferences.log_widths.set(LogColumn::Kind, 60.);
    let text = preferences.format();
    assert!(text.contains("player_columns = player=210\n"), "{text}");
    assert!(text.contains("log_columns = kind=60\n"), "{text}");
    assert_eq!(Preferences::parse(&text), preferences);
    assert_eq!(preferences.reset().player_widths, Widths::default());
}

#[test]
fn sidebar_widths_stay_in_range() {
    assert_eq!(sidebar_width(250.4), 250);
    assert_eq!(sidebar_width(-40.), SIDEBAR_WIDTH_MIN);
    assert_eq!(sidebar_width(5000.), SIDEBAR_WIDTH_MAX);
    assert_eq!(sidebar_width(f32::NAN), SIDEBAR_WIDTH_MIN);
}

#[test]
fn dragging_far_enough_collapses_the_sidebar() {
    assert_eq!(SIDEBAR_SNAP_WIDTH, 108);
    // Past the minimum but short of the snap point, it stays in full at the minimum.
    assert_eq!(dragged_sidebar(150.), Some(SIDEBAR_WIDTH_MIN));
    assert_eq!(dragged_sidebar(108.), Some(SIDEBAR_WIDTH_MIN));
    assert_eq!(dragged_sidebar(107.), None);
    assert_eq!(dragged_sidebar(-20.), None);
    assert_eq!(dragged_sidebar(260.), Some(260));
    assert_eq!(dragged_sidebar(9000.), Some(SIDEBAR_WIDTH_MAX));
}

#[test]
fn a_server_is_kept_by_its_key_wherever_its_address_goes() -> Result<(), SecureError> {
    let key = ServerKey::generate()?.public();
    let other = ServerKey::generate()?.public();
    let kept = |preferences: &Preferences| -> Vec<String> {
        let servers = preferences.servers.iter();
        servers.map(|server| server.address.clone()).collect()
    };
    let mut preferences = Preferences::default();

    // Joined by its address alone: the key it then had is kept with it, and goes with
    // the address the next time the player types it.
    preferences.remember_server("home.example:1", None);
    assert_eq!(preferences.server_with_its_key("home.example:1"), None);
    let with_key = join_code("home.example:1", &key);
    let learned = preferences.learn_server_key("home.example:1", &key);
    assert_eq!(learned.as_deref(), Some(with_key.as_str()));
    assert_eq!(
        preferences.server_with_its_key("home.example:1"),
        Some(with_key.as_str())
    );
    // Joined again with the same key, nothing changes; and an address given with a key
    // of its own is taken as it is.
    assert_eq!(preferences.learn_server_key(&with_key, &key), None);
    assert_eq!(preferences.server_with_its_key(&with_key), None);
    assert_eq!(kept(&preferences), std::slice::from_ref(&with_key));
    // The panel's own server, set up anew and joined: its new key takes the old one's
    // place, and the old one is put back for what follows.
    let anew = join_code("home.example:1", &other);
    let learned = preferences.learn_server_key(&with_key, &other);
    assert_eq!(learned.as_deref(), Some(anew.as_str()));
    assert_eq!(kept(&preferences), std::slice::from_ref(&anew));
    assert_eq!(
        preferences.learn_server_key(&anew, &key).as_deref(),
        Some(with_key.as_str())
    );

    // An invite to the same server at a new address takes its place; another server
    // is another entry, though it is at the first one's old address.
    let moved = join_code("203.0.113.5:1", &key);
    preferences.remember_server(&moved, None);
    assert_eq!(kept(&preferences), std::slice::from_ref(&moved));
    let stranger = join_code("home.example:1", &other);
    preferences.remember_server(&stranger, None);
    assert_eq!(kept(&preferences), [stranger, moved]);

    // And the keys survive the preferences file.
    let read = Preferences::parse(&preferences.format());
    assert_eq!(kept(&read), kept(&preferences));
    Ok(())
}

#[test]
fn recent_servers_keep_their_passwords_only_when_asked() {
    let mut preferences = Preferences::default();
    preferences.remember_server("a:1", Some(passwords("secret", "crown")));
    preferences.remember_server("b:2", None);
    let saved = |preferences: &Preferences| -> Vec<(String, Option<String>, Option<String>)> {
        let servers = preferences.servers.iter().cloned();
        servers
            .map(|server| (server.address, server.password, server.host_password))
            .collect()
    };
    let kept = |password: &str| Some(password.to_owned());
    assert_eq!(
        saved(&preferences),
        [
            ("b:2".to_owned(), None, None),
            ("a:1".to_owned(), kept("secret"), kept("crown"))
        ]
    );
    // Joining again without remembering the passwords forgets both.
    preferences.remember_server("a:1", None);
    assert_eq!(
        saved(&preferences),
        [
            ("a:1".to_owned(), None, None),
            ("b:2".to_owned(), None, None)
        ]
    );
    for n in 0..10 {
        preferences.remember_server(&format!("host{n}:1"), None);
    }
    assert_eq!(preferences.servers.len(), super::RECENT_SERVERS);
    preferences.forget_server("host9:1");
    assert_eq!(
        preferences.servers.first().map(|s| s.address.as_str()),
        Some("host8:1")
    );
}

#[test]
fn passwords_are_forgotten_where_their_server_stands() {
    let mut preferences = Preferences::default();
    let both = Passwords {
        session: "in",
        host: "crown",
    };
    preferences.remember_server("a:1", Some(both));
    preferences.remember_server("b:2", Some(both));
    preferences.forget_passwords("a:1");
    let kept: Vec<(&str, bool)> = preferences
        .servers
        .iter()
        .map(|server| (server.address.as_str(), server.keeps_a_password()))
        .collect();
    assert_eq!(kept, [("b:2", true), ("a:1", false)]);
}

#[test]
fn passwords_past_the_server_limit_stay_with_their_own_server() {
    let lines: Vec<String> = (0..=super::RECENT_SERVERS)
        .map(|n| format!("server = host{n}:1\nserver_password = pass{n}\n"))
        .collect();
    let text = lines.concat();
    let preferences = Preferences::parse(&text);
    assert_eq!(preferences.servers.len(), super::RECENT_SERVERS);
    let n = super::RECENT_SERVERS - 1;
    let last = preferences
        .servers
        .last()
        .map(|server| (server.address.clone(), server.password.clone()));
    assert_eq!(last, Some((format!("host{n}:1"), Some(format!("pass{n}")))));
}

#[test]
fn recent_files_are_newest_first_without_repeats() {
    let mut preferences = Preferences::default();
    for name in ["a", "b", "c", "d", "e", "f", "b"] {
        preferences.remember_file(Path::new(name));
    }
    let names: Vec<PathBuf> = ["b", "f", "e", "d", "c"].map(PathBuf::from).to_vec();
    assert_eq!(preferences.recent_files, names);
    assert_eq!(preferences.recent_files.len(), RECENT_FILES);
    assert_eq!(preferences.settings_to_reopen(), Some(Path::new("b")));
    preferences.reopen_settings = false;
    assert_eq!(preferences.settings_to_reopen(), None);
}

#[test]
fn resetting_keeps_what_the_panel_remembers_for_itself() {
    let mut preferences = Preferences {
        theme: ThemeName::Sepia,
        compact: true,
        message_seconds: 15,
        listen_address: Some("0.0.0.0:41313".to_owned()),
        streamer_mode: true,
        ..Preferences::default()
    };
    preferences.remember_file(Path::new("a.conf"));
    preferences.overview.add(PanelKind::Log);
    let reset = preferences.reset();
    // What streamer mode hides is not shown for a reset of the theme.
    assert!(reset.streamer_mode);
    assert_eq!(reset.theme, ThemeName::Blue);
    assert!(!reset.compact);
    assert_eq!(reset.message_seconds, 6);
    assert_eq!(reset.listen_address, preferences.listen_address);
    assert_eq!(reset.recent_files, preferences.recent_files);
    assert_eq!(reset.overview, preferences.overview);
    // A message with Undo stays six seconds longer.
    assert_eq!(reset.message_duration(true).as_secs(), 12);

    // Undone after a server was joined and streamer mode turned off: the look comes back,
    // and the server and streamer mode stay as they are now.
    let mut now = reset;
    now.remember_server("a:1", None);
    now.streamer_mode = false;
    let undone = now.keeping_own(preferences);
    assert_eq!(undone.theme, ThemeName::Sepia);
    assert!(undone.compact);
    assert!(!undone.streamer_mode);
    assert_eq!(undone.servers, now.servers);
}

#[test]
fn saving_creates_the_folder_and_loading_reads_it_back() -> Result<(), String> {
    let folder = std::env::temp_dir().join(format!("b3313-prefs-{}", std::process::id()));
    let path = folder.join("panel.conf");
    // A missing file is the defaults.
    assert_eq!(Preferences::load(&path), Ok(Preferences::default()));
    let preferences = Preferences {
        zoom: Zoom::default().larger(),
        theme: ThemeName::Comfort,
        ..Preferences::default()
    };
    let saved = preferences.save(&path);
    let loaded = Preferences::load(&path);
    // What is there and cannot be read is not the defaults: here, the folder itself.
    let unreadable = Preferences::load(&folder);
    let _ = std::fs::remove_dir_all(&folder);
    saved?;
    assert_eq!(loaded, Ok(preferences));
    assert!(unreadable.is_err());
    Ok(())
}

#[test]
fn a_file_saved_in_another_encoding_keeps_its_settings() {
    let path = std::env::temp_dir().join(format!("b3313-prefs-ansi-{}", std::process::id()));
    let saved = Preferences {
        theme: ThemeName::Comfort,
        ..Preferences::default()
    };
    // As Notepad's ANSI writes an "é" in a comment: not UTF-8.
    let mut bytes = b"# pr\xE9f\xE9rences\n".to_vec();
    bytes.extend(saved.format().bytes());
    let written = std::fs::write(&path, bytes);
    let loaded = Preferences::load(&path);
    let _ = std::fs::remove_file(&path);
    assert!(written.is_ok());
    assert_eq!(loaded.map(|loaded| loaded.theme), Ok(ThemeName::Comfort));
}
