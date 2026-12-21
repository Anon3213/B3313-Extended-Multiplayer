//! The seats kept for players the session lost, so that their name and role wait for them
//! until their bridge comes back with its token, or the time to come back has passed.

use super::{Member, People, default_name, reads_as_number};
use crate::limits::holder_of;
use b3313_protocol::secure::Token;
use b3313_protocol::{Name, Outfit, PlayerId, Role, SESSION_SIZE};
use std::net::IpAddr;
use std::time::Instant;

/// The most seats kept at once for players who may come back. Each player lost holds one, so
/// one who joined and went silent over and over could otherwise keep any number of names from
/// others: past this, the seat held longest of one with no role goes first, then of a
/// moderator, and the host's last.
pub(super) const SEATS_KEPT: usize = 2 * SESSION_SIZE;

/// What a player lost to the session keeps for as long as their bridge may join again: their
/// name and role, for whoever shows their token, and from everyone else.
#[derive(Debug)]
pub struct Seat {
    /// The token the player was given as they joined, and the one they came back with, if they
    /// did: their bridge shows the latter until the server's roster has told it it is in.
    tokens: (Token, Option<Token>),
    pub(super) name: Option<Name>,
    pub(super) role: Role,
    outfit: Option<Outfit>,
    knows_host_password: bool,
    /// The IP address the player last played from, in its canonical form.
    ip: IpAddr,
    /// When it is kept no longer.
    until: Instant,
}

/// Whether `token` is one of a player's `tokens`: the one they were given, or the one they came
/// back with.
fn answers_to((given, came_with): (Token, Option<Token>), token: Token) -> bool {
    // Both compared, whatever the first said, as each comparison is in constant time: nothing
    // of how far a guess got shows in how long it took.
    let is_given = given == token;
    let is_came_with = came_with.is_some_and(|came_with| came_with == token);
    is_given | is_came_with
}

impl Seat {
    /// The role the player is to have back.
    #[must_use]
    pub const fn role(&self) -> Role {
        self.role
    }
}

/// A seat a token claimed, and the player still here who had it, if one is.
#[derive(Debug)]
pub struct Claimed {
    pub seat: Seat,
    pub from: Option<PlayerId>,
}

impl Member {
    /// What this player keeps until `until` if the session loses them.
    fn seat(&self, until: Instant) -> Seat {
        Seat {
            tokens: self.tokens,
            name: self.name.clone(),
            role: self.role,
            outfit: self.outfit,
            knows_host_password: self.knows_host_password,
            ip: self.ip,
            until,
        }
    }
}

impl People {
    /// Keeps the name and role of `player`, who is being lost to the session, until `until`,
    /// for their token to claim; `leave` then forgets them as ever.
    ///
    /// A seat keeps what the player chose, and is kept only for one whose bridge said who they
    /// are and who has a name of their own or a role. A connection that never said has chosen
    /// nothing, and may be anyone's, as one made by a first handshake message replayed from
    /// its player's address: each would otherwise push out a seat of someone who did choose.
    /// Nor is the name the server made up for a number kept from whoever has that number next.
    pub fn hold_seat(&mut self, player: PlayerId, until: Instant) {
        let Some(member) = self.member(player) else {
            return;
        };
        let has_own_name = member
            .name
            .as_ref()
            .is_some_and(|name| name.as_str() != default_name(player));
        if !member.introduced || (member.role == Role::Player && !has_own_name) {
            return;
        }
        let seat = member.seat(until);
        if self.seats.len() >= SEATS_KEPT {
            let held_with = |role| self.seats.iter().position(|seat| seat.role == role);
            let first_to_go = held_with(Role::Player).or_else(|| held_with(Role::Moderator));
            self.seats.remove(first_to_go.unwrap_or(0));
        }
        self.seats.push(seat);
    }

    /// Gives up the seats kept until before `now`: their players can no longer come back.
    pub fn give_up_seats(&mut self, now: Instant) {
        self.seats.retain(|seat| seat.until > now);
    }

    /// Gives up the seats of players lost from `ip`, as when it is banned: none of them may
    /// come back to their name or role, from there or from anywhere else. A ban of an IPv6
    /// address is of its network (`holder_of`), and so are the seats given up.
    pub fn give_up_seats_at(&mut self, ip: IpAddr) {
        let holder = holder_of(ip);
        self.seats.retain(|seat| holder_of(seat.ip) != holder);
    }

    /// Whether a seat is kept for a player last at `ip`, as a ban of it would take it: by who
    /// holds it (`holder_of`).
    #[must_use]
    pub fn has_seat_at(&self, ip: IpAddr) -> bool {
        let holder = holder_of(ip);
        self.seats.iter().any(|seat| holder_of(seat.ip) == holder)
    }

