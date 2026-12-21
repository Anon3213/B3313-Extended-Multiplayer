//! A player as the session keeps them, and the allowances the players of one address share.

use super::{ALLOWANCES_KEPT, RUNNING_WITHIN};
use crate::coins::CoinAllowance;
use crate::limits::{LogLimit, holder_of};
use crate::movement::Movement;
use crate::objects;
use crate::progress::Allowance;
use crate::rules::Told;

use b3313_protocol::metrics::{LinkMeter, LinkReport};
use b3313_protocol::mods::Mario;
use b3313_protocol::{
    Ack, Coin, Features, Hurt, Inbox, Outbox, Packet, Ping, PlayerState, SESSION_SIZE, Stream,
};
use std::net::{IpAddr, SocketAddr};
use std::time::Instant;

/// What the players of one address may still add for everyone: progress, and coins.
#[derive(Debug)]
pub(super) struct Allowances {
    pub(super) progress: Allowance,
    pub(super) coins: CoinAllowance,
}

impl Allowances {
    fn new(now: Instant) -> Self {
        Self {
            progress: Allowance::new(now),
            coins: CoinAllowance::new(now),
        }
    }
}

#[derive(Debug)]
pub(super) struct Player {
    pub(super) address: SocketAddr,
    /// The version of B3313 this player's game is, as `b3313_protocol::game` numbers them, or
    /// 0 if their bridge did not know.
    pub(super) game: u8,
    /// What this player's program and the server can both do: they are sent messages of these
    /// features and no other, and theirs of any other are dropped.
    pub(super) features: Features,
    /// Order of joining; the lowest present is the world owner, whose world the session takes.
    pub(super) joined: u64,
    /// Whether this player offered, as the world owner, a world no game would take.
    pub(super) world_refused: bool,
    /// When they joined, for `list`.
    pub(super) joined_at: Instant,
    pub(super) last_heard: Instant,
    /// The newest state and the sequence it was sent under.
    pub(super) latest: Option<(u32, PlayerState)>,
    /// When a state last came. A bridge sends one in every send slot while its game runs,
    /// and none while it is paused or at a menu: see `RUNNING_WITHIN`.
    pub(super) state_at: Instant,
    /// Traffic with this player; its losses are of their states on the way to the server.
    pub(super) meter: LinkMeter,
    /// The meter's latest report, for `list` and `status` between reports.
    pub(super) last_link: Option<Box<LinkReport>>,
    /// Which of this player's hits have been taken, so repeats are dropped.
    pub(super) hits: Inbox,
    /// When this player last landed an accepted hit on each other player.
    pub(super) last_hit_on: [Option<Instant>; SESSION_SIZE],
    /// Accepted hits on this player, each sent until their bridge acknowledges it.
    pub(super) hurts: Outbox<Hurt>,
    /// How fast this player moves, reported with their link.
    pub(super) movement: Movement,
    /// Which of this player's interactions have been taken, so repeats are dropped.
    pub(super) interactions: Inbox,
    /// The session's progress version this player was last sent. How much they may add is
    /// their address's (`Session::allowances`).
    pub(super) progress_sent: u64,
    /// The send slot of the newest report on objects taken from this player.
    pub(super) objects_reported: Option<u32>,
    /// Keep this player's refused progress and rejected hits from filling the log.
    pub(super) progress_refusals: LogLimit,
    pub(super) hit_rejections: LogLimit,
    /// How many of the `SETTLING_RESENDS` of the world, and of that progress version, this
    /// player has yet to be sent.
    pub(super) world_resends: u8,
    pub(super) progress_resends: u8,
    /// Which of this player's coins have been taken, so repeats are dropped, and others' coins
    /// to send it. How many coins' worth it may still collect for everyone is its address's
    /// (`Session::allowances`).
    pub(super) coins_taken: Inbox,
    pub(super) coins: Outbox<Coin>,
    /// The place whose earlier coins this player has been sent, so they go once on arriving.
    pub(super) coins_told_of: Option<objects::Place>,
    /// Which of the session's rules this player's bridge was sent last.
    pub(super) rules_told: Told,
    /// Which of the session's game settings this player's bridge was sent last.
    pub(super) settings_told: Told,
    /// When this player last pinged their place, which they may do once in `PING_SHOWN`.
    pub(super) pinged_at: Option<Instant>,
    /// Others' pings to send this player, each with the sends it has left.
    pub(super) pings: Vec<(Ping, u8)>,
    /// Which of the session's games this player's bridge was sent last.
    pub(super) mode_told: Told,
    /// Which of the timer's changes this player's bridge was sent last.
    pub(super) timer_told: Told,
    /// Which of the stars this player's bridge reported have been taken, so repeats are
    /// dropped; and keep its stars refused from filling the log.
    pub(super) stars_taken: Inbox,
    pub(super) star_refusals: LogLimit,
    /// The newest of what this player's game said of its Mario for mods, and whether it came
    /// since the others were last sent theirs.
    pub(super) mario: Option<(Mario, bool)>,
}

impl Player {
    /// Whether this player's game is running its objects at `now`: a state came lately.
    pub(super) fn is_running(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.state_at) < RUNNING_WITHIN
    }

    /// What to answer a packet of `stream` from this player with: how far its events have been
    /// taken, so their bridge stops sending those again.
    pub(super) fn ack(&self, stream: Stream) -> Option<Packet> {
        let inbox = match stream {
            Stream::Attacks => self.hits,
            Stream::Interactions => self.interactions,
            Stream::Coins => self.coins_taken,
            Stream::Stars => self.stars_taken,
            // The chat's numbers are kept with the names; see `People::ack`.
            Stream::Chat => return None,
        };
        inbox.ack(stream).map(|ack| Packet::Acks(vec![ack]))
    }

    /// Takes this player's bridge's word on how far it has taken the events sent to it.
    pub(super) fn acknowledged(&mut self, ack: Ack) {
        match ack.stream {
            Stream::Attacks => self.hurts.acknowledge(ack.id),
            Stream::Coins => self.coins.acknowledge(ack.id),
            // Nothing of these is sent to a player: a claim is answered by who owns what, and
            // a star by nothing.
            Stream::Interactions | Stream::Chat | Stream::Stars => {}
        }
    }
}

/// The allowances of whoever holds address `ip` (`holder_of`: for IPv6 its network of 64
/// bits, from any address of which one machine can join), from `allowances`, where they are
/// made full if they are not there yet, and moved last as the ones used last; those used
/// longest ago go to make room.
pub(super) fn shared_allowances(
    allowances: &mut Vec<(IpAddr, Allowances)>,
    ip: IpAddr,
    now: Instant,
) -> &mut Allowances {
    let ip = holder_of(ip);
    let kept = if let Some(index) = allowances.iter().position(|&(kept, _)| kept == ip) {
        allowances.remove(index).1
    } else {
        if allowances.len() >= ALLOWANCES_KEPT {
            allowances.remove(0);
        }
        Allowances::new(now)
    };
    allowances.push((ip, kept));
    let (_, allowance) = allowances
        .last_mut()
        .unwrap_or_else(|| unreachable!("one was just pushed"));
    allowance
}
