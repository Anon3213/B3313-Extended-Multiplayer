//! `setup`, `play` and `host`: the player's game readied and joined as the panel's Play page
//! readies and joins it, with the same code (`b3313_bridge::join`), and bot games and a hosted
//! server as its Bots page and Overview run them.

use crate::args::Flags;
use crate::report::Reporter;
use b3313_bridge::bot_games::{self, BotGame};
use b3313_bridge::files;
use b3313_bridge::game_setup::{self, GAMES};
use b3313_bridge::host::{self, Host};
use b3313_bridge::join::{Bridge, Hosting, Notice, Request};
use b3313_bridge::player::{LastServer, PlayerSettings};
use b3313_bridge::process::{EMULATOR, find_processes};
use b3313_bridge::server_mods::Taking;
use b3313_bridge::session::{End, Event};
use b3313_bridge::text::ChatSize;
use b3313_bridge::typing::{
    CHAT_LINES_MIN, CHAT_SECONDS_MAX, CHAT_SECONDS_MIN, DEFAULT_CHAT_LINES, chat_lines,
    chat_seconds, key_or_off,
};
use b3313_protocol::invite::read_invite;
use b3313_protocol::secure::join_code;
use b3313_protocol::{Outfit, PlayerId, Rule, Rules};
use b3313_server::address::{Reach, local_network_ip, place_to_give, port_to_open, reach};
use b3313_server::bans::{BanList, read_ban_file};
use b3313_server::console::with_numbers;
use b3313_server::port_map::{self, PortMap};
use b3313_server::{Command, Config, Kind, Order};
use std::fmt::Write as _;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

/// How often the session's reports are looked at.
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// An option's value: given on the command line, or else in its environment variable. A
/// variable set but empty is as one not set, so the panel's setting stands.
pub fn chosen(flag: Option<&String>, variable: &str) -> Option<String> {
    flag.cloned().or_else(|| {
        std::env::var(variable)
            .ok()
            .filter(|value| !value.trim().is_empty())
    })
}

/// The bot port `mcp` plays a game through: the one named, else the one the player chose in
/// the panel, else the one the panel opens for a player who chose none.
pub fn mcp_port(flags: &Flags) -> Result<u16, String> {
    match chosen(flags.bot_port.as_ref(), "B3313_BOT_PORT") {
        Some(named) => named
            .trim()
            .parse()
            .ok()
            .filter(|&port| port != 0)
            .ok_or_else(|| format!("{named} is no port for a bot")),
        None => Ok(saved_settings(flags)
            .bot_port
            .unwrap_or(b3313_bridge::bots::DEFAULT_PORT)),
    }
}

/// Builds the multiplayer game into the panel's folder, where `play` and the panel find it.
pub fn setup(vanilla: &Path, patch: &Path) -> Result<(), String> {
    let built = game_setup::set_up(vanilla, patch)?;
    println!(
        "Built B3313 {} at {}.\nJoin a session with it: b3313-bridge play <server address or \
         join code>",
        built.game.name(),
        built.rom.display()
    );
    Ok(())
}

const NO_GAME: &str = "There is no game yet: build it with b3313-bridge setup <Super Mario 64 \
                       ROM> <B3313 patch>, or give one with --rom.";

/// The game to play: as given, or the panel's, or the only one built.
fn game_rom(flags: &Flags, saved: &PlayerSettings) -> Result<PathBuf, String> {
    let given = flags
        .rom
        .clone()
        .or_else(|| std::env::var_os("B3313_ROM").map(PathBuf::from));
    if let Some(rom) = given.or_else(|| saved.rom.clone()) {
        return Ok(rom);
    }
    let built: Vec<PathBuf> = GAMES
        .iter()
        .filter_map(game_setup::Game::rom_path)
        .filter(|path| path.exists())
        .collect();
    match built.as_slice() {
        [rom] => Ok(rom.clone()),
        [] => Err(NO_GAME.to_owned()),
        several => {
            let listed: Vec<String> = several.iter().map(|p| p.display().to_string()).collect();
            Err(format!(
                "Several games are built; choose one with --rom: {}",
                listed.join(", ")
            ))
        }
    }
}

