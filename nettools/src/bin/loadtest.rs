//! Runs simulated bridges against a server and reports bandwidth, loss, round trips and tick cost.
//!
//! Each simulated client runs the bridge's own `Connection` at the bridge's rate, so the numbers
//! are the ones real bridges would cause, minus the game.

use b3313_bridge::client::{Connection, JOIN_TIMEOUT, Playing, resolve};
use b3313_bridge::interpolation::Interpolator;
use b3313_bridge::pacing::{FRAME_INTERVAL, SEND_INTERVAL, Schedule};
use b3313_bridge::session::WORLD_OFFER_INTERVAL;
use b3313_nettools::motion::{LEVEL, MotionMeter, MotionReport, moving_state};
use b3313_nettools::objects::{ObjectPlay, ObjectReport};
use b3313_nettools::options::Options;
use b3313_protocol::metrics::{LinkReport, REPORT_INTERVAL};
use b3313_protocol::objects::MAX_OBJECT_ID;
use b3313_protocol::world::WORLD_VALID_AT;
use b3313_protocol::{Claim, MAX_PLAYERS, PROGRESS_SIZE, Progress, WORLD_INPUTS_SIZE, WorldInputs};
use b3313_server::{Config, Event, Report, StopOnDrop, serve};
use std::error::Error;
use std::fmt;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant};

const USAGE: &str = "Usage: b3313-loadtest [--clients N] [--areas N] [--objects N] [--seconds S] \
[--server ADDRESS:PORT [--game N]]

Without --server, it starts its own server on this PC. Point --server at b3313-netsim to measure \
a bad connection. --areas spreads the clients over that many areas of one level, as players \
exploring apart would be. --objects gives each client that many synced objects to run, which \
move all the time beside it, and has every client measure how often it is told of the others' \
objects; clients times objects must be at most 240. Reports cover the first 10 seconds, so runs \
last at least that long. A --server with a password needs it in B3313_PASSWORD, as the bridge \
does. --game is the number of the version of B3313 the clients say they play (1 to 3), which \
puts them in that version's session of the server; without it they say none.";

/// What one client measured: its link, how evenly it drew the others if it was the observing
/// client, and how often it was told of their objects if they ran any.
struct ClientResult {
    link: LinkReport,
    motion: Option<MotionReport>,
    objects: Option<ObjectReport>,
}

/// The simulated players: how many, over how many areas, each running how many objects.
#[derive(Clone, Copy, Debug)]
struct Crowd {
    clients: u8,
    areas: u8,
    objects: u8,
}

impl fmt::Display for Crowd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} clients in {} areas", self.clients, self.areas)?;
        if self.objects > 0 {
            write!(f, ", each running {} moving objects", self.objects)?;
        }
        Ok(())
    }
}

/// Where one client plays, and what it measures.
#[derive(Debug)]
struct Seat {
    area: u8,
    lane: u8,
    /// The lanes of every client in its area, its own among them.
    neighbours: Vec<u8>,
    /// Whether it draws the others as the bridge does, and measures how evenly they move.
    observe: bool,
    /// How many objects it and every other client run.
    objects: u8,
}

/// The server the clients join, and its session password.
#[derive(Debug)]
struct Target {
    server: SocketAddr,
    password: String,
    /// The version of B3313 the clients say they play, which decides the session a server
    /// puts them in, or 0 for none.
    game: u8,
}

/// Progress of one star, the first after the save's flags word.
fn one_star() -> Progress {
    let mut bytes = [0; PROGRESS_SIZE];
    if let Some(first_stars) = bytes.get_mut(4) {
        *first_stars = 1;
    }
    Progress::from_bytes(bytes)
}

/// A world the server keeps, as a game's is: marked as one, at midnight, its trackers all 0.
fn some_world() -> WorldInputs {
    let mut world = [0; WORLD_INPUTS_SIZE];
    if let Some(valid) = world.get_mut(WORLD_VALID_AT) {
        *valid = 1;
    }
    world
}

