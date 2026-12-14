use super::{
    DUMP_WARNING, NO_TRACE, Noted, Report, STOPPED_BY, State, What, activity_line, another,
    describe_exception, describe_signal, file_stem, for_sharing, session_stem, stem_time,
    trim_backtrace, unread,
};
use crate::crash;
use crate::dashboard::{Dashboard, Kind};
use crate::preferences::{Passwords, Preferences};
use crate::system::{LocalTime, Memory};
use b3313_protocol::{Message, Name, PlayerId, Role, Rules};
use b3313_server::{Event, Listed, Status, Trouble};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const WHEN: LocalTime = LocalTime {
    year: 2026,
    month: 11,
    day: 9,
    hour: 14,
    minute: 3,
    second: 22,
};

fn panic() -> What {
    What::Panic {
        thread: "main".to_owned(),
        message: "attempt to subtract with overflow".to_owned(),
        location: Some("src\\app.rs:599:5".to_owned()),
    }
}

fn report<'a>(what: &'a What, state: Option<&'a State>, activity: &'a [String]) -> Report<'a> {
    Report {
        what,
        when: WHEN,
        opened_for: Duration::from_secs(761),
        build: "b3313-panel 0.1.0, commit 97f43fe",
        system: Some("10.0.26100"),
        memory: Some(Memory {
            panel: 142 * 1024 * 1024,
            available: 10 * 1024 * 1024 * 1024,
            total: 32 * 1024 * 1024 * 1024,
        }),
        state,
        backtrace: Some("   0: b3313_panel::app::Panel::poll\n"),
        dump: None,
        activity: Some(activity),
        preferences: Some("theme = dark\nserver = 203.0.113.7:41313\nserver_password = hunter2\n"),
    }
}

