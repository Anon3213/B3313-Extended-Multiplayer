//! What a session reports of itself: each thing worth logging, and the line the server's owner
//! reads for it.

use crate::health::{self, Health};
use crate::limits::holder_of;
use crate::movement::{MovementReport, Verdict};
use crate::offered::OfferNews;
use b3313_protocol::metrics::{LinkReport, Timings};
use b3313_protocol::{HitKind, Message, Name, PlayerId, Role, Rule, Rules, game};
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

/// Why the server refused a hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitRejection {
    /// The target is the attacker, or nobody is in that slot.
    NoSuchTarget,
    /// One of the two has sent no state yet, or is away, as at a menu.
    NotPlaying,
    /// The target's game is paused, at a menu or between two areas: no state came from it
    /// lately.
    Paused,
    /// They are in different levels or areas, or too far apart.
    OutOfReach,
    /// The attacker hit this target less than `Config::min_hit_interval` ago.
    TooSoon,
    /// The game being played lets no hit land between these two now, as between a seeker and
    /// a hider while the hiders hide.
    Game,
    /// The session's hits are turned off, and the game being played, if any, does not count
    /// this one. Never logged: with hits off, a punch beside another player is ordinary play.
    TurnedOff,
}

/// The server's ticks over one reporting period.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TickReport {
    /// How long each took to build and send.
    pub took: Timings,
    /// How long after its scheduled time each started.
    pub late: Timings,
    /// Packets dropped by the rate limits.
    pub rate_limited: u64,
}

impl fmt::Display for TickReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let micros = |timings: &Timings| {
            let mean = timings.mean().unwrap_or_default().as_micros();
            format!("{mean} µs on average, {} at most", timings.max.as_micros())
        };
        write!(
            f,
            "{} ticks; each took {} and started {} late; {} packets over the rate limits",
            self.took.count,
            micros(&self.took),
            micros(&self.late),
            self.rate_limited,
        )
    }
}

/// One player as `list` shows them.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub player: PlayerId,
    pub address: SocketAddr,
    /// The name they are listed under, or "Player N" until their bridge has given one.
    pub name: String,
    pub role: Role,
    /// How long they have been in the session.
    pub connected: Duration,
    /// Their link over the last report's ten seconds, once one has passed.
    pub link: Option<Box<LinkReport>>,
}

/// The session as `status` sums it up.
#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    pub players: usize,
    pub max_players: u8,
    /// Since the server started, or was last restarted.
    pub running_for: Duration,
    /// The host, by number and name, if anyone is.
    pub host: Option<(PlayerId, String)>,
    /// The version of B3313 the session plays, as `b3313_protocol::game` numbers them: that of
    /// the players in it, and none while nobody whose game is known is.
    pub game: Option<u8>,
    /// Whether the session's world has been set, by the first player whose game gave it.
    pub has_world: bool,
    /// The latest tick report, once one has come.
    pub ticks: Option<TickReport>,
    /// Bytes per second sent and received, by every player's latest link report.
    pub traffic: (f64, f64),
    pub has_password: bool,
    pub banned: usize,
    /// What the session allows now.
    pub rules: Rules,
}