/// Runs one simulated bridge until `until`, and returns its first full report.
///
/// It moves at a steady speed in its seat's area and lane, the run having begun at `epoch`, with
/// its objects if it runs any; and if it observes, it draws everyone else as the bridge does.
fn simulate_client(
    target: &Target,
    until: Instant,
    epoch: Instant,
    seat: Seat,
) -> io::Result<ClientResult> {
    let Seat {
        area,
        lane,
        neighbours,
        observe,
        objects,
    } = seat;
    let mut objects =
        (objects > 0).then(|| ObjectPlay::new((LEVEL, area), neighbours, lane, objects, epoch));
    // As a bridge does: asks the server which save its session wants played, and joins saying
    // that its game plays that one. With no game said, it joins the session of the games not
    // known.
    let (server, password) = ((target.server, None), target.password.as_str());
    // Nothing gives a simulated client up but the server's silence.
    let mut go_on = || true;
    // A simulated client takes none of the mods a server may offer.
    let (terms, _) = Connection::ask(server, password, target.game, JOIN_TIMEOUT, &mut go_on)?;
    let playing = Playing {
        game: target.game,
        claim: Claim::of(terms),
    };
    let mut connection =
        Connection::join_unless(server, password, playing, JOIN_TIMEOUT, &mut go_on)?;
    let start = Instant::now();
    let mut interpolator = Interpolator::default();
    let mut motion = MotionMeter::new(start, area);
    let mut first_report = None;
    let mut sends = Schedule::new(start, SEND_INTERVAL);
    let mut frames = Schedule::new(start, FRAME_INTERVAL);
    // As a bridge does, so the session has a world and some progress, which the server then
    // sends on to everyone: a run without them would leave that traffic out.
    let mut world_offers = Schedule::new(start, WORLD_OFFER_INTERVAL);
    let mut has_world = false;
    while Instant::now() < until {
        let now = Instant::now();
        if sends.is_due(now) {
            // From the run's beginning, which every client shares, so that each sees the
            // others' objects where their owners have them.
            let seconds = now.saturating_duration_since(epoch).as_secs_f32();
            connection.send_state(moving_state(area, lane, seconds));
            if let Some(objects) = &mut objects {
                objects.send(&mut connection, seconds, now);
            }
        }
        if !has_world && world_offers.is_due(now) {
            connection.offer_world(&some_world());
        }
        connection.ping_if_due(now);
        if frames.is_due(now) && observe {
            motion.frame(now, &interpolator.sample(now));
        }
        let received = connection.poll(sends.next().min(frames.next()))?;
        for snapshot in &received.snapshots {
            interpolator.receive(snapshot.arrived, snapshot.present, &snapshot.players);
        }
        if let (Some(objects), Some(news)) = (&mut objects, &received.objects) {
            objects.take(news, Instant::now());
        }
        if received.world.is_some() && !has_world {
            has_world = true;
            if observe {
                connection.send_progress(&one_star());
            }
        }
        if let Some(report) = connection.report_if_due(now) {
            first_report.get_or_insert(report);
        }
    }
    connection.leave();
    let link =
        first_report.ok_or_else(|| io::Error::other("the run ended before a full report"))?;
    Ok(ClientResult {
        link,
        motion: observe.then(|| motion.report()),
        objects: objects.map(|objects| objects.report(Instant::now())),
    })
}

/// Runs the crowd's clients, dealt round the first of its areas in turn, each in a lane of its
/// own; client 0 observes.
fn simulate_clients(
    target: &Target,
    crowd: Crowd,
    until: Instant,
) -> io::Result<Vec<ClientResult>> {
    let Crowd {
        clients: count,
        areas,
        objects,
    } = crowd;
    let epoch = Instant::now();
    thread::scope(|scope| {
        let clients: Vec<_> = (0..count)
            .map(|index| {
                let seat = Seat {
                    area: index % areas + 1,
                    lane: index,
                    neighbours: (0..count)
                        .filter(|other| other % areas == index % areas)
                        .collect(),
                    observe: index == 0,
                    objects,
                };
                scope.spawn(move || simulate_client(target, until, epoch, seat))
            })
            .collect();
        clients
            .into_iter()
            .map(|client| {
                client
                    .join()
                    .map_err(|_| io::Error::other("a client thread panicked"))?
            })
            .collect()
    })
}

/// Runs the clients against a server of its own, and returns the server's events too.
fn with_own_server(crowd: Crowd, until: Instant) -> io::Result<(Vec<ClientResult>, Vec<Event>)> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        let serving = scope.spawn(|| {
            let mut events = Vec::new();
            // Its clients say no game, so all are in one session, whose events these are.
            let record = |report: Report| events.push(report.event);
            serve(&socket, Config::default(), &stop, record).map(|()| events)
        });
        let stopping = StopOnDrop(&stop);
        let target = Target {
            server,
            password: String::new(),
            game: 0,
        };
        let clients = simulate_clients(&target, crowd, until);
        drop(stopping);
        let events = serving
            .join()
            .map_err(|_| io::Error::other("the server thread panicked"))??;
        Ok((clients?, events))
    })
}

fn kilobytes(bytes_per_second: f64) -> String {
    format!("{:.1} KB/s", bytes_per_second / 1000.0)
}

fn millis(duration: Duration) -> String {
    format!("{:.1} ms", duration.as_secs_f64() * 1000.0)
}