#[test]
fn a_report_says_what_failed_where_and_what_led_to_it() {
    let state = State {
        page: "Overview",
        server: "running on 0.0.0.0:41313 for 10:02, 3 players".to_owned(),
        play: "not joined".to_owned(),
        link: None,
        settings_file: Some("C:\\Hosting\\server.conf".to_owned()),
        running_settings: Some("max_players = 16\npassword = open sesame\n".to_owned()),
        servers: Vec::new(),
    };
    let activity = ["14:01:02.123  session    Player 2 joined".to_owned()];
    let text = report(&panic(), Some(&state), &activity).text();
    for expected in [
        "thread 'main' at src\\app.rs:599:5",
        "    attempt to subtract with overflow",
        "2026-11-09 14:03:22, 12 min 41 s after the panel opened",
        "commit 97f43fe",
        "the panel used 142 MB; 10.0 GB of 32.0 GB free",
        "Page:      Overview",
        "b3313_panel::app::Panel::poll",
        "Player 2 joined",
        "max_players = 16",
        "theme = dark",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
    assert!(!text.contains("open sesame"), "{text}");
    assert!(!text.contains("hunter2"), "{text}");
    assert!(
        !text.contains("Minidump"),
        "only native crashes have one: {text}"
    );
    // With one, the report warns, beside it and at the end, that it is not redacted.
    let what = panic();
    let mut with_dump = report(&what, Some(&state), &activity);
    with_dump.dump = Some(Ok("crash-2026-11-09-140322.dmp"));
    let text = with_dump.text();
    assert_eq!(text.matches(DUMP_WARNING).count(), 2, "{text}");
}

/// A report the player asked for is read by whoever they send it to, who must not take
/// it for a crash, and still must not be told what a crash's report keeps back.
#[test]
fn a_report_asked_for_says_nothing_crashed_and_gives_the_session() {
    let state = State {
        page: "Play",
        play: "playing as player 2 for 12:41".to_owned(),
        link: Some("round trip 48 ms, 0.3% lost".to_owned()),
        running_settings: Some("password = open sesame\n".to_owned()),
        ..State::default()
    };
    let activity = ["14:01:02.123  play       Joined as player 2".to_owned()];
    let text = report(&What::Asked, Some(&state), &activity).text();
    for expected in [
        "session report",
        "Nothing crashed",
        "Play:      playing as player 2 for 12:41",
        "Link:      round trip 48 ms, 0.3% lost",
        "Joined as player 2",
        "commit 97f43fe",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
    for wrong in ["crash report", "Stack trace", "open sesame", "hunter2"] {
        assert!(!text.contains(wrong), "{wrong:?} in:\n{text}");
    }
    // A crash's report has no line for a link never measured.
    let text = report(&panic(), Some(&State::default()), &[]).text();
    assert!(!text.contains("Link:"), "{text}");
    assert!(text.contains("crash report"), "{text}");
}

#[test]
fn a_report_says_what_it_could_not_gather() {
    let native = What::Native {
        thread: "4812".to_owned(),
        exception: "a stack overflow (0xC00000FD) at 0x00007FF6DEAD0000".to_owned(),
    };
    let mut gathered = report(&native, None, &[]);
    gathered.activity = None;
    gathered.backtrace = None;
    gathered.dump = Some(Err("access is denied"));
    let text = gathered.text();
    let stopped = format!("{STOPPED_BY} stopped the panel on thread '4812'");
    for expected in [
        stopped.as_str(),
        "a stack overflow",
        "could not be written: access is denied",
        "the panel was changing it as it crashed",
        "the panel was adding to it as it crashed",
        NO_TRACE,
        "the server was not running",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
}

#[test]
fn a_later_failure_adds_its_own_section() {
    let text = another(
        &panic(),
        Duration::from_secs(3725),
        Some("   0: frame\n"),
        None,
    );
    assert!(text.contains("Then, 1 h 02 min 05 s after the panel opened"));
    assert!(text.contains("attempt to subtract with overflow"));
    assert!(text.contains("0: frame"));
    assert!(!text.contains("Minidump"), "{text}");
    // A crash only the system caught, after a panic on another thread, says where its
    // minidump is and that it is not redacted, or why it has none, as a first one would.
    let native = What::Native {
        thread: "4812".to_owned(),
        exception: "a stack overflow (0xC00000FD) at 0x00007FF6DEAD0000".to_owned(),
    };
    let opened_for = Duration::from_secs(60);
    let dumped = another(&native, opened_for, None, Some(Ok("crash-2026.dmp")));
    for expected in ["Minidump:  crash-2026.dmp", DUMP_WARNING, NO_TRACE] {
        assert!(
            dumped.contains(expected),
            "missing {expected:?} in:\n{dumped}"
        );
    }
    let failed = another(&native, opened_for, None, Some(Err("the disk is full")));
    assert!(
        failed.contains("could not be written: the disk is full"),
        "{failed}"
    );
}

#[test]
fn panic_traces_keep_only_the_program_s_own_frames() {
    let trace = "   0: std::backtrace::Backtrace::force_capture\n\
                 \x20            at /rustc/library/std/src/backtrace.rs:312\n\
                 \x20  1: b3313_panel::crash::on_panic\n\
                 \x20  2: std::sys::backtrace::__rust_end_short_backtrace<closure>\n\
                 \x20  3: std::panicking::panic_handler\n\
                 \x20  4: core::panicking::panic_fmt\n\
                 \x20  5: b3313_panel::app::Panel::poll\n\
                 \x20            at .\\panel\\src\\app.rs:599\n\
                 \x20  6: b3313_panel::main\n\
                 \x20  7: std::sys::backtrace::__rust_begin_short_backtrace<fn>\n\
                 \x20  8: main\n";
    let trimmed = trim_backtrace(trace);
    assert!(
        trimmed.contains("   5: b3313_panel::app::Panel::poll\n             at .\\panel\\src\\app.rs:599\n   6: b3313_panel::main\n"),
        "{trimmed}"
    );
    for gone in [
        "force_capture",
        "on_panic",
        "panic_fmt",
        "__rust",
        "   8: main",
    ] {
        assert!(!trimmed.contains(gone), "{gone:?} kept in:\n{trimmed}");
    }
    // Without Rust's markers, as in a trace taken for a native crash, nothing is left out.
    let unmarked = "   0: b3313_panel::main\n   1: main\n";
    assert_eq!(trim_backtrace(unmarked), unmarked);
}

#[test]
fn exceptions_name_what_was_touched() {
    assert_eq!(
        describe_exception(0xC000_0005, 0x7FF6_0000_1234, &[1, 0x10]),
        "an access violation (0xC0000005) at 0x00007FF600001234, writing address \
         0x0000000000000010"
    );
    assert_eq!(
        describe_exception(0xC000_00FD, 0x10, &[0, 0x20]),
        "a stack overflow (0xC00000FD) at 0x0000000000000010"
    );
    assert!(describe_exception(0x1234_5678, 0, &[]).starts_with("an exception (0x12345678)"));
    // An access violation without its details still says what it was.
    assert!(describe_exception(0xC000_0005, 0, &[]).ends_with("at 0x0000000000000000"));
}

#[test]
fn a_linux_signal_is_named_with_what_it_touched() {
    assert_eq!(
        describe_signal("SIGSEGV", Some(0x10)),
        "a memory access the panel may not make (SIGSEGV), touching address \
         0x0000000000000010"
    );
    assert!(describe_signal("SIGXCPU", Some(0)).starts_with("a fault (SIGXCPU)"));
    assert!(describe_signal("SIGSEGV", None).ends_with("sent by a program"));
}

#[test]
fn secrets_are_left_out_and_paths_cut_to_file_names() {
    let text = "# password = in a comment stays\npassword = open sesame\npassword =\n\
                server_password=hunter2\nmax_players = 16\n\
                rom = D:\\Games\\Someone\\b3313 multiplayer.z64\nban_file = bans.txt\n\
                recent_file = E:/hosting/server.conf\nlisten_address = 0.0.0.0:41313\n\
                server = myserver.duckdns.org:41313\n";
    assert_eq!(
        for_sharing(text),
        "# password = in a comment stays\npassword = (left out)\npassword =\n\
         server_password = (left out)\nmax_players = 16\n\
         rom = b3313 multiplayer.z64\nban_file = bans.txt\n\
         recent_file = server.conf\nlisten_address = 0.0.0.0:41313\n\
         server = ••••••••:41313\n"
    );
}

/// The files as the server and the panel really write them, so that a setting added to
/// either with a secret, a folder or a name in it fails here until the report hides it.
#[test]
fn the_settings_and_preferences_as_written_share_nothing_private() {
    let settings = b3313_server::Config {
        password: "open sesame".to_owned(),
        host_password: "crown jewels".to_owned(),
        ban_file: Some(PathBuf::from(r"D:\Private\bans.txt")),
        key_file: Some(PathBuf::from(r"D:\Private\server.key")),
        mods_folder: Some(PathBuf::from(r"D:\Private\mods")),
        // Read from a file written for `b3313-server`, which the panel keeps as it found it.
        standalone: b3313_server::config::Standalone {
            invite_address: "weegee-home.duckdns.org:41313".to_owned(),
            log_file: Some(PathBuf::from(r"D:\Private\server.log")),
            ..b3313_server::config::Standalone::default()
        },
        ..b3313_server::Config::default()
    };
    let mut preferences = private_preferences();
    let passwords = Passwords {
        session: "hunter2",
        host: "paper crown",
    };
    preferences.remember_server("myserver.duckdns.org:41313", Some(passwords));
    for written in [settings.format(), preferences.format()] {
        let shared = for_sharing(&written);
        for private in [
            "open sesame",
            "crown jewels",
            "hunter2",
            "paper crown",
            "Private",
            "Weegee",
            "duckdns",
        ] {
            assert!(!shared.contains(private), "{private:?} kept in:\n{shared}");
        }
    }
    // What is safe and useful stays: which files, by name.
    let shared = for_sharing(&preferences.format());
    assert!(
        shared.contains("sm64_rom = Super Mario 64 (USA).z64"),
        "{shared}"
    );
    assert!(shared.contains("b3313_patch = b3313 a2ae.bps"), "{shared}");
    assert!(shared.contains("recomp = B3313 Recompiled.exe"), "{shared}");
    let shared = for_sharing(&settings.format());
    assert!(shared.contains("log_file = server.log"), "{shared}");
    assert!(
        shared.contains("invite_address = ••••••••:41313"),
        "{shared}"
    );
}

/// Preferences with every field given, so that one added fails here until it is: whatever
/// holds a path, a name or a secret is given a private one, and the rest their usual values.
fn private_preferences() -> Preferences {
    let usual = Preferences::default();
    Preferences {
        rom: Some(PathBuf::from(r"D:\Private\multiplayer.z64")),
        sm64_rom: Some(PathBuf::from(r"D:\Private\Super Mario 64 (USA).z64")),
        b3313_patch: Some(PathBuf::from(r"D:\Private\b3313 a2ae.bps")),
        recomp: Some(PathBuf::from(r"D:\Private\recomp\B3313 Recompiled.exe")),
        recent_files: vec![PathBuf::from(r"D:\Private\server.conf")],
        player_name: "Weegee".to_owned(),
        invite_name: Some("weegee-home.example.org".to_owned()),
        listen_address: Some("0.0.0.0:41313".to_owned()),
        seen_crash: Some("crash-2026-11-09-140322".to_owned()),
        servers: Vec::new(),
        zoom: usual.zoom,
        theme: usual.theme,
        mode: usual.mode,
        clock_24h: usual.clock_24h,
        window: usual.window,
        tooltip_seconds: usual.tooltip_seconds,
        sidebar_width: usual.sidebar_width,
        sidebar_collapsed: usual.sidebar_collapsed,
        overview: usual.overview,
        pages: usual.pages,
        alerts: usual.alerts,
        alert_sound: usual.alert_sound,
        alert_kinds: usual.alert_kinds,
        message_seconds: usual.message_seconds,
        confirm_stop: usual.confirm_stop,
        remember_views: usual.remember_views,
        player_sort: usual.player_sort,
        log_sort: usual.log_sort,
        ban_order: usual.ban_order,
        log_kinds: usual.log_kinds,
        player_widths: usual.player_widths,
        log_widths: usual.log_widths,
        rate_unit: usual.rate_unit,
        compact: usual.compact,
        start_page: usual.start_page,
        player_outfit: usual.player_outfit,
        server_mods: usual.server_mods,
        mod_choices: usual.mod_choices,
        chat_key: usual.chat_key,
        chat_seconds: usual.chat_seconds,
        chat_lines: usual.chat_lines,
        chat_on_hover: usual.chat_on_hover,
        chat_size: usual.chat_size,
        minimap: usual.minimap,
        map_key: usual.map_key,
        health: usual.health,
        timer: usual.timer,
        bot_port: usual.bot_port,
        reopen_settings: usual.reopen_settings,
        start_server: usual.start_server,
        streamer_mode: usual.streamer_mode,
        open_port: usual.open_port,
        // A newer panel's settings, which nobody here knows the meaning of.
        unknown: usual.unknown,
    }
}

/// Events, as the server words them, that name a player, say what was said, or name the
/// folders of a file the server could not use.
fn naming_events() -> Vec<Event> {
    let player = |number| PlayerId::new(number).unwrap_or_else(|| unreachable!());
    let (Some(name), Some(said)) = (Name::new("Rosalina"), Message::new("meet at the castle"))
    else {
        unreachable!("the test's name and message are clean");
    };
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, 50000));
    let listed = Listed {
        player: player(3),
        address,
        name: "Rosalina".to_owned(),
        role: Role::Host,
        connected: Duration::from_secs(90),
        link: None,
    };
    let status = Status {
        players: 1,
        max_players: 16,
        running_for: Duration::from_secs(60),
        host: Some((player(3), "Rosalina".to_owned())),
        game: None,
        has_world: false,
        ticks: None,
        traffic: (0.0, 0.0),
        has_password: true,
        banned: 0,
        rules: Rules::ALLOWED,
    };
    vec![
        Event::Named(player(3), name),
        Event::Chat {
            from: Some(player(3)),
            name: "Rosalina".to_owned(),
            text: said,
        },
        Event::CommandFailed("Nobody is called Rosalina".to_owned()),
        Event::Game("Rosalina found Toad.".to_owned()),
        Event::Timer("Rosalina started the timer.".to_owned()),
        Event::Players(vec![listed]),
        Event::Status(Box::new(status)),
        Event::ProgressNotKept(Trouble::NotWritten(
            r"cannot write D:\Rosalina\progress-a2ae.save".to_owned(),
        )),
        Event::StarsNotKept(Trouble::NotOpened(
            r"cannot read D:\Rosalina\stars-a2ae.txt".to_owned(),
        )),
    ]
}

#[test]
fn a_report_keeps_events_without_names_what_was_said_or_folders() {
    for event in naming_events() {
        let noted = Noted::event(&event);
        assert!(!noted.as_str().contains("Rosalina"), "{event:?}: {noted:?}");
        assert!(!noted.as_str().contains("castle"), "{event:?}: {noted:?}");
    }
    // How long a line of chat was stays: a crash in drawing one can turn on that.
    let said = Message::new("meet at the castle").unwrap_or_else(|| unreachable!());
    let chat = Noted::event(&Event::Chat {
        from: None,
        name: "[Server]".to_owned(),
        text: said,
    });
    assert!(chat.as_str().contains("18 characters"), "{chat:?}");
    // What names nobody is kept as the log words it.
    let left = Event::Left(PlayerId::new(3).unwrap_or_else(|| unreachable!()));
    assert_eq!(Noted::event(&left).as_str(), left.to_string());
    // The panel's own words are kept as they are; other text by its length.
    let fixed = Noted::fixed("Crashing on purpose: ").then("panic");
    assert_eq!(fixed.as_str(), "Crashing on purpose: panic");
    assert_eq!(
        Noted::message("Kicked Rosalina").as_str(),
        "A message, 15 characters"
    );
}

/// What the log was told and the panel showed reaches a report through the one way it
/// has, the activity, and a report as written names nobody, as it says.
#[test]
fn what_the_panel_was_told_and_showed_reaches_a_report_without_names() {
    let now = Instant::now();
    let mut dashboard = Dashboard::new(now);
    let events = naming_events();
    for event in &events {
        dashboard.apply(event, now);
    }
    // `list`'s answer, which the panel shows as a message, and messages of its own.
    if let Some(listed) = events
        .iter()
        .find(|event| matches!(event, Event::Players(_)))
    {
        crash::record("message", &Noted::event(listed));
    }
    dashboard.note(
        Kind::Problem,
        r"could not read D:\Rosalina\server.conf".to_owned(),
        now,
    );
    // What a session told the Play page, as it keeps it.
    crash::record("chat", &Noted::chat("Rosalina punched you"));
    let ended = r"could not start D:\Rosalina\B3313LiveRecompiled.exe";
    crash::record(
        "play",
        &Noted::fixed("The session ended: ")
            .then("Game not started")
            .then_length_of(ended),
    );
    crash::record(
        "play",
        &Noted::fixed("In level ")
            .then_number(9)
            .then(", area ")
            .then_number(1),
    );
    let preferences = "theme = red\nserver = rosalina-home.duckdns.org:41313\n";
    let gathered = crash::gather(&What::Asked, None, None, Some(preferences));
    let text = crash::hidden(&gathered, Some(preferences));
    assert!(text.contains("The players were listed: 1"), "{text}");
    assert!(text.contains("Player 3 took a name"), "{text}");
    assert!(text.contains("In level 9, area 1"), "{text}");
    assert!(text.contains("Game not started (51 characters)"), "{text}");
    for private in ["osalina", "castle", "LiveRecompiled"] {
        assert!(!text.contains(private), "{private:?} kept in:\n{text}");
    }
}

/// A crash on another thread while the panel's thread holds its state leaves the servers
/// the preferences keep to hide them by.
#[test]
fn servers_are_hidden_while_the_panel_s_state_is_held() {
    let preferences = "server = rosalina-home.duckdns.org:41313\n";
    let _held = crash::lock(&crash::STATE);
    let text = crash::hidden(
        "could not reach rosalina-home.duckdns.org:41313",
        Some(preferences),
    );
    assert!(!text.contains("rosalina-home"), "{text}");
}

#[test]
fn report_names_sort_by_time_and_give_it_back() {
    let stem = file_stem(WHEN);
    assert_eq!(stem_time(&stem), Some(WHEN));
    assert_eq!(stem_time(&format!("{stem}-2")), Some(WHEN));
    let later = file_stem(LocalTime {
        day: 10,
        hour: 1,
        ..WHEN
    });
    assert!(later > stem);
    assert_eq!(stem_time("crash-notes"), None);
    assert_eq!(stem_time("other-2026-11-09-140322"), None);
    // A report asked for is no crash's, and sorts by its time as they do.
    assert_eq!(stem_time(&session_stem(WHEN)), None);
    assert_eq!(session_stem(WHEN), "session-2026-11-09-140322");
}

#[test]
fn unread_reports_are_those_after_the_last_seen_newest_first() {
    let stems = [
        "crash-2026-11-01-090000",
        "crash-2026-11-09-140322",
        "crash-2026-11-09-140322-2",
        "notes",
    ]
    .map(str::to_owned);
    assert_eq!(
        unread(stems.clone(), Some("crash-2026-11-01-090000")),
        ["crash-2026-11-09-140322-2", "crash-2026-11-09-140322"]
    );
    assert_eq!(unread(stems.clone(), None).len(), 3);
    assert_eq!(
        unread(stems, Some("crash-2026-11-09-140322-2")),
        Vec::<String>::new()
    );
}

#[test]
fn activity_lines_give_the_time_to_the_millisecond() {
    let time = Duration::from_millis(14 * 3_600_000 + 3 * 60_000 + 22_512);
    assert_eq!(
        activity_line(time, "play", "Joined as player 2"),
        "14:03:22.512  play       Joined as player 2"
    );
}