/// Something worth logging that the session did.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Joined(PlayerId, SocketAddr),
    Left(PlayerId),
    /// Lost to the session but may come back, their seat kept: gone silent, joined again by
    /// another connection, or their bridge said it would be back.
    TimedOut(PlayerId),
    WorldSet(PlayerId),
    /// The world a player's game gave for the session is one no game would take, as from a
    /// broken save or a changed program: the session waits for another player's. Once a player.
    WorldRefused(PlayerId),
    /// A player's link over the last `REPORT_INTERVAL`. Boxed: it is far larger than the others.
    Link(PlayerId, Box<LinkReport>),
    Ticks(TickReport),
    Hit {
        attacker: PlayerId,
        target: PlayerId,
        kind: HitKind,
    },
    HitRejected {
        attacker: PlayerId,
        target: PlayerId,
        reason: HitRejection,
    },
    /// A player was removed: by the server's owner, the host or a moderator.
    Kicked(PlayerId),
    /// A player's IP address was banned, by any of those.
    Banned(PlayerId, IpAddr),
    /// The server's owner banned an IP address by itself; anyone playing from it was kicked.
    AddressBanned(IpAddr),
    Unbanned(IpAddr),
    /// Everyone in the session, as `list` asked.
    Players(Vec<Listed>),
    /// The session summed up, as `status` asked. Boxed: it is far larger than the others.
    Status(Box<Status>),
    /// The IP addresses banned, as `bans` asked, in order.
    Bans(Vec<IpAddr>),
    /// A console command that could not be carried out, and why.
    CommandFailed(String),
    /// A player's movement over the last `REPORT_INTERVAL`.
    Movement(PlayerId, MovementReport),
    /// A player moved unusually; logged at most every two seconds per player.
    Flagged(PlayerId, Verdict),
    /// A player got this much progress, such as stars, which every game now adds to its save.
    ProgressAdded(PlayerId, u32),
    /// A player reported this much new progress while their allowance had nothing left: faster
    /// than play gets it. The session takes it as the allowance comes back, as the bridge
    /// reports it again.
    ProgressRefused(PlayerId, u32),
    /// A player reported collecting coins faster than play allows; those did not count for
    /// everyone. Logged at most every two seconds per player.
    CoinsRefused(PlayerId),
    /// A player has the name they are listed under.
    Named(PlayerId, Name),
    /// A player became the host or a moderator, or an ordinary player again.
    RoleChanged(PlayerId, Role),
    /// Something said in the chat, a command included: by a player, with their name then, or
    /// by the server's owner, as `SERVER_NAME`.
    Chat {
        from: Option<PlayerId>,
        name: String,
        text: Message,
    },
    /// A bridge gave a host password that is not the server's; its player is an ordinary one.
    HostPasswordWrong(PlayerId),
    /// A bridge gave the host password while the second player named was the host; its player
    /// is an ordinary one.
    HostRefused(PlayerId, PlayerId),
    /// Someone at `address` was not let in: their game is the version of B3313 numbered
    /// `game`, and the session plays the one numbered `session`.
    WrongGame {
        address: SocketAddr,
        game: u8,
        session: u8,
    },
    /// The session was ended, by the host in the chat or the server's owner at the console.
    /// Of one game's session, its players were told and it begins afresh with whoever joins
    /// next; of the whole server's, the server stops after this.
    Ended,
    /// The server starts with these mods to offer to players who lack them, read from its
    /// `mods_folder`. Boxed: it is far larger than the others.
    ModsOffered(Box<OfferNews>),
    /// A game's session begins with this much progress, kept from before in its save.
    ProgressKept(u32),
    /// A game's save, though it was to be kept, could not be: or, once more, it could.
    ProgressNotKept(Trouble),
    /// The server's owner emptied a game's shared progress.
    ProgressReset,
    /// Someone at `address` was not let in: the session's save is the server's own, and
    /// their game was not started with it as it now is.
    SaveNotPlayed {
        address: SocketAddr,
    },
    /// A rule of the session was allowed or turned off: by the host in the chat, or by the
    /// server's owner, who is nobody's number. Of the whole server's, it is what every
    /// session begun from now on starts with.
    RulesChanged {
        rule: Rule,
        allowed: bool,
        by: Option<PlayerId>,
    },
    /// What a game being played said to everyone in the chat: that it began, who was found,
    /// and how it ended.
    Game(String),
    /// What the session's timer reads, as the server's owner asked, or what the host or the
    /// server's owner did to it, as the chat told everyone.
    Timer(String),
    /// How the game plays in a session, as the server's owner asked to be told, or what the
    /// host or the server's owner changed of it, as the chat told everyone.
    Settings(String),
    /// A player's bridge said their Mario collected a star where the server did not have them:
    /// in another area, too far from it, or with no Mario running. It did not count, for the
    /// stars the server knows nor for a race. Logged at most every two seconds per player.
    StarRefused(PlayerId),
    /// A game's record of the stars its players found, though it was to be kept, could not be:
    /// or, once more, it could.
    StarsNotKept(Trouble),
}

