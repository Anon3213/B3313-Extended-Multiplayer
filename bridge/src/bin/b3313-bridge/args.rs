//! What `b3313-bridge` is asked to do: which command, and the options that say how to play.

use b3313_bridge::bot_games;
use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::PathBuf;

pub const USAGE: &str = "b3313-bridge joins B3313 Extended Multiplayer sessions, as the control \
panel's Play page does.

Usage:
  b3313-bridge setup <Super Mario 64 ROM> <B3313 patch>
      Builds the multiplayer game, into the panel's folder, from your ROM and a B3313 patch.
  b3313-bridge play [<server address or join code>] [options]
      Joins a server with that game, as the panel's Join does: backs up your save, starts
      Parallel Launcher's RetroArch with the panel's changes unless one is running, and joins.
      With no server, the last one the panel joined, with its saved password. On a server
      that keeps the save its players play, the game is started with that save, your own is
      left alone, and the game is closed when you leave: close one already running first.
  b3313-bridge host [<address:port>] [--config <settings file>] [options]
      Hosts a session in this program and joins it as its host. 127.0.0.1:41313 unless given:
      0.0.0.0:41313 lets in other machines. Lines typed after a ! are the server's console
      commands (!list, !status, !kick 3...).
  b3313-bridge <multiplayer ROM> <emulator PID> <server address or join code>
      Joins with an emulator already running the game, as it is: nothing is built, backed up,
      started or read from the panel's settings.
  b3313-bridge mcp [--bot-port <port>] [--hear owner|everyone|<names>]
      Gives a model a game to play: an MCP server over this program's input and output, for
      Claude Code, Claude Desktop or another MCP client to start. It plays the game whose bot
      port is named, else B3313_BOT_PORT, else the panel's, else 33130. The model is told the
      chat of that game's own player alone unless --hear names others, with commas between
      them, or everyone: anyone it hears can ask things of it. BOTS.md has the setup.

Options for play and host, each also an environment variable, and else the panel's setting:
  --rom <file>            the multiplayer game (B3313_ROM); else the panel's, or the one built
  --pid <number>          the emulator running it; else the only RetroArch running, or a new one
  --recomp <program>      start the recompiled game, not RetroArch, unless --pid (B3313_RECOMP)
  --server-mods <take|ask|never>  the Lua mods a server offers, for the recompiled game
                          (B3313_SERVER_MODS); ask takes those chosen in the panel before
  --invite <file>         an invite's text, with the server's address and password
  --name <name>           the name others see (B3313_NAME)
  --color <colors>        your outfit, as /color lists them (B3313_COLOR)
  --chat-key <key|off>    the key that opens the chat in the game (B3313_CHAT_KEY), T unless set
  --chat-seconds <3-120>  how long the game shows a line (B3313_CHAT_SECONDS)
  --chat-lines <1-6>      the rows of chat shown at once (B3313_CHAT_LINES)
  --chat-hover            the mouse resting on the chat shows it (B3313_CHAT_HOVER=on)
  --chat-size large       the chat drawn twice the size (B3313_CHAT_SIZE)
  --no-minimap            start with the minimap hidden (B3313_MINIMAP=off)
  --map-key <key|off>     the key that shows or hides the minimap (B3313_MAP_KEY), M unless set
  --no-health             start with no health after the others' names (B3313_HEALTH=off)
  --no-timer              start with no timer and no stars in the list of players (B3313_TIMER=off)
  --bot-port <port>       let a bot play your game through 127.0.0.1:<port> (B3313_BOT_PORT)
  --bots <1-8>            bot games beside yours, once you have joined, each a player
  --follow                their Marios follow yours until a bot takes over
  --reports               print your link's report every 10 seconds
  --no-panel-settings     read nothing from the panel's settings

The session password is B3313_PASSWORD, or an invite's, never an option, where other programs
could read it; the host password, for the host alone, is B3313_HOST_PASSWORD. B3313_SERVER_KEY
is the server's key, for an address given without one. Lines typed here go to the chat, as do
those typed in the game. Ctrl+C leaves the session in order.";

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Mode {
    Setup {
        vanilla: PathBuf,
        patch: PathBuf,
    },
    Play {
        server: Option<String>,
    },
    Host {
        address: Option<SocketAddr>,
    },
    /// The first form, kept as it was: scripts run it.
    Attach {
        rom: PathBuf,
        pid: u32,
        server: String,
    },
    /// An MCP server for a model, which plays a game through its bot port.
    Mcp,
    Help,
    Version,
}

/// The options given, as typed: each is read as its environment variable is.
#[derive(Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a switch of the command line, set or not, and none depends on another"
)]
pub struct Flags {
    pub rom: Option<PathBuf>,
    pub pid: Option<u32>,
    pub recomp: Option<PathBuf>,
    pub server_mods: Option<String>,
    pub invite: Option<PathBuf>,
    pub name: Option<String>,
    pub color: Option<String>,
    pub chat_key: Option<String>,
    pub chat_seconds: Option<String>,
    pub chat_lines: Option<String>,
    pub chat_hover: bool,
    pub chat_size: Option<String>,
    pub no_minimap: bool,
    pub map_key: Option<String>,
    pub no_health: bool,
    pub no_timer: bool,
    pub bot_port: Option<String>,
    /// Whose chat a model is told, for `mcp`.
    pub hear: Option<String>,
    pub bots: u8,
    pub follow: bool,
    pub reports: bool,
    pub ignore_panel: bool,
    pub config: Option<PathBuf>,
}