    /// Whether a seat is kept for the player whose token `token` is, who may so come back.
    #[must_use]
    pub fn has_seat_for(&self, token: Token) -> bool {
        self.seats.iter().any(|seat| answers_to(seat.tokens, token))
    }

    /// Whether a player who may come back holds the host's role.
    #[must_use]
    pub fn host_seat_held(&self) -> bool {
        self.seats.iter().any(|seat| seat.role == Role::Host)
    }

    /// The name of the host who may come back, if one may.
    #[must_use]
    pub fn host_seat_name(&self) -> Option<&Name> {
        let seat = self.seats.iter().find(|seat| seat.role == Role::Host);
        seat.and_then(|seat| seat.name.as_ref())
    }

    /// The seat of the player whose token `token` is, if one is kept or the player is still
    /// here under another number than `player`'s: what `player`, who showed it, is to have
    /// back. A seat kept is claimed by this, and none is kept for the player still here, who
    /// the caller removes.
    pub fn claim(&mut self, token: Token, player: PlayerId) -> Option<Claimed> {
        let kept = (self.seats.iter()).position(|seat| answers_to(seat.tokens, token));
        if let Some(index) = kept {
            let seat = self.seats.remove(index);
            return Some(Claimed { seat, from: None });
        }
        let here = self.members.iter().enumerate().find_map(|(index, slot)| {
            let member = slot.as_ref()?;
            let is_theirs = answers_to(member.tokens, token);
            (index != usize::from(player.get()) && is_theirs).then_some((index, member))
        });
        let (index, member) = here?;
        // Its time is of no account: the caller removes the player, and gives the seat on.
        let seat = member.seat(member.joined);
        let from = PlayerId::from_index(index)?;
        Some(Claimed {
            seat,
            from: Some(from),
        })
    }

    /// Gives up the seat kept under the name `wanted`, whatever the case of its letters, if
    /// its player was last at the IP address `player` plays from, and returns the role it
    /// kept and the token its player was last given: `player`, who asked for that name with no
    /// token, is to have the name, and no more, but for what a game or the timer kept of them
    /// by that token. A bridge started anew, as after its emulator or panel was, knows no
    /// token, and its player would otherwise be kept from their own name by their own seat.
    ///
    /// Weaker than the token, as others may play from the same address, which is why only
    /// the name is given back this way.
    pub fn give_up_seat_named(&mut self, wanted: &Name, player: PlayerId) -> Option<(Role, Token)> {
        let ip = self.member(player)?.ip;
        if reads_as_number(wanted.as_str()) {
            return None;
        }
        let is_it = |seat: &Seat| {
            let is_named = (seat.name.as_ref())
                .is_some_and(|name| name.as_str().eq_ignore_ascii_case(wanted.as_str()));
            is_named && seat.ip == ip
        };
        let index = self.seats.iter().position(is_it)?;
        let seat = self.seats.remove(index);
        Some((seat.role, seat.tokens.0))
    }

    /// Gives `player`, whose bridge came back with `token`, what `seat` kept for them: their
    /// name and role, and the outfit they wore unless they chose another now. One it kept no
    /// name of their own for, as the server lost them before it heard who they were, has the
    /// `name` they ask for now. Returns the name.
    pub fn come_back(
        &mut self,
        player: PlayerId,
        (seat, token): (Seat, Token),
        (name, outfit): (Option<&Name>, Option<Outfit>),
        knows_host_password: bool,
    ) -> Option<Name> {
        let member = self.member_mut(player)?;
        member.introduced = true;
        member.tokens.1 = Some(token);
        member.knows_host_password = seat.knows_host_password || knows_host_password;
        member.outfit = outfit.or(seat.outfit);
        member.role = Role::Player;
        match seat.role {
            Role::Host => self.crown(player),
            role => self.set_role(player, role),
        }
        let fallback = Name::new(&default_name(player))?;
        let own = |name: &&Name| !reads_as_number(name.as_str());
        let kept = seat.name.as_ref().filter(own);
        self.set_name(player, kept.or(name.filter(own)).unwrap_or(&fallback));
        self.member(player)?.name.clone()
    }

    /// Gives the host's role to the player longest here who knows the host password, if
    /// nobody has it and nobody who may come back holds it, and returns them.
    pub fn crown_one_who_knows(&mut self) -> Option<PlayerId> {
        if self.host().is_some() || self.host_seat_held() {
            return None;
        }
        let (index, _) = (self.members.iter().enumerate())
            .filter_map(|(index, slot)| Some((index, slot.as_ref()?)))
            .filter(|(_, member)| member.knows_host_password && member.name.is_some())
            .min_by_key(|(_, member)| member.joined)?;
        let player = PlayerId::from_index(index)?;
        self.crown(player);
        let name = self.name_of(player);
        self.announce(&format!("{name} is now the host"));
        Some(player)
    }
}