/// The emulator to join with: the one given, or the only one of those `running`, or none, for
/// the session to start one. A player who chose the recompiled game (`recomp`) plays that,
/// whatever `RetroArch` runs, as on the panel's Play page; only a `RetroArch` named with `--pid`
/// is joined in its place.
fn emulator(
    flags: &Flags,
    recomp: bool,
    running: impl FnOnce() -> Vec<u32>,
) -> Result<Option<u32>, String> {
    if flags.pid.is_some() || recomp {
        return Ok(flags.pid);
    }
    match running().as_slice() {
        [] => Ok(None),
        [pid] => {
            println!("Joining with the RetroArch already running (process {pid}).");
            Ok(Some(*pid))
        }
        several => {
            let listed: Vec<String> = several.iter().map(u32::to_string).collect();
            Err(format!(
                "Several RetroArch are running (processes {}): choose one with --pid.",
                listed.join(", ")
            ))
        }
    }
}

/// What `chosen` gives, with where it came from, to name in a refusal: `--<option>`, or the
/// environment variable `variable`.
fn chosen_from(flag: Option<&String>, option: &str, variable: &str) -> Option<(String, String)> {
    match flag {
        Some(value) => Some((value.clone(), format!("--{option}"))),
        None => chosen(None, variable).map(|value| (value, variable.to_owned())),
    }
}

/// The key named, with where (`chosen_from`), as `--chat-key` and `--map-key` take one: a
/// letter or digit, or `off` for none; `saved`, the panel's, if none is named. Anything else is
/// refused.
fn key_option(
    named: Option<(String, String)>,
    saved: Option<char>,
) -> Result<Option<char>, String> {
    let Some((named, source)) = named else {
        return Ok(saved);
    };
    key_or_off(&named)
        .ok_or_else(|| format!("{source} takes one letter or digit, or off, not {named}"))
}