/// What became of a file a session keeps: its save, or its record of stars.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// It could not be read, for the reason given, and is left as it is: what it was to keep
    /// is kept only until the server stops. Or it could not be written a last time, as its
    /// session ended or the server stopped, and what it was to keep since it was last written
    /// is lost.
    NotOpened(String),
    /// It could not be written, for the reason given, as while another program holds it. It
    /// is tried again at every save; said again at most once a minute while it fails.
    NotWritten(String),
    /// It was written again after it could not be. Told under the failure's own event, which
    /// a program that knows only of failures then shows as one more.
    WrittenAgain,
}

impl Trouble {
    /// Whether this is the end of a trouble, not one.
    #[must_use]
    pub const fn is_over(&self) -> bool {
        matches!(self, Self::WrittenAgain)
    }
}

/// Something a server reports, and which of its sessions it is about.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    /// The game whose session it is of, as `b3313_protocol::game` numbers them, 0 being the
    /// session of the games not known; or none for what is the whole server's, such as a ban
    /// or a command that could not be carried out.
    pub game: Option<u8>,
    pub event: Event,
}

impl Report {
    /// Something of the whole server's.
    #[must_use]
    pub const fn of_server(event: Event) -> Self {
        Self { game: None, event }
    }

    /// Something of the session of `game`.
    #[must_use]
    pub const fn of_game(game: u8, event: Event) -> Self {
        Self {
            game: Some(game),
            event,
        }
    }
}

/// The event's line, after its game's word when it is of one session: `a2ae: Player 3 left`.
/// What takes several lines, as `list`'s table, follows the word on lines of its own.
impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = self.event.to_string();
        match self.game.map(game::word) {
            None => write!(f, "{text}"),
            Some(word) if text.contains('\n') => write!(f, "{word}:\n{text}"),
            Some(word) => write!(f, "{word}: {text}"),
        }
    }
}

/// What the server's owner reads: one line, or one line a player for `Players`.
impl fmt::Display for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Joined(player, from) => write!(f, "Player {} joined from {from}", player.get()),
            Self::Left(player) => write!(f, "Player {} left", player.get()),
            Self::TimedOut(player) => {
                write!(f, "Player {} lost their connection", player.get())
            }
            Self::WorldSet(player) => {
                write!(f, "The session's world comes from player {}", player.get())
            }
            Self::Link(player, report) => write!(f, "Player {}: {report}", player.get()),
            Self::Ticks(report) => write!(f, "Server: {report}"),
            Self::Hit {
                attacker,
                target,
                kind,
            } => write!(
                f,
                "Player {} hit player {} ({kind:?})",
                attacker.get(),
                target.get()
            ),
            Self::HitRejected {
                attacker,
                target,
                reason,
            } => write!(
                f,
                "Rejected a hit by player {} on player {}: {reason:?}",
                attacker.get(),
                target.get()
            ),
            Self::Kicked(player) => write!(f, "Player {} was removed", player.get()),
            Self::Banned(player, ip) => write!(f, "Player {} ({ip}) was banned", player.get()),
            Self::AddressBanned(ip) => write!(f, "{ip} was banned"),
            Self::Unbanned(ip) => write!(f, "{ip} may join again"),
            Self::Players(players) if players.is_empty() => write!(f, "Nobody is playing"),
            Self::Players(players) => write!(f, "{}", player_table(players)),
            Self::Status(status) => write!(f, "{status}"),
            Self::Bans(bans) if bans.is_empty() => write!(f, "Nobody is banned"),
            Self::Bans(bans) => {
                let listed: Vec<String> = bans.iter().map(banned_address).collect();
                write!(f, "Banned: {}", listed.join(", "))
            }
            Self::CommandFailed(message) => write!(f, "{message}"),
            Self::Movement(player, report) => write!(f, "Player {} {report}", player.get()),
            Self::Flagged(player, verdict) => fmt_flag(*player, *verdict, f),
            Self::ProgressAdded(player, count) => write!(
                f,
                "Player {} got {count} new progress (stars, keys, switches or doors); everyone \
                 shares it",
                player.get()
            ),
            Self::WorldRefused(_)
            | Self::CoinsRefused(_)
            | Self::ProgressRefused(..)
            | Self::HostPasswordWrong(_)
            | Self::HostRefused(..)
            | Self::WrongGame { .. }
            | Self::StarRefused(_)
            | Self::SaveNotPlayed { .. } => self.fmt_refusal(f),
            Self::Named(player, name) => {
                write!(f, "Player {} is {}", player.get(), name.as_str())
            }
            Self::RoleChanged(player, Role::Host) => {
                write!(f, "Player {} is the host", player.get())
            }
            Self::RoleChanged(player, Role::Moderator) => {
                write!(f, "Player {} is now a moderator", player.get())
            }
            Self::RoleChanged(player, Role::Player) => {
                write!(f, "Player {} is an ordinary player again", player.get())
            }
            Self::Chat { name, text, .. } => write!(f, "<{name}> {}", text.as_str()),
            Self::Game(line) => write!(f, "Game: {line}"),
            Self::Timer(line) => write!(f, "Timer: {line}"),
            Self::Settings(line) => write!(f, "Settings: {line}"),
            Self::Ended => write!(f, "The session was ended"),
            Self::ModsOffered(news) => write!(f, "{news}"),
            Self::ProgressKept(_)
            | Self::ProgressNotKept(_)
            | Self::ProgressReset
            | Self::StarsNotKept(_)
            | Self::RulesChanged { .. } => self.fmt_kept(f),
        }
    }
}

