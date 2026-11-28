//! Where players reach the server: the address it is found at, the router's port, and the join
//! code that tells players' programs where it is and which key it has, as the panel's Invite
//! players panel does.

use b3313_protocol::secure::{PublicKey, join_code};
use b3313_server::address::{self, Reach, is_public, place_to_give};
#[cfg(feature = "upnp")]
use b3313_server::port_map::PortMap;
use std::net::SocketAddr;

/// What the router said of the server's port.
pub enum Router {
    /// Not asked: the server listens on this machine alone or on a public address, or
    /// `open_port` is no.
    NotAsked,
    Asking,
    #[cfg(feature = "upnp")]
    Open(PortMap),
    Refused(String),
}

pub struct Reaching {
    pub listening: SocketAddr,
    reach: Reach,
    key: PublicKey,
    invite_address: String,
    pub router: Router,
}

impl Reaching {
    pub fn new(listening: SocketAddr, key: PublicKey, invite_address: &str) -> Self {
        Self {
            listening,
            reach: address::reach(listening, address::local_network_ip()),
            key,
            invite_address: invite_address.to_owned(),
            router: Router::NotAsked,
        }
    }

    pub const fn key(&self) -> PublicKey {
        self.key
    }

    /// Takes what a restart may change: the key, and the name invites give.
    pub fn update(&mut self, key: PublicKey, invite_address: &str) {
        self.key = key;
        invite_address.clone_into(&mut self.invite_address);
    }

    /// The address on this machine's network to ask the router to open, if it is to be asked:
    /// only a private one, as a public address has no router in front of it to ask.
    pub fn to_open(&self, open_port: bool) -> Option<SocketAddr> {
        match (self.reach, &self.router) {
            (Reach::Network(local), Router::NotAsked) if open_port && !is_public(local.ip()) => {
                Some(local)
            }
            _ => None,
        }
    }

    /// Where an invite says the server is, if anywhere is known: at the name for invites, or
    /// the router's public address, or the address found on this machine's network.
    fn place(&self) -> Option<String> {
        let (found, port) = match (&self.router, self.reach) {
            #[cfg(feature = "upnp")]
            (Router::Open(map), _) => (Some(map.public), map.public.port()),
            (_, Reach::ThisPc(heard) | Reach::Network(heard)) => (Some(heard), heard.port()),
            (_, Reach::Unknown { port }) => (None, port),
        };
        // A server that hears this machine alone cannot be reached by a name.
        let name = match self.reach {
            Reach::ThisPc(_) => "",
            Reach::Network(_) | Reach::Unknown { .. } => &self.invite_address,
        };
        place_to_give(name, port, found)
    }

    pub fn join_code(&self) -> Option<String> {
        self.place().map(|place| join_code(&place, &self.key))
    }

    /// What the server's owner is told of who can join, and the join code to give them.
    pub fn describe(&self) -> String {
        let port = self.listening.port();
        let who = match (self.reach, &self.router) {
            (Reach::ThisPc(_), _) => format!(
                "Only games on this machine can join. To let others in, listen on \
                 0.0.0.0:{port}."
            ),
            #[cfg(feature = "upnp")]
            (_, Router::Open(map)) => format!(
                "The router opened UDP port {port}: players anywhere join at {}.",
                map.public
            ),
            (Reach::Network(heard), _) if is_public(heard.ip()) => format!(
                "Players anywhere can join at {heard}, unless a firewall blocks UDP port {port}."
            ),
            (Reach::Network(heard), Router::Asking) => format!(
                "Players on this network can join at {heard}. Asking the router to open UDP \
                 port {port} for players over the internet..."
            ),
            (Reach::Network(heard), Router::Refused(why)) => format!(
                "Players on this network can join at {heard}. {why} For players over the \
                 internet, forward UDP port {port} to this machine."
            ),
            (Reach::Network(heard), _) => format!(
                "Players on this network can join at {heard}. For players over the internet, \
                 forward UDP port {port} to this machine."
            ),
            (Reach::Unknown { .. }, _) => {
                "This machine's address on its network could not be found.".to_owned()
            }
        };
        let named = match self.reach {
            Reach::Network(_) | Reach::Unknown { .. } if !self.invite_address.is_empty() => {
                format!(
                    "\nThe join code gives invite_address, {}.",
                    self.invite_address
                )
            }
            _ => String::new(),
        };
        let code = match self.join_code() {
            Some(code) => format!(
                "Give players this join code; with it their programs also check that they \
                 reached this server and no other:\n  {code}"
            ),
            None => format!(
                "Set invite_address to where players reach this server, and its join code \
                 will name it. Until then, give players that address, a # and this server's \
                 key:\n  <address>:{port}#{}",
                self.key
            ),
        };
        format!("{who}{named}\n{code}")
    }

    /// The router's port, to close as the server stops, if the router opened one.
    #[cfg(feature = "upnp")]
    pub fn take_port(&mut self) -> Option<PortMap> {
        match std::mem::replace(&mut self.router, Router::NotAsked) {
            Router::Open(map) => Some(map),
            other => {
                self.router = other;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Reaching;
    use b3313_protocol::secure::{SecureError, ServerKey, split_join_code};
    use std::net::{Ipv4Addr, SocketAddr};

    #[test]
    fn the_join_code_names_where_players_reach_the_server() -> Result<(), SecureError> {
        let key = ServerKey::generate()?.public();
        let here = SocketAddr::from((Ipv4Addr::LOCALHOST, 41313));
        let alone = Reaching::new(here, key, "game.example");
        // Heard on this machine alone, a name for invites would lead nowhere.
        let code = alone.join_code();
        let parts = code.as_deref().map(split_join_code).transpose()?;
        assert_eq!(parts, Some(("127.0.0.1:41313", Some(key))));
        assert!(alone.describe().contains("Only games on this machine"));

        let public = SocketAddr::from((Ipv4Addr::new(203, 0, 113, 9), 41313));
        let named = Reaching::new(public, key, "game.example");
        let code = named.join_code();
        let parts = code.as_deref().map(split_join_code).transpose()?;
        assert_eq!(parts, Some(("game.example:41313", Some(key))));
        let described = named.describe();
        assert!(described.contains("Players anywhere can join at 203.0.113.9:41313"));
        // A public address has no router in front of it to ask.
        assert_eq!(named.to_open(true), None);
        Ok(())
    }
}