/// What to join with: the options, else their environment variables, else the panel's.
pub fn player_request(
    flags: &Flags,
    saved: &PlayerSettings,
    server: String,
) -> Result<Request, String> {
    let outfit = match chosen(flags.color.as_ref(), "B3313_COLOR") {
        Some(named) => Some(
            Outfit::named(&named)
                .ok_or_else(|| format!("{named} names no colors; /color in the chat lists them"))?,
        ),
        None => saved.outfit,
    };
    let chat_seconds = match chosen(flags.chat_seconds.as_ref(), "B3313_CHAT_SECONDS") {
        Some(named) => chat_seconds(&named)
            .ok_or_else(|| format!("--chat-seconds is {CHAT_SECONDS_MIN} to {CHAT_SECONDS_MAX}"))?,
        None => saved.chat_seconds,
    };
    let chat_lines = match chosen(flags.chat_lines.as_ref(), "B3313_CHAT_LINES") {
        Some(named) => chat_lines(&named)
            .ok_or_else(|| format!("--chat-lines is {CHAT_LINES_MIN} to {DEFAULT_CHAT_LINES}"))?,
        None => saved.chat_lines,
    };
    let chat_size = match chosen(flags.chat_size.as_ref(), "B3313_CHAT_SIZE") {
        Some(named) => ChatSize::named(&named).ok_or("--chat-size is normal or large")?,
        None => saved.chat_size,
    };
    let bot_port = match chosen(flags.bot_port.as_ref(), "B3313_BOT_PORT") {
        Some(named) if named.trim().eq_ignore_ascii_case("off") => None,
        Some(named) => Some(
            named
                .trim()
                .parse()
                .ok()
                .filter(|&port| port != 0)
                .ok_or_else(|| format!("{named} is no port for a bot"))?,
        ),
        None => saved.bot_port,
    };
    // A variable that is set says on or off over the panel's setting, either way.
    let variable_is = |variable: &str, wanted: &str| {
        std::env::var(variable)
            .ok()
            .map(|value| value.trim().eq_ignore_ascii_case(wanted))
    };
    let chat_key = key_option(
        chosen_from(flags.chat_key.as_ref(), "chat-key", "B3313_CHAT_KEY"),
        saved.chat_key,
    )?;
    let map_key = key_option(
        chosen_from(flags.map_key.as_ref(), "map-key", "B3313_MAP_KEY"),
        saved.map_key,
    )?;
    let rom = game_rom(flags, saved)?;
    // The ROM is built again from these when it is older than this program, as the panel does.
    let sources = saved.sources.clone();
    let recomp = flags
        .recomp
        .clone()
        .or_else(|| {
            std::env::var_os("B3313_RECOMP")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| saved.recomp.clone());
    let server_mods = match chosen(flags.server_mods.as_ref(), "B3313_SERVER_MODS") {
        Some(named) => {
            Taking::from_word(named.trim()).ok_or("--server-mods is take, ask or never")?
        }
        None => saved.server_mods,
    };
    Ok(Request {
        rom,
        sources,
        pid: emulator(flags, recomp.is_some(), || {
            find_processes(EMULATOR).unwrap_or_default()
        })?,
        recomp,
        server_mods,
        mod_choices: saved.mod_choices.clone(),
        server,
        password: String::new(),
        host_password: String::new(),
        name: chosen(flags.name.as_ref(), "B3313_NAME").unwrap_or_else(|| saved.name.clone()),
        outfit,
        chat_key,
        chat_seconds,
        chat_lines,
        chat_on_hover: flags.chat_hover
            || variable_is("B3313_CHAT_HOVER", "on").unwrap_or(saved.chat_on_hover),
        chat_size,
        minimap: !flags.no_minimap
            && variable_is("B3313_MINIMAP", "off").map_or(saved.minimap, |off| !off),
        map_key,
        health: !flags.no_health
            && variable_is("B3313_HEALTH", "off").map_or(saved.health, |off| !off),
        timer: !flags.no_timer && variable_is("B3313_TIMER", "off").map_or(saved.timer, |off| !off),
        bot_port,
        hosting: None,
        bot_of: None,
    })
}

/// Says what became of the mods the server offers, and answers its offer: with nothing here
/// to choose with, none is taken that was not chosen before.
fn tell_of_mods(notice: Notice, bridge: &Bridge) {
    match notice {
        Notice::ModsOffered(offered) => {
            println!("The server offers mods you have not chosen to take or not:");
            for offer in &offered {
                println!("  {} ({} KB)", offer.listing.id, offer.listing.size / 1024);
            }
            println!("None is taken: --server-mods take takes them all.");
            bridge.choose_mods(Vec::new());
        }
        Notice::ModsFetching { done, of } if done == of => {
            println!("Took the server's mods ({} KB).", of / 1024);
        }
        Notice::ModsTaken(taken) => {
            let ids: Vec<&str> = taken.iter().map(|listing| listing.id.as_str()).collect();
            println!("The game runs the server's mods: {}.", ids.join(", "));
        }
        Notice::ModsNotTaken(why) => println!("{why}"),
        _ => {}
    }
}

fn saved_settings(flags: &Flags) -> PlayerSettings {
    if flags.ignore_panel {
        PlayerSettings::default()
    } else {
        PlayerSettings::load()
    }
}

/// The server to join, `server` with the server's `key` from the environment if it names
/// none, or else the key the panel kept from joining it last (`last`), so that it is that
/// server which is joined; and `last`, if it is that server. The panel's saved passwords are of
/// the server they were saved with, so `last` is matched only once the key is known: a server
/// proven by another key is not given them.
fn known_server<'a>(
    server: String,
    key: Option<&str>,
    last: Option<&'a LastServer>,
) -> (String, Option<&'a LastServer>) {
    let server = match key {
        Some(key) if !server.contains('#') => format!("{server}#{}", key.trim()),
        _ => server,
    };
    let kept = last.filter(|last| last.is(&server));
    match kept {
        Some(last) if !server.contains('#') => (last.address.clone(), kept),
        _ => (server, kept),
    }
}