impl Event {
    /// Whether this is one of the reports made every few seconds, of links, movement and the
    /// server's ticks, which a log leaves out unless asked for them.
    #[must_use]
    pub const fn is_routine(&self) -> bool {
        matches!(self, Self::Link(..) | Self::Movement(..) | Self::Ticks(_))
    }

    /// Writes the line for what a session keeps beyond its players, its progress and its
    /// rules; a part of `Display`, which is long enough without these.
    fn fmt_kept(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ProgressKept(count) => write!(
                f,
                "The session begins with {count} progress kept from before (stars, keys, \
                 switches or doors), which whoever joins is given; `reset` empties it"
            ),
            Self::ProgressNotKept(Trouble::NotOpened(why)) => write!(
                f,
                "The session's progress is kept only until the server stops: {why}"
            ),
            Self::ProgressNotKept(Trouble::NotWritten(why)) => write!(
                f,
                "The session's progress could not be saved, and is tried again every few \
                 seconds: {why}"
            ),
            Self::ProgressNotKept(Trouble::WrittenAgain) => {
                write!(f, "The session's progress is saved again")
            }
            Self::ProgressReset => write!(
                f,
                "The session's shared progress was emptied; nothing was taken from any \
                 player's own save"
            ),
            Self::StarsNotKept(Trouble::NotOpened(why)) => write!(
                f,
                "The stars the session's players find, which a race may be for, are kept only \
                 until the server stops: {why}"
            ),
            Self::StarsNotKept(Trouble::NotWritten(why)) => write!(
                f,
                "The stars the session's players find could not be saved, and are tried again \
                 every few seconds: {why}"
            ),
            Self::StarsNotKept(Trouble::WrittenAgain) => {
                write!(f, "The stars the session's players find are saved again")
            }
            Self::RulesChanged { rule, allowed, by } => {
                let who = by.map_or_else(
                    || "The server's owner".to_owned(),
                    |player| format!("Player {}", player.get()),
                );
                let what = if *allowed { "allowed" } else { "turned off" };
                write!(f, "{who} {what} {}", rule.word())
            }
            _ => Ok(()),
        }
    }

    /// Writes the line for something a player asked or reported that the session refused; a
    /// part of `Display`, which is long enough without these.
    fn fmt_refusal(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CoinsRefused(player) => write!(
                f,
                "FLAG: player {} collected coins faster than play allows; those did not count. \
                 `ban {}` removes them",
                player.get(),
                player.get()
            ),
            Self::ProgressRefused(player, count) => write!(
                f,
                "FLAG: player {} reported {count} new progress faster than play allows; it is \
                 taken only as their allowance comes back. `ban {}` removes them",
                player.get(),
                player.get()
            ),
            Self::StarRefused(player) => write!(
                f,
                "FLAG: player {} reported collecting a star where the server did not have \
                 them; it did not count. `ban {}` removes them",
                player.get(),
                player.get()
            ),
            Self::HostPasswordWrong(player) => write!(
                f,
                "FLAG: player {} gave a wrong host password, and is an ordinary player",
                player.get()
            ),
            Self::HostRefused(player, host) => write!(
                f,
                "FLAG: player {} gave the host password while player {} is the host, and is an \
                 ordinary player; `host {}` makes them the host",
                player.get(),
                host.get(),
                player.get()
            ),
            // No flag: a save gone wrong can do it.
            Self::WorldRefused(player) => write!(
                f,
                "Player {}'s game gave a world for the session that no game can use, so the \
                 session waits for another player's",
                player.get()
            ),
            // No flag: nothing is wrong but the game they chose.
            Self::WrongGame {
                address,
                game,
                session,
            } => write!(
                f,
                "A player at {address} was not let in: their game is {}, and the session is \
                 playing {}",
                game::describe(*game),
                game::describe(*session)
            ),
            // No flag either: nothing is wrong but the save their game was started with.
            Self::SaveNotPlayed { address } => write!(
                f,
                "A player at {address} was not let in: their game was not started with this \
                 server's save as it now is, as after the save was emptied; joining again \
                 starts it with it"
            ),
            _ => Ok(()),
        }
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let room = health::capacity(self.players, usize::from(self.max_players));
        let players = judged(format!("{} of {}", self.players, self.max_players), room);
        write!(
            f,
            "Running for {}, with {players} players",
            span(self.running_for)
        )?;
        match &self.host {
            Some((player, name)) => write!(f, "; the host is {name} (player {})", player.get())?,
            None => write!(f, "; nobody is the host")?,
        }
        if let Some(number) = self.game {
            write!(f, "\nPlaying {}", game::describe(number))?;
            if !self.has_world {
                write!(f, ", its world not yet given by a player's game")?;
            }
        }
        if let Some(ticks) = self.ticks
            && let Some(mean) = ticks.took.mean()
        {
            let took = format!(
                "{:.1} ms on average, {:.1} at most",
                millis(mean),
                millis(ticks.took.max)
            );
            let dropped = format!("{} packets over the rate limits", ticks.rate_limited);
            write!(
                f,
                "\nTicks take {}; {}",
                judged(took, health::tick_time(mean)),
                judged(dropped, health::rate_limited(ticks.rate_limited))
            )?;
        }
        let (sent, received) = self.traffic;
        write!(
            f,
            "\nTraffic: {} out, {} in",
            byte_rate(sent),
            byte_rate(received)
        )?;
        let password = if self.has_password {
            "A password is needed to join"
        } else {
            "No password: anyone who has the address can join"
        };
        let banned = match self.banned {
            1 => "1 IP address is banned".to_owned(),
            count => format!("{count} IP addresses are banned"),
        };
        write!(f, "\n{password}; {banned}")?;
        write!(f, "\n{}", crate::rules::listing(self.rules))
    }
}

