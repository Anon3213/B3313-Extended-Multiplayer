//! Where players reach a server: the address on this machine's network, whether an address is
//! one the internet reaches, and the place an invite gives. The panel and `b3313-server` both
//! decide it so.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};

/// This machine's address on its local network: the one it would reach the internet from.
/// Connecting a UDP socket sends nothing; it only has the system choose a route, and so the
/// local address on it. On a rented server that is often its public address.
#[must_use]
pub fn local_network_ip() -> Option<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    // A documentation address (TEST-NET-1): routed like any other, never answered.
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then_some(ip)
}

/// Who can reach a server listening at an address, and the address to give them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// Listening on 127.0.0.1: only bridges on this machine can join.
    ThisPc(SocketAddr),
    /// Listening on every network, or one in particular: this is the address on it.
    Network(SocketAddr),
    /// Listening on every network, but this machine's address on them is unknown.
    Unknown { port: u16 },
}

/// The address on this machine's network to ask the router to open the server's port for, if
/// `open_port` says to: only a private one, as a public address has no router in front of it to
/// ask. Every program that runs a server asks by this.
#[must_use]
pub fn port_to_open(reach: Reach, open_port: bool) -> Option<SocketAddr> {
    match reach {
        Reach::Network(local) if open_port && !is_public(local.ip()) => Some(local),
        _ => None,
    }
}

#[must_use]
pub fn reach(listening: SocketAddr, local: Option<IpAddr>) -> Reach {
    let ip = listening.ip();
    if ip.is_loopback() {
        Reach::ThisPc(listening)
    } else if ip.is_unspecified() {
        local.map_or(
            Reach::Unknown {
                port: listening.port(),
            },
            |local| Reach::Network(SocketAddr::new(local, listening.port())),
        )
    } else {
        Reach::Network(listening)
    }
}

/// Whether `ip` is an address the internet can reach, not one a home or a provider's network
/// keeps to itself.
#[must_use]
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [first, second, ..] = ip.octets();
            // 100.64.0.0/10 is what providers give customers who share one public address.
            let shared = first == 100 && second & 0xC0 == 64;
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_broadcast()
                || shared)
        }
        IpAddr::V6(ip) => {
            let [first, ..] = ip.segments();
            // fc00::/7, unique local: a network's own, as 192.168.0.0/16 is. fe80::/10, link
            // local: one link's alone.
            let unique_local = first & 0xFE00 == 0xFC00;
            let link_local = first & 0xFFC0 == 0xFE80;
            !(ip.is_loopback() || ip.is_unspecified() || unique_local || link_local)
        }
    }
}

/// Where an invite says the server is: at the name its owner gave for invites, if they gave
/// one, or else at `address`, if that is known. A name follows a home connection's address
/// as it changes (dynamic DNS), so an invite with it goes on working, where one with the
/// address stops when the address does.
///
/// A name is given `port`, where players reach the server, unless it has a port of its own,
/// as the owner of a router that forwards another port would write it.
#[must_use]
pub fn place_to_give(name: &str, port: u16, address: Option<SocketAddr>) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return address.map(|address| address.to_string());
    }
    // An address with its port, of either kind, or a name with one: `[::1]:41313` and
    // `home.example:41313`, where a bare `::1` has colons and no port.
    let has_port = name.parse::<SocketAddr>().is_ok()
        || name
            .rsplit_once(':')
            .is_some_and(|(host, port)| !host.contains(':') && port.parse::<u16>().is_ok());
    Some(if has_port {
        name.to_owned()
    } else if name.parse::<Ipv6Addr>().is_ok() {
        format!("[{name}]:{port}")
    } else {
        format!("{name}:{port}")
    })
}

/// Where an invite says a server is, as `place_to_give` writes it: a server that `reach`
/// says is where it is, whose port the router opened at `opened` if it did. It is at `name`,
/// the owner's name for it, unless the server hears this machine alone, which no name leads
/// to; else at `address`, the one found for it. Players reach the port the router opened, or
/// else the one the server hears.
#[must_use]
pub fn invite_place(
    reach: Reach,
    opened: Option<SocketAddr>,
    name: &str,
    address: Option<SocketAddr>,
) -> Option<String> {
    let port = match (reach, opened) {
        (_, Some(public)) => public.port(),
        (Reach::ThisPc(heard) | Reach::Network(heard), None) => heard.port(),
        (Reach::Unknown { port }, None) => port,
    };
    let name = if matches!(reach, Reach::ThisPc(_)) {
        ""
    } else {
        name
    };
    place_to_give(name, port, address)
}