/// Joins `server`, or the invite's, or the panel's last.
pub fn play(server: Option<String>, flags: &Flags, stop: &AtomicBool) -> Result<(), String> {
    let saved = saved_settings(flags);
    let (server, invited) = match (server, &flags.invite) {
        (Some(_), Some(_)) => return Err("Give a server or --invite, not both.".to_owned()),
        (None, Some(file)) => {
            let text = std::fs::read_to_string(file)
                .map_err(|error| format!("cannot read {}: {error}", file.display()))?;
            let invite = read_invite(&text)
                .ok_or_else(|| format!("{} holds no server address", file.display()))?;
            (invite.address, invite.password)
        }
        (Some(server), None) => (server, None),
        (None, None) => {
            let last = saved.last_server.as_ref().ok_or(
                "Give a server's address or join code, or --invite <file>; with neither, the \
                 server the panel joined last is joined, and it has joined none.",
            )?;
            (last.address.clone(), None)
        }
    };
    let key = chosen(None, "B3313_SERVER_KEY");
    let (server, kept) = known_server(server, key.as_deref(), saved.last_server.as_ref());
    let mut request = player_request(flags, &saved, server)?;
    request.password = chosen(None, "B3313_PASSWORD")
        .or(invited)
        .or_else(|| kept.and_then(|last| last.password.clone()))
        .unwrap_or_default();
    request.host_password = chosen(None, "B3313_HOST_PASSWORD")
        .or_else(|| kept.and_then(|last| last.host_password.clone()))
        .unwrap_or_default();
    run_session(&request, None, flags, stop)
}

/// The server a `host` runs, and the ban list it keeps.
struct Hosted {
    host: Host,
    bans: BanList,
}

/// Hosts a session in this program and joins it as its host.
pub fn host(address: Option<SocketAddr>, flags: &Flags, stop: &AtomicBool) -> Result<(), String> {
    let mut config = match &flags.config {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
            Config::parse(&text).map_err(|error| format!("{}: {error}", path.display()))?
        }
        None => Config::default(),
    };
    let listen = address.unwrap_or(config.standalone.listen);
    if let Some(path) = &config.ban_file {
        config.bans = read_ban_file(path)?;
    }
    let bans = BanList::new(config.ban_file.clone(), config.bans.clone());
    config.key = host::server_key(&config, files::folder().as_deref())?;
    config.progress_folder = host::progress_folder(&config, files::folder().as_deref());
    let password = config.password.clone();
    let standalone = config.standalone.clone();
    let host = Host::start(&listen.to_string(), config)?;
    let heard = host.address();
    let reach = reach(heard, local_network_ip());
    let router = ask_router(reach, standalone.open_port);
    let (found, port) = match (&router, reach) {
        (Some(map), _) => (Some(map.public), map.public.port()),
        (None, Reach::ThisPc(place) | Reach::Network(place)) => (Some(place), place.port()),
        (None, Reach::Unknown { port }) => (None, port),
    };
    // A server that hears this machine alone cannot be reached by a name.
    let name = match reach {
        Reach::ThisPc(_) => "",
        Reach::Network(_) | Reach::Unknown { .. } => &standalone.invite_address,
    };
    let place = place_to_give(name, port, found)
        .unwrap_or_else(|| format!("<this machine's address>:{port}"));
    let code = join_code(&place, &host.key());
    println!(
        "Hosting a session on {heard}. Give players this join code:\n  {code}\nYou join as its \
         host. Lines typed after a ! are the server's console commands, as !list or !status."
    );
    // Joined at this machine's own address, which a server on every network hears too.
    let ip = if heard.ip().is_unspecified() {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
        heard.ip()
    };
    let saved = saved_settings(flags);
    let mut request = player_request(flags, &saved, SocketAddr::new(ip, heard.port()).to_string())?;
    request.password = password;
    request.hosting = Some(Hosting {
        address: heard,
        key: host.key(),
        host_password: host.host_password().to_owned(),
    });
    let ended = run_session(&request, Some(Hosted { host, bans }), flags, stop);
    if let Some(map) = router {
        // Waited for, so the router hears before the program ends.
        map.close();
    }
    ended
}

