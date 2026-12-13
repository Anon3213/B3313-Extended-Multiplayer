//! Messages put together into the bundles that sealed datagrams carry, and read back out.

use crate::{
    DecodeError, MAX_BUNDLE_SIZE, MAX_PACKET_SIZE, MESSAGE_LENGTH_SIZE, Packet, Reader, secure,
};

/// Puts `messages` into bundles, each to be sealed into one datagram, in their order: as many
/// in each as it holds (`MAX_BUNDLE_SIZE`), so that what one side sends the other at once costs
/// the datagram's headers and the seal's tag once. Each message is its length, two bytes, then
/// its kind and fields. What joining sends (`is_bundled`) travels only alone, and is left out.
#[must_use]
pub fn bundle(messages: &[Packet]) -> Vec<Vec<u8>> {
    let mut bundles = Vec::new();
    let mut current: Vec<u8> = Vec::with_capacity(MAX_BUNDLE_SIZE);
    let mut message = Vec::with_capacity(MAX_PACKET_SIZE);
    for packet in messages.iter().filter(|packet| packet.is_bundled()) {
        message.clear();
        packet.encode_message(&mut message);
        // No message is longer than a bundle (the assertion by `MAX_BUNDLE_SIZE`).
        let Ok(length) = u16::try_from(message.len()) else {
            continue;
        };
        if !current.is_empty()
            && current.len() + MESSAGE_LENGTH_SIZE + message.len() > MAX_BUNDLE_SIZE
        {
            bundles.push(std::mem::take(&mut current));
        }
        current.extend_from_slice(&length.to_be_bytes());
        current.extend_from_slice(&message);
    }
    if !current.is_empty() {
        bundles.push(current);
    }
    bundles
}

/// Seals `messages` under `channel`, bundled, into the datagrams to send, in their order.
///
/// # Errors
/// Fails only once the channel's nonces are used up.
pub fn seal_all(
    channel: &mut secure::Channel,
    messages: &[Packet],
) -> Result<Vec<Vec<u8>>, secure::SecureError> {
    bundle(messages)
        .iter()
        .map(|body| {
            let (nonce, sealed) = channel.seal(body)?;
            Ok(Packet::Sealed { nonce, sealed }.encode())
        })
        .collect()
}

/// Reads a bundle as `bundle` wrote it: one message or more, in their order.
///
/// # Errors
/// Fails if any message is malformed, or is one that travels only alone: a bundle is taken whole
/// or not at all, as its datagram would be.
pub fn unbundle(data: &[u8]) -> Result<Vec<Packet>, DecodeError> {
    let mut reader = Reader(data);
    let mut messages = Vec::new();
    while !reader.0.is_empty() {
        let length = usize::from(u16::from_be_bytes(reader.array()?));
        let message = Packet::decode_message(reader.bytes(length)?)?;
        if !message.is_bundled() {
            return Err(DecodeError::Malformed);
        }
        messages.push(message);
    }
    if messages.is_empty() {
        return Err(DecodeError::Malformed);
    }
    Ok(messages)
}