/// Why `address` cannot be listened on, for the server's owner: the two usual reasons in
/// words that fit a line and say what to do, and any other in the system's.
#[must_use]
pub fn listen_error(address: &str, error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::AddrInUse => format!(
            "Cannot listen on {address}: another program is using that port. Close it, or \
             choose another port."
        ),
        io::ErrorKind::AddrNotAvailable => format!(
            "Cannot listen on {address}: this machine has no such address. Use 0.0.0.0 for \
             every network, or 127.0.0.1 for this machine only."
        ),
        _ => format!("Cannot listen on {address}: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Reach, invite_place, is_public, place_to_give, port_to_open, reach};
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    #[test]
    fn an_invite_names_the_server_unless_only_this_machine_reaches_it() {
        let lan: SocketAddr = (Ipv4Addr::new(192, 168, 1, 5), 41313).into();
        let public: SocketAddr = (Ipv4Addr::new(203, 0, 113, 5), 50000).into();
        let home = "home.example";
        // The router's port goes with the name, and the address found stands without one.
        let opened = invite_place(Reach::Network(lan), Some(public), home, Some(public));
        assert_eq!(opened.as_deref(), Some("home.example:50000"));
        let heard = invite_place(Reach::Network(lan), None, home, Some(lan));
        assert_eq!(heard.as_deref(), Some("home.example:41313"));
        let unnamed = invite_place(Reach::Network(lan), None, "", Some(lan));
        assert_eq!(unnamed.as_deref(), Some("192.168.1.5:41313"));
        let unknown = invite_place(Reach::Unknown { port: 41313 }, None, home, None);
        assert_eq!(unknown.as_deref(), Some("home.example:41313"));
        let nowhere = invite_place(Reach::Unknown { port: 1 }, None, "", None);
        assert_eq!(nowhere, None);
        // No name leads to a server that hears this machine alone.
        let loopback: SocketAddr = (Ipv4Addr::LOCALHOST, 41313).into();
        let alone = invite_place(Reach::ThisPc(loopback), None, home, Some(loopback));
        assert_eq!(alone.as_deref(), Some("127.0.0.1:41313"));
    }

    #[test]
    fn the_router_is_asked_only_for_a_private_address_and_only_if_wanted() {
        let at = |ip: [u8; 4]| SocketAddr::from((ip, 41313));
        let lan = at([192, 168, 1, 20]);
        assert_eq!(port_to_open(Reach::Network(lan), true), Some(lan));
        assert_eq!(port_to_open(Reach::Network(lan), false), None);
        // A public address has no router in front of it to ask.
        let public = at([203, 0, 113, 7]);
        assert_eq!(port_to_open(Reach::Network(public), true), None);
        assert_eq!(port_to_open(Reach::ThisPc(at([127, 0, 0, 1])), true), None);
        assert_eq!(port_to_open(Reach::Unknown { port: 41313 }, true), None);
    }

    #[test]
    fn the_address_to_give_depends_on_where_the_server_listens() {
        let lan = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20));
        let loopback: SocketAddr = (Ipv4Addr::LOCALHOST, 41313).into();
        let every: SocketAddr = (Ipv4Addr::UNSPECIFIED, 41313).into();
        let one: SocketAddr = (Ipv4Addr::new(10, 0, 0, 5), 41313).into();
        assert_eq!(reach(loopback, Some(lan)), Reach::ThisPc(loopback));
        assert_eq!(
            reach(every, Some(lan)),
            Reach::Network(SocketAddr::new(lan, 41313))
        );
        assert_eq!(reach(every, None), Reach::Unknown { port: 41313 });
        assert_eq!(reach(one, Some(lan)), Reach::Network(one));
    }

    #[test]
    fn only_addresses_the_internet_reaches_are_public() {
        let public = ["203.0.113.7", "8.8.8.8", "100.128.0.1", "2001:db8::1"];
        let kept = [
            "192.168.1.1",
            "10.0.0.1",
            "172.16.4.4",
            "100.64.0.1",
            "100.127.255.254",
            "169.254.1.1",
            "127.0.0.1",
            "0.0.0.0",
            "::1",
            "fd12:3456::1",
            "fc00::1",
            "fe80::1",
            "febf::1",
        ];
        let parse = |text: &str| text.parse::<IpAddr>().ok();
        for address in public {
            assert_eq!(parse(address).map(is_public), Some(true), "{address}");
        }
        for address in kept {
            assert_eq!(parse(address).map(is_public), Some(false), "{address}");
        }
    }

    #[test]
    fn an_invite_gives_the_owners_name_for_the_server_where_they_gave_one() {
        let address: SocketAddr = (Ipv4Addr::new(203, 0, 113, 5), 41313).into();
        let given = |name: &str| place_to_give(name, 41313, Some(address));
        // No name: the address, which stops working when it changes.
        assert_eq!(given("").as_deref(), Some("203.0.113.5:41313"));
        assert_eq!(given("   ").as_deref(), Some("203.0.113.5:41313"));
        assert_eq!(place_to_give("", 41313, None), None);
        // A name takes the port players reach the server at, which they would not know.
        let named = Some("home.example.org:41313");
        assert_eq!(given(" home.example.org ").as_deref(), named);
        // A port of the owner's own stands, as for a router that forwards another one.
        assert_eq!(
            given("home.example.org:5000").as_deref(),
            Some("home.example.org:5000")
        );
        // And a name is enough where this machine's own address could not be found.
        assert_eq!(
            place_to_give("home.example.org", 41313, None).as_deref(),
            named
        );
        // An address written out is taken the same way, of either kind.
        assert_eq!(given("198.51.100.7").as_deref(), Some("198.51.100.7:41313"));
        assert_eq!(given("2001:db8::7").as_deref(), Some("[2001:db8::7]:41313"));
        assert_eq!(
            given("[2001:db8::7]:5000").as_deref(),
            Some("[2001:db8::7]:5000")
        );
    }
}