/// Asks the router to open the server's port, as `b3313-server` and the panel do: only for an
/// address on a private network, which a router stands in front of, and only if `open_port`
/// says to. Says what it answered.
fn ask_router(reach: Reach, open_port: bool) -> Option<PortMap> {
    let local = port_to_open(reach, open_port)?;
    let port = local.port();
    match port_map::open(local) {
        Ok(map) => {
            println!(
                "The router opened UDP port {port}: players anywhere join at {}.",
                map.public
            );
            Some(map)
        }
        Err(why) => {
            println!(
                "{why} For players over the internet, forward UDP port {port} to this machine."
            );
            None
        }
    }
}

/// Each line typed into the console, until it closes.
fn typed_lines() -> Receiver<String> {
    let (lines, typed) = mpsc::channel();
    thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if lines.send(line).is_err() {
                break;
            }
        }
    });
    typed
}

/// Runs the session until it ends, with its bot games and the server it hosts, if it does.
fn run_session(
    request: &Request,
    mut hosted: Option<Hosted>,
    flags: &Flags,
    stop: &AtomicBool,
) -> Result<(), String> {
    let bridge = Bridge::start(request.clone())?;
    let typed = typed_lines();
    let mut reporter = Reporter::new(&request.server, flags.reports);
    let mut bots: Vec<BotGame> = Vec::new();
    // What was last said of each bot game, said again only when it changes.
    let mut bot_lines: Vec<String> = Vec::new();
    let (mut me, mut leaving) = (None::<PlayerId>, false);
    // What the session allows, which it says before it lists the player.
    let mut rules = Rules::ALLOWED;
    // Whether the player is yet to be told that bots are turned off: once is enough.
    let mut refusal_unsaid = true;
    // Whether the bot games were started, or tried: none that failed is tried again at each
    // change to the list of players, which would say it failed each time.
    let mut bots_tried = false;
    loop {
        for notice in bridge.drain() {
            match notice {
                Notice::Event(event) => {
                    if let Event::Joined(player) = event {
                        me = Some(player);
                    }
                    if let Event::Rules(now) = event {
                        rules = now;
                    }
                    let listed = matches!(event, Event::Roster(_));
                    reporter.event(&event);
                    if listed
                        && !bots_tried
                        && flags.bots > 0
                        && let Some(me) = me
                    {
                        if rules.allows(Rule::Bots) {
                            bots_tried = true;
                            bots = start_bots(request, flags, &reporter.name_of(me));
                            bot_lines = vec![String::new(); bots.len()];
                        } else if std::mem::take(&mut refusal_unsaid) {
                            println!("Bots are turned off in this session: no bot game started.");
                        }
                    }
                }
                Notice::SaveNotCopied => println!(
                    "No save of this game was found to copy aside first. The session adds to \
                     your save; copy it yourself if it matters."
                ),
                Notice::GameStarted(pid) => {
                    // In the recompiled game or Parallel Launcher's RetroArch, as was chosen.
                    println!("Started the game (process {pid}).");
                }
                Notice::ServerSave => println!("{}", b3313_bridge::join::SERVER_SAVE),
                Notice::ModsOffered(_)
                | Notice::ModsFetching { .. }
                | Notice::ModsTaken(_)
                | Notice::ModsNotTaken(_) => tell_of_mods(notice, &bridge),
                Notice::Ended {
                    headline,
                    reason,
                    detail,
                } => {
                    println!("{reason}");
                    if let Some(detail) = detail {
                        println!("  ({detail})");
                    }
                    drop(bots);
                    if let Some(Hosted { host, mut bans }) = hosted {
                        for notice in host.stop() {
                            server_notice(notice, Some(&mut bans));
                        }
                    }
                    return if leaving || End::is_expected_headline(headline) {
                        Ok(())
                    } else {
                        Err(headline.to_owned())
                    };
                }
            }
        }
        for (bot, said) in bots.iter_mut().zip(&mut bot_lines) {
            bot.poll();
            let line = bot_line(bot);
            if line != *said {
                println!("{line}");
                *said = line;
            }
        }
        if let Some(hosted) = &mut hosted {
            for notice in hosted.host.drain() {
                server_notice(notice, Some(&mut hosted.bans));
            }
        }
        for line in typed.try_iter() {
            match (&hosted, line.trim().strip_prefix('!')) {
                (Some(hosted), Some(command)) => console(&hosted.host, command, &reporter),
                _ => {
                    if let Some(line) = crate::report::chat_line(&line) {
                        bridge.say(line);
                    }
                }
            }
        }
        if stop.load(Ordering::Relaxed) && !leaving {
            leaving = true;
            bridge.ask_to_leave();
        }
        thread::sleep(LOOK_EVERY);
    }
}

