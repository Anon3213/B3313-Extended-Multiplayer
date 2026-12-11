//! The channel of an asking that the server keeps while it offers mods, for the player's
//! program to fetch them over before the game starts (`crate::server_mods`). It is no join:
//! the server answers only what is asked of the mods on it.

use super::{is_lost_in_sending, is_quiet};
use b3313_protocol::secure::Channel;
use b3313_protocol::{MAX_DATAGRAM_SIZE, OfferMessage, Packet, seal_all, unbundle};
use std::io;
use std::net::UdpSocket;
use std::time::{Duration, Instant};

/// How long a wait for the server's answer sleeps at a time.
const WAIT_STEP: Duration = Duration::from_millis(5);

/// The socket and channel of an asking the server kept for fetching the mods it offers.
#[derive(Debug)]
pub struct OfferLink {
    socket: UdpSocket,
    channel: Channel,
}

impl OfferLink {
    pub(super) fn new(socket: UdpSocket, channel: Channel) -> io::Result<Self> {
        socket.set_read_timeout(Some(WAIT_STEP))?;
        Ok(Self { socket, channel })
    }

    /// Asks the server for what `asked` says.
    ///
    /// # Errors
    /// Fails if the socket does, but for a datagram lost in the sending, which is asked for
    /// again as one lost on the way is.
    pub fn send(&mut self, asked: &[OfferMessage]) -> io::Result<()> {
        let packets: Vec<Packet> = asked.iter().cloned().map(Packet::Offers).collect();
        for datagram in seal_all(&mut self.channel, &packets).map_err(io::Error::other)? {
            match self.socket.send(&datagram) {
                Err(error) if !is_lost_in_sending(&error) => return Err(error),
                _ => {}
            }
        }
        Ok(())
    }

    /// What the server sent of the mods until `until`: only what it sealed on this channel.
    ///
    /// # Errors
    /// Fails if the socket does.
    pub fn receive(&mut self, until: Instant) -> io::Result<Vec<OfferMessage>> {
        let mut told = Vec::new();
        let mut buffer = [0; MAX_DATAGRAM_SIZE + 1];
        while Instant::now() < until {
            let length = match self.socket.recv(&mut buffer) {
                Ok(length) => length,
                Err(error) if is_quiet(&error) => continue,
                Err(error) => return Err(error),
            };
            let data = buffer.get(..length).unwrap_or_default();
            let Ok(Packet::Sealed { nonce, sealed }) = Packet::decode(data) else {
                continue;
            };
            let Some(opened) = self.channel.open(nonce, &sealed) else {
                continue;
            };
            let messages = unbundle(&opened).unwrap_or_default();
            told.extend(messages.into_iter().filter_map(|message| match message {
                Packet::Offers(offered) => Some(offered),
                _ => None,
            }));
        }
        Ok(told)
    }
}
