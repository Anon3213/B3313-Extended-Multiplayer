//! Asks the server owner's router to send the server's port to this machine (`UPnP`, spoken by
//! `upnp`), so players over the internet can join without the owner forwarding a port by
//! hand, and learns the address they join at: the router's public one. The panel and
//! `b3313-server` both ask.
//!
//! Everything here waits on the network, so it runs on a thread of its own.

use crate::address::is_public;
use crate::upnp::{self, Gateway, ONLY_PERMANENT_LEASES};
use std::net::{IpAddr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// How long to wait for a router to answer; one that supports this answers within a second.
const SEARCH: Duration = Duration::from_secs(3);
/// How long the router keeps the port open unless asked again, so one left behind by a program
/// that crashed closes by itself.
const LEASE: Duration = Duration::from_hours(2);
/// How often the thread keeping the port open looks whether it is to close it.
const CLOSING_CHECK: Duration = Duration::from_millis(100);
/// How long a closing program waits for the router to be told; one that answers does so sooner.
const CLOSE_WAIT: Duration = Duration::from_secs(2);
/// What the router lists the port under.
const DESCRIPTION: &str = "B3313 Extended Multiplayer";

/// The server's port, open on the router until this is dropped.
#[derive(Debug)]
pub struct PortMap {
    /// The address players anywhere join at.
    pub public: SocketAddr,
    closing: Arc<AtomicBool>,
    /// Hangs up once the thread keeping the port open has closed it and ended.
    closed: mpsc::Receiver<()>,
}

impl PortMap {
    /// Closes the port and waits for the router to have been told, `CLOSE_WAIT` at most: for
    /// a program about to exit, whose process would otherwise end before the router heard, and
    /// leave the port open for the rest of its lease.
    pub fn close(self) {
        self.closing.store(true, Ordering::Relaxed);
        // An error is the thread hanging up, which is what is waited for, or the wait's end.
        let _ = self.closed.recv_timeout(CLOSE_WAIT);
    }
}

impl Drop for PortMap {
    fn drop(&mut self) {
        // The thread keeping the port open closes it and ends; nothing waits on the router.
        self.closing.store(true, Ordering::Relaxed);
    }
}

/// Asks for the port, for `LEASE` or, from a router that only opens ports for good, for good.
fn add_port(gateway: &Gateway, local: SocketAddrV4) -> Result<(), upnp::Error> {
    let lease = u32::try_from(LEASE.as_secs()).unwrap_or(u32::MAX);
    match gateway.add_port(local.port(), local, lease, DESCRIPTION) {
        Err(upnp::Error::Refused {
            code: ONLY_PERMANENT_LEASES,
            ..
        }) => gateway.add_port(local.port(), local, 0, DESCRIPTION),
        asked => asked,
    }
}

/// Has the router found by `search` open the port, returning it and its public address.
fn ask_router(
    local: SocketAddrV4,
    search: impl FnOnce() -> Result<Gateway, upnp::Error>,
) -> Result<(Gateway, IpAddr), String> {
    let gateway = search().map_err(|_| {
        "Your router did not offer to open the port (UPnP is off or unsupported).".to_owned()
    })?;
    let public = gateway
        .external_ip()
        .map_err(|error| format!("Your router would not say its public address: {error}."))?;
    if !is_public(public) {
        return Err(
            "Your router is itself behind another network, so opening its port would not let \
             players in. Your internet provider may share one address among customers."
                .to_owned(),
        );
    }
    add_port(&gateway, local)
        .map_err(|error| format!("Your router refused to open the port: {error}."))?;
    Ok((gateway, public))
}

/// Keeps the port open, asking again at half the lease, and closes it once `closing` is set.
fn keep_open(gateway: &Gateway, local: SocketAddrV4, closing: &AtomicBool) {
    let mut asked = Instant::now();
    while !closing.load(Ordering::Relaxed) {
        thread::sleep(CLOSING_CHECK);
        if asked.elapsed() >= LEASE / 2 {
            asked = Instant::now();
            // A router that refuses now still holds the port for the lease's other half.
            let _ = add_port(gateway, local);
        }
    }
    // Nobody is left to tell if this fails; the lease then closes the port.
    let _ = gateway.remove_port(local.port());
}

/// Talks to the router for as long as the port is open: sends the first answer to `answer`,
/// then keeps the port until `closing` is set.
fn serve_port(
    local: SocketAddrV4,
    closing: &AtomicBool,
    answer: &mpsc::Sender<Result<IpAddr, String>>,
) {
    match ask_router(local, || upnp::search(*local.ip(), SEARCH)) {
        Ok((gateway, public)) => {
            // The caller may have stopped waiting; the port is then closed straight away.
            if answer.send(Ok(public)).is_err() {
                closing.store(true, Ordering::Relaxed);
            }
            keep_open(&gateway, local, closing);
        }
        Err(reason) => {
            let _ = answer.send(Err(reason));
        }
    }
}

/// Opens the UDP port of `local`, this machine's address on its network, on the router. Waits
/// for the router's answer: a second or so from one that answers at once, and a minute or so
/// at worst from one slow at each step, as each exchange with it may take its whole timeout.
///
/// # Errors
/// Says, in a sentence for the user, why players over the internet cannot be let in this way.
pub fn open(local: SocketAddr) -> Result<PortMap, String> {
    let SocketAddr::V4(local) = local else {
        return Err("A router opens ports only for an IPv4 address.".to_owned());
    };
    let closing = Arc::new(AtomicBool::new(false));
    let keeper = Arc::clone(&closing);
    let (answer, answered) = mpsc::channel();
    let (ending, closed) = mpsc::channel();
    thread::Builder::new()
        .name("b3313-port-map".to_owned())
        .spawn(move || {
            serve_port(local, &keeper, &answer);
            drop(ending);
        })
        .map_err(|error| format!("Could not ask the router: {error}."))?;
    let public = answered
        .recv()
        .map_err(|_| "Asking the router failed.".to_owned())??;
    Ok(PortMap {
        public: SocketAddr::new(public, local.port()),
        closing,
        closed,
    })
}

#[cfg(test)]
mod tests {
    use super::{ask_router, keep_open};
    use crate::address::is_public;
    use crate::upnp::fake_router::{self, Record};
    use std::net::{Ipv4Addr, SocketAddrV4};
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex, PoisonError};

    fn record_of(record: &Mutex<Record>) -> std::sync::MutexGuard<'_, Record> {
        record.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[test]
    fn a_router_that_opens_ports_only_for_good_is_asked_again_for_good_and_closes_it()
    -> std::io::Result<()> {
        let record = Arc::new(Mutex::new(Record {
            only_permanent: true,
            ..Record::default()
        }));
        let searched_at = fake_router::start(Arc::clone(&record))?;
        let local = SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 20), 41313);
        let opened = ask_router(local, || fake_router::find(searched_at));
        let Ok((gateway, public)) = opened else {
            unreachable!("the port was not opened: {opened:?}");
        };
        assert_eq!(public.to_string(), fake_router::PUBLIC);
        assert_eq!(
            record_of(&record).actions,
            [
                "GetExternalIPAddress",
                "AddPortMapping 7200",
                "AddPortMapping 0"
            ]
        );
        assert_eq!(
            record_of(&record).open,
            [(41313, "192.168.1.20:41313".to_owned())]
        );

        keep_open(&gateway, local, &AtomicBool::new(true));
        assert_eq!(record_of(&record).open, []);
        Ok(())
    }

    #[test]
    fn no_router_is_said_in_the_users_words() {
        let local = SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 20), 41313);
        let answer = ask_router(local, || {
            Err(crate::upnp::Error::Io(std::io::ErrorKind::TimedOut.into()))
        });
        assert_eq!(
            answer.err().as_deref(),
            Some("Your router did not offer to open the port (UPnP is off or unsupported).")
        );
    }

    /// Finds this machine's own router and asks its address, changing nothing. Run by hand.
    #[test]
    #[ignore = "needs a router that supports UPnP"]
    fn this_pcs_router_is_found_and_says_its_public_address() {
        let Some(std::net::IpAddr::V4(ip)) = crate::address::local_network_ip() else {
            unreachable!("this PC must be on an IPv4 network to run this test");
        };
        let found = crate::upnp::search(ip, super::SEARCH);
        let Ok(gateway) = found else {
            unreachable!("no router found: {found:?}");
        };
        let public = gateway.external_ip();
        assert!(
            public.as_ref().is_ok_and(|ip| !ip.is_unspecified()),
            "{public:?}"
        );
        println!(
            "found {gateway:?}; its address is public: {}",
            public.is_ok_and(is_public)
        );
    }

    /// Asks this machine's own router, opening a port on it for a moment. Run by hand.
    #[test]
    #[ignore = "changes the router's settings for a moment, and needs one that supports UPnP"]
    fn this_pcs_router_opens_a_port_and_closes_it() {
        let Some(ip) = crate::address::local_network_ip() else {
            unreachable!("this PC must be on a network to run this test");
        };
        match super::open((ip, 41399).into()) {
            Ok(map) => {
                println!("opened: players would join at {}", map.public);
                assert!(is_public(map.public.ip()));
                map.close();
            }
            Err(reason) => unreachable!("not opened: {reason}"),
        }
    }
}