/// What a bot game's line says: where it is, where a bot plays it, and whom it follows.
fn bot_line(bot: &BotGame) -> String {
    let mut line = format!("{}: {}", bot.name, bot.status.describe());
    // Writing to a String cannot fail.
    if let Some(address) = bot.address {
        let _ = write!(line, "; a bot plays it at {address}");
    }
    if let Some(following) = &bot.following {
        let _ = write!(line, "; following {following}");
    }
    line
}

/// Starts the bot games asked for, now that the player is in the session as `me`.
fn start_bots(request: &Request, flags: &Flags, me: &str) -> Vec<BotGame> {
    let follow = flags.follow.then(|| me.to_owned());
    (1..=flags.bots)
        .filter_map(|number| {
            let started = bot_games::port(request.bot_port, number)
                .ok_or_else(|| "no port is left for it".to_owned())
                .and_then(|port| BotGame::start(request, number, port, follow.clone()));
            match started {
                Ok(game) => Some(game),
                Err(why) => {
                    println!("Bot {number} did not start: {why}");
                    None
                }
            }
        })
        .collect()
}

/// Prints what the hosted server reports, but its routine reports and the chat, which the
/// session prints, and keeps its ban file up to date.
fn server_notice(notice: host::Notice, bans: Option<&mut BanList>) {
    match notice {
        host::Notice::Report(report) => {
            let event = &report.event;
            if let Some(bans) = bans
                && let Err(why) = bans.update(event)
            {
                println!("[server] {why}");
            }
            if !event.is_routine() && Kind::of(event) != Kind::Chat {
                for line in report.to_string().lines() {
                    println!("[server] {line}");
                }
            }
        }
        host::Notice::Failed(why) => println!("[server] {why}"),
        host::Notice::Ended => println!("[server] The session was ended; the server has stopped."),
    }
}