/// A span of time as a person reads it: `45s`, `3m 05s`, `2h 03m`, `4d 06h`.
#[must_use]
pub fn span(time: Duration) -> String {
    let seconds = time.as_secs();
    let (minutes, hours, days) = (seconds / 60, seconds / 3600, seconds / 86_400);
    if days > 0 {
        format!("{days}d {:02}h", hours % 24)
    } else if hours > 0 {
        format!("{hours}h {:02}m", minutes % 60)
    } else if minutes > 0 {
        format!("{minutes}m {:02}s", seconds % 60)
    } else {
        format!("{seconds}s")
    }
}

/// Writes the line for `player`'s movement flagged as `verdict`.
fn fmt_flag(player: PlayerId, verdict: Verdict, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let player = player.get();
    match verdict {
        Verdict::Unusual { speed } => write!(
            f,
            "FLAG: player {player} moved at {speed:.0} units/s; `ban {player}` removes them"
        ),
        Verdict::Refused { distance } if distance.is_finite() => write!(
            f,
            "FLAG: player {player} jumped {distance:.0} units, over their allowance, and was \
             held back"
        ),
        Verdict::Refused { .. } => write!(
            f,
            "FLAG: player {player} was said to be where no game could be, and was held back"
        ),
        Verdict::TooManyPlaces => write!(
            f,
            "FLAG: player {player} came to more new places in a few seconds than anyone passes \
             through, over their allowance of jumps, and was held back"
        ),
        // The session flags only unusual movement; this is here for completeness.
        Verdict::Normal => write!(f, "Player {player} moved normally"),
    }
}

