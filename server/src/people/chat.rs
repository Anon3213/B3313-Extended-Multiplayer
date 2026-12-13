//! The chat between the players: what each says, the lines sent to each until their bridge has
//! them, and the roster that goes with them.

use super::chat_command::Spoken;
use super::{Member, People};
use crate::commands;
use b3313_protocol::{Ack, ChatLine, MAX_LINES_PER_PACKET, Message, Packet, PlayerId, Stream};
use std::time::Instant;

fn text(line: &str) -> Option<Message> {
    Message::new(line)
}

impl People {
    fn queue(member: &mut Member, from: Option<PlayerId>, text: &Message) {
        member.lines.push(|id| ChatLine {
            id,
            from,
            text: text.clone(),
        });
    }

    /// What to answer a `Say` from `player` with: how far their messages have been taken.
    #[must_use]
    pub fn ack(&self, player: PlayerId) -> Option<Ack> {
        let member = self.members.get(usize::from(player.get()))?.as_ref()?;
        member.says.ack(Stream::Chat)
    }

    /// Takes a bridge's word that it has every chat line up to number `id`.
    pub fn acknowledged(&mut self, player: PlayerId, id: u16) {
        if let Some(member) = self.member_mut(player) {
            member.lines.acknowledge(id);
        }
    }

    /// Sends a line from the server to one player, as the answer to a command.
    pub fn tell(&mut self, player: PlayerId, line: &str) {
        if let (Some(member), Some(text)) = (self.member_mut(player), text(line)) {
            Self::queue(member, None, &text);
        }
    }

    /// Sends a line to everyone who is listed: from a player, or from the server.
    fn send_to_all(&mut self, from: Option<PlayerId>, text: &Message) {
        for member in self.members.iter_mut().flatten() {
            if member.name.is_some() {
                Self::queue(member, from, text);
            }
        }
    }

    /// Sends a line from the server to everyone.
    pub fn announce(&mut self, line: &str) {
        if let Some(text) = text(line) {
            self.send_to_all(None, &text);
        }
    }

    /// Takes something a player said: a command if it starts with `/`, and otherwise chat, which
    /// goes on to everyone, the player included.
    pub fn say(&mut self, player: PlayerId, id: u16, said: &Message, now: Instant) -> Spoken {
        let Some(member) = self.member_mut(player) else {
            return Spoken::Nothing;
        };
        if member.name.is_none() || !member.says.take(id) {
            return Spoken::Nothing;
        }
        if !member.may_say(now) {
            self.tell(player, "You are sending messages too fast; wait a moment.");
            return Spoken::Nothing;
        }
        if said.as_str().starts_with('/') {
            return match commands::read(said.as_str()) {
                Ok((command, rule)) => Spoken::Command(command, rule),
                Err(why) => {
                    self.tell(player, &why);
                    Spoken::Nothing
                }
            };
        }
        self.send_to_all(Some(player), said);
        Spoken::Chat(said.clone())
    }

    /// The roster, if `player` is due it, and the chat lines waiting for them.
    ///
    /// `resend` and `quiet_resend` say whether this tick is one for resending what a player has
    /// had, as the session's world is resent.
    pub fn packets_for(
        &mut self,
        player: PlayerId,
        resend: bool,
        quiet_resend: bool,
    ) -> Vec<Packet> {
        let version = self.roster_version;
        let Some(member) = self.member_mut(player) else {
            return Vec::new();
        };
        let is_new = member.roster_sent < version;
        if is_new {
            member.roster_sent = version;
            member.roster_resends = crate::SETTLING_RESENDS;
        }
        let is_resend_due =
            resend && (crate::session::take_resend(&mut member.roster_resends) || quiet_resend);
        let mut packets = Vec::new();
        // Made only when it is to go: this is asked for every player on every tick, and the
        // roster is a name copied for each of them.
        if version > 0 && (is_new || is_resend_due) {
            packets.push(Packet::Roster(self.roster()));
        }
        let Some(member) = self.member_mut(player) else {
            return packets;
        };
        if !member.lines.is_empty() {
            packets.push(Packet::Said(member.lines.batch(MAX_LINES_PER_PACKET)));
        }
        packets
    }
}