/// Carries out a console command typed after a `!`.
fn console(host: &Host, typed: &str, reporter: &Reporter) {
    // The players this program knows are those of its own session, whose game the server
    // knows and it does not: named with no game, the server takes them for the one session
    // that has players, and asks for the game's word if several have.
    let own = reporter.names().map(|(player, name)| (None, player, name));
    let parsed = with_numbers(typed, own).and_then(|line| Order::parse(&line));
    match parsed.as_ref().map(|order| &order.command) {
        Ok(Command::Restart) => {
            println!("[server] Stop and start b3313-bridge host to restart its server.");
        }
        Ok(Command::Invite) => println!("[server] The join code was given as hosting began."),
        Ok(_) => parsed.into_iter().for_each(|order| host.send(order)),
        Err(message) => println!("[server] {message}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{emulator, key_option, known_server};
    use crate::args::Flags;
    use b3313_bridge::player::LastServer;
    use b3313_protocol::secure::{SecureError, ServerKey, join_code};

    #[test]
    fn a_key_option_is_a_key_or_off_and_a_mistake_is_said() {
        let named = |text: &str| Some((text.to_owned(), "--chat-key".to_owned()));
        assert_eq!(key_option(None, Some('t')), Ok(Some('t')));
        assert_eq!(key_option(named("Y"), Some('t')), Ok(Some('y')));
        assert_eq!(key_option(named("off"), Some('m')), Ok(None));
        // A key the game cannot take is refused, not taken for "off" and the chat left
        // without one, naming where it was given.
        for wrong in ["F2", "/", "tab"] {
            let refused = key_option(named(wrong), Some('t'));
            assert!(
                refused
                    .as_ref()
                    .is_err_and(|why| why.contains("--chat-key")),
                "{wrong}: {refused:?}"
            );
        }
        let from_variable = Some(("F2".to_owned(), "B3313_MAP_KEY".to_owned()));
        let refused = key_option(from_variable, Some('m'));
        assert!(
            refused
                .as_ref()
                .is_err_and(|why| why.starts_with("B3313_MAP_KEY takes")),
            "{refused:?}"
        );
        // An option given is named as the option, one unset leaves the variable to say.
        let flag = "F2".to_owned();
        let given = super::chosen_from(Some(&flag), "map-key", "B3313_MAP_KEY");
        assert_eq!(given, Some((flag, "--map-key".to_owned())));
    }

    #[test]
    fn the_recompiled_game_is_played_whatever_retroarch_runs_unless_one_is_named() {
        let unnamed = Flags::default();
        // Without the recompiled game: the one RetroArch running, a new one with none, and
        // with several, the player is asked which.
        assert_eq!(emulator(&unnamed, false, || vec![7]), Ok(Some(7)));
        assert_eq!(emulator(&unnamed, false, Vec::new), Ok(None));
        assert!(emulator(&unnamed, false, || vec![7, 8]).is_err());
        // With it, the session starts it, whatever runs.
        assert_eq!(emulator(&unnamed, true, || vec![7]), Ok(None));
        assert_eq!(emulator(&unnamed, true, || vec![7, 8]), Ok(None));
        // A RetroArch named with --pid is joined, the recompiled game chosen or not.
        let named = Flags {
            pid: Some(8),
            ..Flags::default()
        };
        assert_eq!(emulator(&named, true, || vec![7, 8]), Ok(Some(8)));
        assert_eq!(emulator(&named, false, || vec![7, 8]), Ok(Some(8)));
    }

    #[test]
    fn saved_passwords_go_only_to_the_server_they_were_saved_with() -> Result<(), SecureError> {
        let (kept_key, other_key) = (
            ServerKey::generate()?.public(),
            ServerKey::generate()?.public(),
        );
        let last = LastServer {
            address: join_code("203.0.113.9:41313", &kept_key),
            password: Some("in".to_owned()),
            host_password: Some("crown".to_owned()),
        };
        let place = "203.0.113.9:41313".to_owned();

        // The same address with the key the panel kept: that server, with its passwords.
        let (server, kept) = known_server(place.clone(), None, Some(&last));
        assert_eq!(
            (server.as_str(), kept),
            (last.address.as_str(), Some(&last))
        );
        let same_key = kept_key.to_string();
        let (_, kept) = known_server(place.clone(), Some(&same_key), Some(&last));
        assert_eq!(kept, Some(&last));

        // The same address, and another key from the environment: another server, which is
        // joined as asked and given neither password.
        let another = other_key.to_string();
        let (server, kept) = known_server(place.clone(), Some(&another), Some(&last));
        assert_eq!(server, join_code(&place, &other_key));
        assert_eq!(kept, None);
        Ok(())
    }
}