/// Sums (sent, received) byte rates.
fn total_rates(rates: impl Iterator<Item = (f64, f64)>) -> (f64, f64) {
    rates.fold((0.0, 0.0), |(all_sent, all_received), (sent, received)| {
        (all_sent + sent, all_received + received)
    })
}

fn print_clients(results: &[ClientResult]) {
    println!("Each client, as its bridge saw it:");
    for (index, result) in results.iter().enumerate() {
        println!("  client {index}: {}", result.link);
    }
    for motion in results.iter().filter_map(|result| result.motion.as_ref()) {
        println!("Motion, as client 0 drew the others: {motion}");
    }
    let objects = results
        .iter()
        .filter_map(|result| result.objects.clone())
        .reduce(|mut all, more| {
            all.merge(more);
            all
        });
    if let Some(objects) = objects {
        println!("Objects, as every client was told of the others': {objects}");
    }
    let reports: Vec<LinkReport> = results.iter().map(|result| result.link).collect();
    let (sent, received) = total_rates(reports.iter().map(LinkReport::byte_rates));
    let worst_loss = reports
        .iter()
        .map(|report| report.losses.rate())
        .fold(0.0, f64::max);
    println!(
        "Clients in total: sent {}, received {}; worst loss {:.1}%",
        kilobytes(sent),
        kilobytes(received),
        worst_loss * 100.0
    );
    let means: Vec<Duration> = reports
        .iter()
        .filter_map(|report| report.round_trips.mean())
        .collect();
    let worst = reports
        .iter()
        .map(|report| report.round_trips.max)
        .max()
        .unwrap_or_default();
    if let Some(mean) = u32::try_from(means.len())
        .ok()
        .and_then(|count| means.iter().sum::<Duration>().checked_div(count))
    {
        println!(
            "Round trips: {} on average, {} at worst",
            millis(mean),
            millis(worst)
        );
    }
}

fn print_server(events: &[Event]) {
    let ticks = events.iter().find_map(|event| match event {
        Event::Ticks(report) => Some(*report),
        _ => None,
    });
    // Each player's first report, as each client counts its own first: a longer run brings more
    // reports, which summed would count the same players again.
    let mut seen = std::collections::HashSet::new();
    let (sent, received) = total_rates(events.iter().filter_map(|event| match event {
        Event::Link(player, report) if seen.insert(*player) => Some(report.byte_rates()),
        _ => None,
    }));
    let ticks = ticks.map_or_else(|| "no tick report".to_owned(), |t| t.to_string());
    println!(
        "Server: sent {}, received {}; {ticks}",
        kilobytes(sent),
        kilobytes(received),
    );
}

fn run() -> Result<(), Box<dyn Error>> {
    let names = ["clients", "areas", "objects", "seconds", "server", "game"];
    let options = Options::parse(std::env::args().skip(1), &names)?;
    if !options.positional.is_empty() {
        return Err(USAGE.into());
    }
    let crowd = Crowd {
        clients: options.get("clients", MAX_PLAYERS)?,
        areas: options.get("areas", 1)?,
        objects: options.get("objects", 0)?,
    };
    let Crowd { clients, areas, .. } = crowd;
    let seconds: u64 = options.get("seconds", REPORT_INTERVAL.as_secs() + 1)?;
    if !(1..=MAX_PLAYERS).contains(&clients) {
        return Err(format!("--clients must be from 1 to {MAX_PLAYERS}").into());
    }
    if !(1..=clients).contains(&areas) {
        return Err("--areas must be from 1 to the number of clients".into());
    }
    // Each client's objects are numbered after the last client's, and the game numbers no more.
    if u16::from(clients) * u16::from(crowd.objects) > MAX_OBJECT_ID {
        return Err(format!("--clients times --objects must be at most {MAX_OBJECT_ID}").into());
    }
    if seconds <= REPORT_INTERVAL.as_secs() {
        return Err(format!("--seconds must be over {}", REPORT_INTERVAL.as_secs()).into());
    }
    let until = Instant::now() + Duration::from_secs(seconds);

    if options.has("server") {
        let server: String = options.get("server", String::new())?;
        // As a bridge does: for "localhost" Windows gives the IPv6 address first, where a
        // server listening on IPv4 is not.
        let server = resolve(&server)?;
        let game: u8 = options.get("game", 0)?;
        println!("{crowd} for {seconds} s against {server}");
        let target = Target {
            server,
            password: std::env::var("B3313_PASSWORD").unwrap_or_default(),
            game,
        };
        print_clients(&simulate_clients(&target, crowd, until)?);
    } else {
        println!("{crowd} for {seconds} s against a server on this PC");
        let (reports, events) = with_own_server(crowd, until)?;
        print_clients(&reports);
        print_server(&events);
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