/// A banned address as `bans` lists it: an IPv6 one with the network of 64 bits its ban keeps
/// out (`holder_of`), so the server's owner knows that `unban` of any address in it lifts it.
fn banned_address(ip: &IpAddr) -> String {
    match holder_of(*ip) {
        IpAddr::V6(network) => format!("{ip} (all of {network}/64)"),
        IpAddr::V4(_) => ip.to_string(),
    }
}

fn millis(time: Duration) -> f64 {
    time.as_secs_f64() * 1000.0
}

/// Bytes per second, as `850 B/s` or `12.4 kB/s`.
fn byte_rate(rate: f64) -> String {
    if rate < 1000.0 {
        format!("{rate:.0} B/s")
    } else {
        format!("{:.1} kB/s", rate / 1000.0)
    }
}

/// A measure with its state beside it when it deserves attention, as `6.2% (problem)`, so a
/// console without color still points at it.
fn judged(text: String, health: Health) -> String {
    match health {
        Health::Good => text,
        Health::Fair | Health::Poor => format!("{text} ({})", health.word().to_lowercase()),
    }
}

/// `list`'s answer: a heading, then a row a player, in columns.
fn player_table(players: &[Listed]) -> String {
    let heading = [
        "Player",
        "Name",
        "Role",
        "Address",
        "Connected",
        "Loss",
        "Longest gap",
        "Out / in",
    ]
    .map(str::to_owned);
    let rows = players.iter().map(|listed| {
        let link = listed.link.as_deref();
        let unmeasured = || "-".to_owned();
        let loss = link.map_or_else(unmeasured, |link| {
            let rate = link.losses.rate();
            judged(format!("{:.1}%", rate * 100.0), health::packet_loss(rate))
        });
        let gap = link
            .filter(|link| link.gaps.count > 0)
            .map_or_else(unmeasured, |link| {
                let longest = link.gaps.max;
                judged(
                    format!("{} ms", longest.as_millis()),
                    health::update_gap(longest),
                )
            });
        let traffic = link.map_or_else(unmeasured, |link| {
            let (sent, received) = link.byte_rates();
            format!("{} / {}", byte_rate(sent), byte_rate(received))
        });
        let role = listed.role.word();
        [
            listed.player.get().to_string(),
            listed.name.clone(),
            role.to_owned(),
            listed.address.to_string(),
            span(listed.connected),
            loss,
            gap,
            traffic,
        ]
    });
    columns(&std::iter::once(heading).chain(rows).collect::<Vec<_>>())
}

