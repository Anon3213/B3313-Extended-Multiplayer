//! The recompiled game's mods in a session: what a player's game says of them, taken in, and
//! each tick's news of them sent out. The rules of sharing are `crate::mods`; the session adds
//! who is who and the session's rules.

use super::{Session, place_of};

use b3313_protocol::mods::{MARIOS_MOST, Mario, ModMessage};
use b3313_protocol::{Feature, Packet, PlayerId, Rule};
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
            ModMessage::MarioOut(mario) => {
                if self.mods.shares_any(player)
                    && let Some(joined) = self.players.get_mut(index)?.as_mut()
                {
                    joined.mario = Some((mario, true));
                }
            }
            // What the server alone sends.
            ModMessage::ModsShared { .. }
            | ModMessage::ModTaken { .. }
            | ModMessage::ModIn { .. }
            | ModMessage::Marios(_) => {}
        }
        None
    }

    /// What goes to each player's game of the mods now, as the session's rules allow them.
    pub(super) fn mods_turn(&mut self, now: Instant) -> Vec<(SocketAddr, Packet)> {
        self.mods.forbid(!self.rules.get().allows(Rule::Mods), now);
        let mut outgoing: Vec<(SocketAddr, Packet)> = self
            .mods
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
            .collect();
        outgoing.extend(self.marios_turn());
        outgoing
    }

    /// The Marios come since the last turn, each to the games in a shared mod that would be
    /// shown that player in full: in their level and area, as the game played allows. Each is
    /// sent once, as the next says it again.
    fn marios_turn(&mut self) -> Vec<(SocketAddr, Packet)> {
        let new: Vec<(PlayerId, (i16, u8), Mario)> = (self.players.iter().enumerate())
            .filter_map(|(index, slot)| {
                let player = slot.as_ref()?;
                let (mario, true) = player.mario? else {
                    return None;
                };
                let (_, state) = player.latest?;
                Some((Self::id(index)?, place_of(&state), mario))
            })
            .filter(|&(id, _, _)| self.mods.shares_any(id))
            .collect();
        for slot in self.players.iter_mut().flatten() {
            if let Some((_, new)) = &mut slot.mario {
                *new = false;
            }
        }
        if new.is_empty() {
            return Vec::new();
        }
        (self.players.iter().enumerate())
            .filter_map(|(index, slot)| {
                let me = Self::id(index)?;
                let player = slot.as_ref()?;
                let (_, state) = player.latest?;
                if !self.mods.shares_any(me) {
                    return None;
                }
                let here = place_of(&state);
                let marios: Vec<(PlayerId, Mario)> = (new.iter())
                    .filter(|&&(other, place, _)| {
                        other != me && place == here && self.mode.shows(me, other, true)
                    })
                    .map(|&(other, _, mario)| (other, mario))
                    .take(MARIOS_MOST)
                    .collect();
                (!marios.is_empty())
                    .then_some((player.address, Packet::Mods(ModMessage::Marios(marios))))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::Session;
    use b3313_protocol::mods::{In, MARIO_BYTES, ModId, ModMessage, Share};
    use b3313_protocol::{Features, Packet, Rule, Whereabouts};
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

    /// A state in area 1 of `level`.
    fn state_in(level: i16) -> Packet {
        let state = Whereabouts {
            level,
            area: 1,
            position: [0.0; 3],
        }
        .state();
        Packet::State { sequence: 1, state }
    }

    #[test]
    fn a_mario_goes_once_to_the_games_in_a_mod_that_see_him() {
        let mut now = Instant::now();
        // The first three run the mod, the fourth none; the third is in another level.
        let mut session = session_of(&[1, 2, 3, 4], Features::OURS, now);
        for (port, level) in [(1, 16), (2, 16), (3, 17), (4, 16)] {
            session.receive(client(port), state_in(level), now);
            if port != 4 {
                session.receive(client(port), runs_tag(1), now);
            }
        }
        mods_sent(&mut session, &mut now, 3);
        let mario = |marker| Packet::Mods(ModMessage::MarioOut([marker; MARIO_BYTES]));
        session.receive(client(1), mario(9), now);
        session.receive(client(4), mario(4), now);
        let marios = |sent: Vec<(u16, ModMessage)>| -> Vec<(u16, Vec<u8>)> {
            sent.into_iter()
                .filter_map(|(to, message)| match message {
                    ModMessage::Marios(marios) => Some((to, marios)),
                    _ => None,
                })
                .flat_map(|(to, marios)| marios.into_iter().map(move |(_, m)| (to, m.to_vec())))
                .collect()
        };
        let sent = marios(mods_sent(&mut session, &mut now, 1));
        assert_eq!(sent, vec![(2, vec![9; MARIO_BYTES])]);
        assert_eq!(marios(mods_sent(&mut session, &mut now, 3)), Vec::new());
        // Forbidden, none goes.
        assert_eq!(session.set_rule(Rule::Mods, false, None), Ok(()));
        session.receive(client(1), mario(10), now);
        assert_eq!(marios(mods_sent(&mut session, &mut now, 3)), Vec::new());
    }
}
