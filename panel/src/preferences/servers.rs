//! The servers the player joined, as the Play page remembers them: by address and key, with
//! their passwords only when asked.

use super::Preferences;
use b3313_protocol::secure::{PublicKey, join_code, split_join_code};
use std::fmt::Write as _;

/// Servers kept as recent on the Play page: three rows of chips or so, and more than the
/// servers most players go back to. A server dropped from the end is forgotten with its key,
/// and is then joined as a new one would be, so the list is not kept short.
pub const RECENT_SERVERS: usize = 10;

/// Where the server kept or typed as `server` is, and its key if that is written after it,
/// as in an invite. What follows a `#` and is no key is left as part of the place, which
/// then fails to be looked up, and says so to the player.
#[must_use]
pub fn server_parts(server: &str) -> (&str, Option<PublicKey>) {
    split_join_code(server).unwrap_or((server, None))
}

/// A server the player joined, and its passwords if they asked for them to be remembered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedServer {
    /// As it is joined: the address, and after a `#` the server's key once it is known, from
    /// an invite or from having joined it.
    pub address: String,
    /// Kept in the preferences file as plain text, so only when the player chooses.
    pub password: Option<String>,
    /// The server's host password, if its owner gave the player one to join as the host
    /// with. Kept as the password is, and only when that is.
    pub host_password: Option<String>,
    /// Settings a newer panel keeps with this server, which this one does not know: read
    /// after its `server` line, and written back there, as such a line belongs to the server
    /// before it.
    pub unknown: Vec<(String, String)>,
}

impl SavedServer {
    /// Whether either of its passwords is kept with it.
    #[must_use]
    pub const fn keeps_a_password(&self) -> bool {
        self.password.is_some() || self.host_password.is_some()
    }
}

/// The passwords a server is joined with, as the player typed them; an empty one is none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Passwords<'a> {
    /// What lets a player into the session.
    pub session: &'a str,
    /// What makes the player who joins with it the host.
    pub host: &'a str,
}

impl Preferences {
    /// The lines of a newer panel's settings and then of the recent servers, each followed by
    /// its own: what follows a server line is read as that server's.
    pub(super) fn format_servers(&self, text: &mut String) {
        let unknown = |text: &mut String, lines: &[(String, String)]| {
            for (key, value) in lines {
                let _ = writeln!(text, "{key} = {value}");
            }
        };
        // Before the servers, or the last server would take them for its own when read.
        unknown(text, &self.unknown);
        for server in &self.servers {
            let _ = writeln!(text, "server = {}", server.address);
            if let Some(password) = &server.password {
                let _ = writeln!(text, "server_password = {password}");
            }
            if let Some(password) = &server.host_password {
                let _ = writeln!(text, "server_host_password = {password}");
            }
            unknown(text, &server.unknown);
        }
    }

    /// Puts `address` first among the recent servers, with its passwords if the player wants
    /// them remembered, or forgetting any it had. It takes the place of what was kept of the
    /// same server: under the same address, or under another with the same key, as a server
    /// whose address has changed is still that server.
    pub fn remember_server(&mut self, address: &str, passwords: Option<Passwords<'_>>) {
        let kept = |password: &str| (!password.is_empty()).then(|| password.to_owned());
        let (place, key) = server_parts(address);
        // What a newer panel keeps with the server stays with it.
        let mut unknown = None;
        self.servers.retain_mut(|server| {
            let (kept_place, kept_key) = server_parts(&server.address);
            let other = kept_place != place && (key.is_none() || kept_key != key);
            if !other && unknown.is_none() {
                unknown = Some(std::mem::take(&mut server.unknown));
            }
            other
        });
        self.servers.insert(
            0,
            SavedServer {
                address: address.to_owned(),
                password: passwords.and_then(|passwords| kept(passwords.session)),
                host_password: passwords.and_then(|passwords| kept(passwords.host)),
                unknown: unknown.unwrap_or_default(),
            },
        );
        self.servers.truncate(RECENT_SERVERS);
    }

    /// Forgets the passwords kept with the server at `address`, which stays among the recent
    /// ones where it was. The same server is known with or without its key.
    pub fn forget_passwords(&mut self, address: &str) {
        let (place, key) = server_parts(address);
        for server in &mut self.servers {
            let (kept_place, kept_key) = server_parts(&server.address);
            if kept_place == place && (key.is_none() || kept_key.is_none() || kept_key == key) {
                server.password = None;
                server.host_password = None;
            }
        }
    }

    pub fn forget_server(&mut self, address: &str) {
        self.servers.retain(|server| server.address != address);
    }

    /// What is kept of the server the player typed as `address`, if that is more than they
    /// typed: the same address with the key the server had when it was joined, which it
    /// must still have. An address typed with a key of its own is taken as it is.
    #[must_use]
    pub fn server_with_its_key(&self, address: &str) -> Option<&str> {
        let (place, None) = server_parts(address) else {
            return None;
        };
        self.servers
            .iter()
            .map(|server| server.address.as_str())
            .find(|kept| matches!(server_parts(kept), (kept_place, Some(_)) if kept_place == place))
    }

    /// Keeps `key`, which the server kept as `address` had when it was joined just now, as
    /// that server's key: it is then written with it, as an invite gives it, and only that
    /// server is joined at the address from now on. Returns what it is kept as now, if that
    /// changed.
    ///
    /// Only for a server that was joined: the bridge refuses one whose key is not the one
    /// kept, so a key that differs here is the panel's own server's, set up anew, which the
    /// panel knows without being told.
    pub fn learn_server_key(&mut self, address: &str, key: &PublicKey) -> Option<String> {
        let (place, kept) = server_parts(address);
        if kept.as_ref() == Some(key) {
            return None;
        }
        let server = self
            .servers
            .iter_mut()
            .find(|kept| kept.address == address)?;
        server.address = join_code(place, key);
        Some(server.address.clone())
    }
}