/// `arg` as text, or the mistake of one that is not: only a path may be other than Unicode.
fn text(arg: OsString) -> Result<String, String> {
    arg.into_string().map_err(|arg| {
        format!(
            "{} is not text this program can read; only a file's path may be",
            arg.to_string_lossy()
        )
    })
}

/// Reads the command line, as the system gives it: a path is kept as it is, whatever its
/// characters, and anything else must be text.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<(Mode, Flags), String> {
    let mut args = args.into_iter();
    let mut flags = Flags::default();
    let mut words: Vec<OsString> = Vec::new();
    while let Some(arg) = args.next() {
        let Some(typed) = arg.to_str() else {
            // No option's name, so a word: a path, or a mistake said below.
            words.push(arg);
            continue;
        };
        let name = match typed {
            "-h" => "help",
            "-V" => "version",
            typed => {
                let Some(name) = typed.strip_prefix("--") else {
                    words.push(arg);
                    continue;
                };
                name
            }
        };
        let mut path = || {
            args.next()
                .ok_or_else(|| format!("--{name} needs a value; --help lists the options"))
        };
        match name {
            "help" => return Ok((Mode::Help, flags)),
            "version" => return Ok((Mode::Version, flags)),
            "rom" => flags.rom = Some(path()?.into()),
            "recomp" => flags.recomp = Some(path()?.into()),
            "pid" => {
                let pid = text(path()?)?;
                let pid = pid
                    .parse()
                    .map_err(|_| format!("--pid {pid} is no process number"))?;
                flags.pid = Some(pid);
            }
            "invite" => flags.invite = Some(path()?.into()),
            "server-mods" => flags.server_mods = Some(text(path()?)?),
            "name" => flags.name = Some(text(path()?)?),
            "color" => flags.color = Some(text(path()?)?),
            "chat-key" => flags.chat_key = Some(text(path()?)?),
            "chat-seconds" => flags.chat_seconds = Some(text(path()?)?),
            "chat-lines" => flags.chat_lines = Some(text(path()?)?),
            "chat-hover" => flags.chat_hover = true,
            "chat-size" => flags.chat_size = Some(text(path()?)?),
            "no-minimap" => flags.no_minimap = true,
            "no-health" => flags.no_health = true,
            "no-timer" => flags.no_timer = true,
            "map-key" => flags.map_key = Some(text(path()?)?),
            "bot-port" => flags.bot_port = Some(text(path()?)?),
            "hear" => flags.hear = Some(text(path()?)?),
            "bots" => {
                let count = text(path()?)?;
                flags.bots = count
                    .parse()
                    .ok()
                    .filter(|count| (1..=bot_games::MOST).contains(count))
                    .ok_or_else(|| format!("--bots takes 1 to {}, not {count}", bot_games::MOST))?;
            }
            "follow" => flags.follow = true,
            "reports" => flags.reports = true,
            "no-panel-settings" => flags.ignore_panel = true,
            "config" => flags.config = Some(path()?.into()),
            other => return Err(format!("--{other} is no option; --help lists them")),
        }
    }
    Ok((mode_of(&words)?, flags))
}

/// What the words of the command line, those that are no options, ask for.
fn mode_of(words: &[OsString]) -> Result<Mode, String> {
    // Matched as text, the paths taken from `words` as they were given.
    let shown: Vec<String> = words
        .iter()
        .map(|word| word.to_string_lossy().into_owned())
        .collect();
    let path = |at: usize| words.get(at).cloned().map_or_default(PathBuf::from);
    let text_at = |at: usize| text(words.get(at).cloned().unwrap_or_default());
    let shown: Vec<&str> = shown.iter().map(String::as_str).collect();
    let mode = match shown.as_slice() {
        [] | ["help"] => Mode::Help,
        ["version"] => Mode::Version,
        ["mcp"] => Mode::Mcp,
        ["setup", _, _] => Mode::Setup {
            vanilla: path(1),
            patch: path(2),
        },
        ["setup", ..] => return Err("setup takes your Super Mario 64 ROM and a B3313 patch".into()),
        ["play"] => Mode::Play { server: None },
        ["play", _] => Mode::Play {
            server: Some(text_at(1)?),
        },
        ["host"] => Mode::Host { address: None },
        ["host", address] => Mode::Host {
            address: Some(address.parse().map_err(|_| {
                format!("{address} is not an address and port, such as 0.0.0.0:41313")
            })?),
        },
        [_, pid, _] => Mode::Attach {
            rom: path(0),
            pid: pid
                .parse()
                .map_err(|_| format!("{pid} is no emulator's process number\n\n{USAGE}"))?,
            server: text_at(2)?,
        },
        _ => return Err(format!("b3313-bridge cannot read that.\n\n{USAGE}")),
    };
    Ok(mode)
}