/// Rows of cells as text in columns, each as wide as its widest cell and two spaces apart.
fn columns<const N: usize>(rows: &[[String; N]]) -> String {
    let mut widths = [0; N];
    for row in rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let lines: Vec<String> = rows
        .iter()
        .map(|row| {
            let cells: Vec<String> = row
                .iter()
                .zip(widths)
                .map(|(cell, width)| format!("{cell:<width$}"))
                .collect();
            cells.join("  ").trim_end().to_owned()
        })
        .collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::{Event, Listed, Status, TickReport, span};
    use b3313_protocol::{PlayerId, Role};
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
    use std::time::Duration;

    #[test]
    fn spans_of_time_read_as_a_person_says_them() {
        assert_eq!(span(Duration::from_secs(45)), "45s");
        assert_eq!(span(Duration::from_secs(185)), "3m 05s");
        let three_minutes = Duration::from_mins(3);
        assert_eq!(span(Duration::from_hours(2) + three_minutes), "2h 03m");
        let six_hours = Duration::from_hours(6);
        assert_eq!(span(Duration::from_hours(4 * 24) + six_hours), "4d 06h");
    }

    #[test]
    fn the_list_is_a_table_with_a_heading() {
        let listed = |number: u8, name: &str, role| Listed {
            player: PlayerId::new(number).unwrap_or_else(|| unreachable!()),
            address: SocketAddr::from((Ipv4Addr::new(203, 0, 113, number), 50000)),
            name: name.to_owned(),
            role,
            connected: Duration::from_secs(90),
            link: None,
        };
        let text = Event::Players(vec![
            listed(1, "Luigi", Role::Host),
            listed(12, "Player 12", Role::Player),
        ])
        .to_string();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        let heading = lines.first().copied().unwrap_or_default();
        assert!(heading.starts_with("Player  Name"), "{heading}");
        // Every row's name starts where the heading's does.
        let column = |line: &str, word: &str| line.find(word);
        let name_at = lines.first().and_then(|line| column(line, "Name"));
        assert_eq!(lines.get(1).and_then(|line| column(line, "Luigi")), name_at);
        let twelve_at = lines.get(2).and_then(|line| column(line, "Player 12"));
        assert_eq!(twelve_at, name_at);
        assert!(text.contains("host") && text.contains("1m 30s"));
    }

    /// A refused state no distance measures is flagged with no made-up distance.
    #[test]
    fn a_refusal_with_no_distance_says_none() {
        use crate::movement::Verdict;
        let player = PlayerId::new(3).unwrap_or_else(|| unreachable!());
        let jumped = Event::Flagged(player, Verdict::Refused { distance: 4000.0 }).to_string();
        assert!(jumped.contains("jumped 4000 units"), "{jumped}");
        for verdict in [
            Verdict::TooManyPlaces,
            Verdict::Refused {
                distance: f32::INFINITY,
            },
        ] {
            let flag = Event::Flagged(player, verdict).to_string();
            assert!(
                flag.starts_with("FLAG: player 3") && !flag.contains("inf"),
                "{flag}"
            );
        }
    }

    #[test]
    fn the_bans_listed_say_an_ipv6_ban_is_of_its_network() {
        let ipv4 = IpAddr::from(Ipv4Addr::new(203, 0, 113, 9));
        let ipv6 = IpAddr::from(Ipv6Addr::new(0x2001, 0xdb8, 0, 7, 0, 0, 0, 5));
        let text = Event::Bans(vec![ipv4, ipv6]).to_string();
        assert_eq!(
            text,
            "Banned: 203.0.113.9, 2001:db8:0:7::5 (all of 2001:db8:0:7::/64)"
        );
    }

    #[test]
    fn the_status_names_what_deserves_attention() {
        let mut status = Status {
            players: 16,
            max_players: 16,
            running_for: Duration::from_secs(3600),
            host: None,
            game: None,
            has_world: false,
            ticks: Some(TickReport::default()),
            traffic: (1500.0, 800.0),
            has_password: false,
            banned: 1,
            rules: b3313_protocol::Rules::ALLOWED.with(b3313_protocol::Rule::Warps, false),
        };
        let text = status.to_string();
        assert!(text.contains("16 of 16 (watch) players"), "{text}");
        assert!(
            text.contains("Allowed: bots, hits, mods and modwrites. Turned off: warps."),
            "{text}"
        );
        assert!(text.contains("1.5 kB/s out, 800 B/s in"), "{text}");
        assert!(text.contains("anyone who has the address") && text.contains("1 IP address is"));
        status.players = 3;
        assert!(status.to_string().contains("3 of 16 players"));
    }
}
