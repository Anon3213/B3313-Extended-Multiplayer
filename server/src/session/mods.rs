//! The recompiled game's mods in a session: what a player's game says of them, taken in, and
//! each tick's news of them sent out. The rules of sharing are `crate::mods`; the session adds
//! who is who and the session's rules.

use super::Session;

use b3313_protocol::mods::ModMessage;
use b3313_protocol::{Feature, Packet, Rule};
use std::net::SocketAddr;
use std::time::Instant;

impl Session {
    /// Takes a mod's message from the player at `index`, and returns the answer to it, if any.
    pub(super) fn receive_mods(
        &mut self,
        index: usize,
        message: ModMessage,
        now: Instant,
    ) -> Option<Packet> {
        let player = Self::id(index)?;
        // A program that did not say it shares mods is sent none of their news, so it would
        // hold up every mod it took part in: it takes part in none.
        let shares_mods = self
            .players
            .get(index)?
            .as_ref()
            .is_some_and(|joined| joined.features.has(Feature::Mods));
        if !shares_mods {
            return None;
        }
        match message {
            ModMessage::ModsRun {
                list,
                first,
                total,
                mods,
            } => self.mods.run(player, list, (first, total), mods, now),
            ModMessage::ModOut {
                number,
                round,
                items,
            } => {
                let strict = !self.rules.get().allows(Rule::ModWrites);
                let taken = self.mods.take(player, (number, round), items, strict, now);
                return taken.map(Packet::Mods);
            }
            ModMessage::ModApplied {
                number,
                round,
                applied,
            } => self.mods.applied(player, (number, round), applied, now),
            ModMessage::ModCast {
                number,
                peer,
                payload,
            } => self.mods.cast(player, number, peer, &payload, now),
            // What the server alone sends.
            ModMessage::ModsShared { .. }
            | ModMessage::ModTaken { .. }
            | ModMessage::ModIn { .. } => {}
        }
        None
    }

    /// What goes to each player's game of the mods now, as the session's rules allow them.
    pub(super) fn mods_turn(&mut self, now: Instant) -> Vec<(SocketAddr, Packet)> {
        self.mods.forbid(!self.rules.get().allows(Rule::Mods), now);
        self.mods
            .tick(now)
            .into_iter()
            .filter_map(|(player, message)| {
                let address = self
                    .players
                    .get(usize::from(player.get()))?
                    .as_ref()?
                    .address;
                Some((address, Packet::Mods(message)))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::Session;
    use b3313_protocol::mods::{In, ModId, ModMessage, Share};
    use b3313_protocol::{Features, Packet, Rule};
    use std::net::{Ipv4Addr, SocketAddr};
    use std::time::{Duration, Instant};

    fn client(port: u16) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, port))
    }

    /// A session with a player at each port, whose programs list `features`.
    fn session_of(ports: &[u16], features: Features, now: Instant) -> Session {
        let mut session = Session::new();
        for &port in ports {
            session.receive(client(port), hello(), now);
            session.announced(client(port), features);
        }
        session
    }

    fn hello() -> Packet {
        Packet::Hello {
            cookie: 0,
            game: 0,
            handshake: Vec::new(),
        }
    }

    fn runs_tag(list: u16) -> Packet {
        Packet::Mods(ModMessage::ModsRun {
            list,
            first: 0,
            total: 1,
            mods: vec![ModId {
                name: "tag".to_owned(),
                hash: [1; 32],
            }],
        })
    }

    /// What each address was sent of the mods in `ticks` ticks.
    fn mods_sent(session: &mut Session, now: &mut Instant, ticks: u32) -> Vec<(u16, ModMessage)> {
        let mut sent = Vec::new();
        for _ in 0..ticks {
            *now += Duration::from_millis(33);
            for (to, packet) in session.tick(*now) {
                if let Packet::Mods(message) = packet {
                    sent.push((to.port(), message));
                }
            }
        }
        sent
    }

    fn shares_told(sent: &[(u16, ModMessage)], port: u16) -> Vec<Option<Share>> {
        sent.iter()
            .rev()
            .find_map(|(to, message)| match message {
                ModMessage::ModsShared { shares, .. } if *to == port => Some(shares.clone()),
                _ => None,
            })
            .unwrap_or_default()
    }

    #[test]
    fn games_running_a_mod_are_told_of_one_another_and_one_that_leaves() {
        let mut now = Instant::now();
        let mut session = session_of(&[1, 2], Features::OURS, now);
        for port in [1, 2] {
            session.receive(client(port), runs_tag(1), now);
        }
        let sent = mods_sent(&mut session, &mut now, 3);
        assert!(shares_told(&sent, 1).iter().all(Option::is_some));
        let told_to_first = |sent: &[(u16, ModMessage)]| -> Vec<In> {
            sent.iter()
                .filter(|(to, _)| *to == 1)
                .flat_map(|(_, message)| match message {
                    ModMessage::ModIn { items, .. } => items.clone(),
                    _ => Vec::new(),
                })
                .map(|(_, item)| item)
                .collect()
        };
        let joined = told_to_first(&sent)
            .iter()
            .filter(|item| matches!(item, In::Joined(_)))
            .count();
        assert_eq!(joined, 2, "both games, the first's own among them");
        // The second player leaves the session, and so the mod.
        session.receive(client(2), Packet::Bye { returning: false }, now);
        let sent = mods_sent(&mut session, &mut now, 20);
        assert!(
            told_to_first(&sent)
                .iter()
                .any(|item| matches!(item, In::Left(_)))
        );
    }

    #[test]
    fn a_program_without_mods_is_sent_none_and_heard_in_none() {
        let mut now = Instant::now();
        let mut session = session_of(&[1], Features::NONE, now);
        session.receive(client(1), runs_tag(1), now);
        assert_eq!(mods_sent(&mut session, &mut now, 40), Vec::new());
        // Nor is it in the mod for one that shares it, as its authority holding up the
        // global table.
        let mut session = session_of(&[1], Features::NONE, now);
        session.receive(client(2), hello(), now);
        session.announced(client(2), Features::OURS);
        for port in [1, 2] {
            session.receive(client(port), runs_tag(1), now);
        }
        let sent = mods_sent(&mut session, &mut now, 3);
        assert!(sent.iter().all(|(to, _)| *to == 2), "{sent:?}");
        let asked_for_seed = sent.iter().any(|(_, message)| match message {
            ModMessage::ModIn { items, .. } => items.iter().any(|(_, item)| *item == In::Seed),
            _ => false,
        });
        assert!(asked_for_seed, "the game that shares it is the authority");
    }

    #[test]
    fn the_rules_turn_sharing_off_and_on() {
        let mut now = Instant::now();
        let mut session = session_of(&[1], Features::OURS, now);
        session.receive(client(1), runs_tag(1), now);
        let mut shared_now = |session: &mut Session| {
            let told = shares_told(&mods_sent(session, &mut now, 2), 1);
            told.first().copied().flatten().is_some()
        };
        assert!(shared_now(&mut session));
        assert_eq!(session.set_rule(Rule::Mods, false, None), Ok(()));
        assert!(!shared_now(&mut session));
        assert_eq!(session.set_rule(Rule::Mods, true, None), Ok(()));
        assert!(shared_now(&mut session));
    }
}