#[cfg(test)]
mod tests {
    use super::{Flags, Mode, parse};
    use std::ffi::OsString;
    use std::path::PathBuf;

    fn parsed(args: &[&str]) -> Result<(Mode, Flags), String> {
        parse(args.iter().map(OsString::from))
    }

    /// A path no Unicode text spells, as each system allows one.
    fn not_unicode() -> OsString {
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt as _;
            // A lone surrogate, which Windows' own names may hold.
            OsString::from_wide(&[u16::from(b'g'), 0xD800, u16::from(b'z')])
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::ffi::OsStringExt as _;
            OsString::from_vec(b"g\xFFz".to_vec())
        }
    }

    #[test]
    fn a_path_that_is_not_unicode_is_kept_and_other_values_must_be_text() {
        let odd = not_unicode();
        let with = |before: &[&str], after: &[&str]| {
            let args = before
                .iter()
                .map(OsString::from)
                .chain([odd.clone()])
                .chain(after.iter().map(OsString::from));
            parse(args.collect::<Vec<_>>())
        };
        let flags = with(&["play", "--rom"], &[]).map(|(_, flags)| flags);
        assert_eq!(flags.map(|flags| flags.rom), Ok(Some(PathBuf::from(&odd))));
        let setup = with(&["setup", "sm64.z64"], &[]).map(|(mode, _)| mode);
        assert_eq!(
            setup,
            Ok(Mode::Setup {
                vanilla: "sm64.z64".into(),
                patch: PathBuf::from(&odd),
            })
        );
        let attach = with(&[], &["1234", "here:1"]).map(|(mode, _)| mode);
        assert!(
            matches!(&attach, Ok(Mode::Attach { rom, .. }) if rom.as_os_str() == odd),
            "{attach:?}"
        );
        // A name or a server is no path, and is said to be unreadable, where it would stop the
        // program.
        assert!(with(&["play", "--name"], &[]).is_err());
        assert!(with(&["play"], &[]).is_err());
    }

    #[test]
    fn each_command_is_read_with_its_options() {
        let (mode, flags) = parsed(&["play", "here:1#KEY", "--name", "Luigi", "--bots", "2"])
            .unwrap_or((Mode::Help, Flags::default()));
        assert_eq!(
            mode,
            Mode::Play {
                server: Some("here:1#KEY".to_owned())
            }
        );
        assert_eq!(flags.name.as_deref(), Some("Luigi"));
        assert_eq!(flags.bots, 2);
        let host = parsed(&["--follow", "host", "0.0.0.0:41313"]).map(|(mode, _)| mode);
        assert!(matches!(host, Ok(Mode::Host { address: Some(_) })));
        let attach = parsed(&["game.z64", "1234", "here:1"]).map(|(mode, _)| mode);
        assert!(matches!(attach, Ok(Mode::Attach { pid: 1234, .. })));
        let setup = parsed(&["setup", "sm64.z64", "b3313.bps"]).map(|(mode, _)| mode);
        assert!(matches!(setup, Ok(Mode::Setup { .. })));
        let (mode, flags) = parsed(&["mcp", "--bot-port", "33131", "--hear", "Luigi"])
            .unwrap_or((Mode::Help, Flags::default()));
        assert_eq!(mode, Mode::Mcp);
        assert_eq!(flags.bot_port.as_deref(), Some("33131"));
        assert_eq!(flags.hear.as_deref(), Some("Luigi"));
        assert!(matches!(parsed(&[]), Ok((Mode::Help, _))));
    }

    #[test]
    fn mistakes_explain_themselves() {
        for wrong in [
            &["play", "--bots", "9"][..],
            &["play", "--pid", "many"],
            &["play", "--name"],
            &["play", "--colour", "red"],
            &["setup", "sm64.z64"],
            &["host", "nowhere"],
            &["game.z64", "pid", "here:1"],
        ] {
            assert!(parsed(wrong).is_err(), "{wrong:?}");
        }
    }

    /// The numbers the usage names are those the bridge and the server hold to.
    #[test]
    fn the_usage_names_the_limits_kept() {
        use b3313_bridge::typing::{
            CHAT_LINES_MIN, CHAT_SECONDS_MAX, CHAT_SECONDS_MIN, DEFAULT_CHAT_LINES,
        };
        let listen = b3313_server::config::DEFAULT_LISTEN;
        for named in [
            format!("--chat-seconds <{CHAT_SECONDS_MIN}-{CHAT_SECONDS_MAX}>"),
            format!("--chat-lines <{CHAT_LINES_MIN}-{DEFAULT_CHAT_LINES}>"),
            format!("--bots <1-{}>", super::bot_games::MOST),
            format!("{listen} unless given"),
            format!("0.0.0.0:{} lets in", listen.port()),
            format!("else {}.", b3313_bridge::bots::DEFAULT_PORT),
        ] {
            assert!(super::USAGE.contains(&named), "{named}");
        }
    }
}
