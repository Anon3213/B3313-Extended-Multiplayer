//! Who the players are to each other: their names and roles, what they say, and the commands the
//! host and moderators give in the chat.
//!
//! The server cannot see who is at a keyboard, so a name is only what a bridge sent, made unlike
//! everyone else's, and the host is whoever's bridge knew the host password first, or whoever
//! the host or the server's owner passed the role to.
//!
//! A player the session loses (their bridge went silent, or said it will join again) keeps a
//! seat: their name and role, which nobody else may take until their bridge comes back with the
//! token it was given (`secure::Token`) or `REJOIN_WINDOW` has passed. One who leaves for good,
//! or is removed, keeps none. A bridge started anew, which knows no token, has the name back
//! from the IP address its player was lost from, and nothing more.

use crate::commands::{self, Rule};
use crate::limits::{Bucket, holder_of};
use b3313_protocol::secure::Token;
use b3313_protocol::{
    Ack, ChatLine, Inbox, MAX_LINES_PER_PACKET, MAX_MESSAGE_LENGTH, MAX_NAME_LENGTH, Message, Name,
    Outbox, Outfit, Packet, PlayerId, Role, RosterEntry, SESSION_SIZE, Stream, rules,
};
use std::net::IpAddr;
use std::time::{Duration, Instant};

/// A bridge that has not said who its player is by this long after joining gets a name made up
/// for it, so a bridge that never says is still listed.
const INTRODUCTION_GRACE: Duration = Duration::from_secs(3);
/// Messages a player may send at once, and how long each further one takes to be allowed: enough
/// for a quick exchange, not for filling everyone's screen.
const SAY_BURST: f64 = 5.0;
const SAY_INTERVAL: Duration = Duration::from_secs(2);
/// Changes of outfit a bridge may ask for at once, and how long each further one takes to be
/// allowed. Each change sends every player the roster, so a bridge that asked without end
/// would multiply the server's traffic. A bridge asks again each second until the roster shows
/// the outfit worn, so a change refused here is made a moment later.
const WEAR_BURST: f64 = 2.0;
const WEAR_INTERVAL: Duration = Duration::from_secs(1);

/// What the chat's `/help` says to each kind of player, a line to each message. Each line is
/// short enough to be one row of the chat in the game, which is 200 pixels wide and shows six.
const HELP: &[&str] = &[
    "/list: who is here. /color: your colors.",
    "/name <new name> renames you.",
    "/ping marks you on others' minimaps.",
    "/rules: what this session allows.",
    "/timer: the time, and stars this run.",
];
const MODERATOR_HELP: &[&str] = &[
    "/list: who is here. /color: your colors.",
    "/name <new name> renames you.",
    "/ping marks you on others' minimaps.",
    "/rules: what this session allows.",
    "/timer: the time, and stars this run.",
    "/kick <player>, /ban <player>.",
    "<player>: a name, or a number in /list.",
];
pub(crate) const HOST_HELP: &[&str] = &[
    "/list: who is here. /color: your colors.",
    "/name <new name> renames you.",
    "/ping marks you on others' minimaps.",
    "/rules: what this session allows.",
    "/timer: the time, and stars this run.",
    "/allow, /forbid warps, bots or hits.",
    "/timer start, stop or reset: the timer.",
    "/kick <player>, /ban <player>.",
    "/mod, /unmod, /host <player>.",
    "<player>: a name, or a number in /list.",
    "/hide [player]: start hide-and-seek,",
    "45s to hide, 8m to seek if given.",
    "/race [15m] [new] [many]: star race,",
    "new: for one nobody has collected,",
    "many: one star after another.",
    "/hunt [players] [2 runners] [3 stars]",
    "[1 life] [20m]: runners and hunters.",
    "/whereami [3 rounds] [15s] [4m]: find",
    "your way to a place you were shown.",
    "/tag [player] [3m]: pass on being it;",
    "whoever is it longest loses.",
    "/endgame ends the game early.",
    "/end ends the session for everyone.",
];
/// How long a player waits between two changes of name: long enough that nobody can flicker
/// through names to confuse whoever moderates.
pub(crate) const RENAME_INTERVAL: Duration = Duration::from_secs(10);

/// A player named in a chat command: by number, as `/list` shows, or by name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Number(u8),
    Name(String),
}

/// A command given in the chat, as `/kick Luigi`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatCommand {
    Help,
    List,
    Kick(Target),
    Ban(Target),
    /// Make a player a moderator.
    Mod(Target),
    /// Make a moderator an ordinary player again.
    Unmod(Target),
    /// Pass the host's role on to a player.
    Host(Target),
    /// Wear the outfit named, or list the outfits if none is.
    Color(String),
    /// Take the name given, or be told one's own if none is.
    Name(String),
    /// End the session for everyone.
    End,
    /// Be told what the session allows.
    Rules,
    /// Let the session's players do what a rule covers again.
    Allow(rules::Rule),
    /// Turn what a rule covers off for the session's players.
    Forbid(rules::Rule),
    /// Mark one's place on the minimaps of the others in one's level.
    Ping,
    /// Start a game of hide-and-seek.
    Hide(crate::hide_and_seek::Start),
    /// Start a race to one star.
    Race(crate::race::Start),
    /// Start a hunt.
    Hunt(crate::hunt::Start),
    /// Start a game of "Where am I?".
    WhereAmI(crate::where_am_i::Start),
    /// Start a game of tag.
    Tag(crate::tag::Start),
    /// End the game being played.
    EndGame,
    /// Be told what the session's timer reads, or start, stop or reset it.
    Timer(crate::timer::Order),
}

impl ChatCommand {
    /// Reads a chat message that starts with `/`, by the table of `commands`.
    ///
    /// # Errors
    /// Fails, with a line for the player who typed it, on anything that is not a command.
    pub fn parse(text: &str) -> Result<Self, String> {
        commands::read(text).map(|(command, _)| command)
    }
}

/// What came of something a player said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Spoken {
    /// A repeat, or more than the player may say yet.
    Nothing,
    /// Sent on to everyone.
    Chat(Message),
    /// A command, for the session to carry out if the player's role is one that may give it.
    Command(ChatCommand, Rule),
}

/// The most seats kept at once for players who may come back. Each player lost holds one, so
/// one who joined and went silent over and over could otherwise keep any number of names from
/// others: past this, the seat held longest of one with no role goes first, then of a
/// moderator, and the host's last.
const SEATS_KEPT: usize = 2 * SESSION_SIZE;

/// What a player lost to the session keeps for as long as their bridge may join again: their
/// name and role, for whoever shows their token, and from everyone else.
#[derive(Debug)]
pub struct Seat {
    /// The token the player was given as they joined, and the one they came back with, if they
    /// did: their bridge shows the latter until the server's roster has told it it is in.
    tokens: (Token, Option<Token>),
    name: Option<Name>,
    role: Role,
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

#[derive(Debug)]
struct Member {
    /// None until the bridge has said, or the grace has passed.
    name: Option<Name>,
    role: Role,
    /// None until the player chooses one; the roster then gives the one their number does.
    outfit: Option<Outfit>,
    joined: Instant,
    /// What the player's bridge shows when it joins again: the token it was given now, or the
    /// one it came back with.
    tokens: (Token, Option<Token>),
    /// Whether the bridge gave the host password, so that the role is theirs once nobody
    /// holds it and nobody may come back to claim it.
    knows_host_password: bool,
    /// The IP address the player plays from, in its canonical form.
    ip: IpAddr,
    /// Whether the bridge has introduced itself: it may once.
    introduced: bool,
    /// When the player last changed their name with `/name`.
    renamed: Option<Instant>,
    /// Which of the player's messages have been taken, so repeats are dropped.
    says: Inbox,
    /// How many messages the player may still send.
    say_allowance: Bucket,
    /// How many changes of outfit the player's bridge may still ask for.
    wear_allowance: Bucket,
    /// Lines to send, each until the player's bridge acknowledges it.
    lines: Outbox<ChatLine>,
    /// The roster version this player was last sent, and its resends still to go.
    roster_sent: u64,
    roster_resends: u8,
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

    /// Takes one message from the player's allowance, if it has one.
    fn may_say(&mut self, now: Instant) -> bool {
        let rate = SAY_INTERVAL.as_secs_f64().recip();
        self.say_allowance.take(1.0, rate, SAY_BURST, now)
    }

    /// Takes one change of outfit from the bridge's allowance, if it has one.
    fn may_change_outfit(&mut self, now: Instant) -> bool {
        let rate = WEAR_INTERVAL.as_secs_f64().recip();
        self.wear_allowance.take(1.0, rate, WEAR_BURST, now)
    }
}

/// The players' names and roles, and the chat between them.
#[derive(Debug, Default)]
pub struct People {
    members: [Option<Member>; SESSION_SIZE],
    /// The outfit a game being played has each player wear over their own while it runs, by
    /// number (`dress`); their own is kept, and worn again once it ends.
    dressed: [Option<Outfit>; SESSION_SIZE],
    /// Kept for players lost to the session, oldest first, until they come back or are given
    /// up.
    seats: Vec<Seat>,
    /// Raised whenever the roster changes; never 0 once anyone is listed.
    roster_version: u64,
}

fn text(line: &str) -> Option<Message> {
    Message::new(line)
}

impl People {
    fn member(&self, player: PlayerId) -> Option<&Member> {
        self.members.get(usize::from(player.get()))?.as_ref()
    }

    fn member_mut(&mut self, player: PlayerId) -> Option<&mut Member> {
        self.members.get_mut(usize::from(player.get()))?.as_mut()
    }

    /// Takes in a player who has just joined from `ip` and was given `token`; they are listed
    /// once they have a name.
    pub fn join(&mut self, player: PlayerId, token: Token, ip: IpAddr, now: Instant) {
        if let Some(dressed) = self.dressed.get_mut(usize::from(player.get())) {
            *dressed = None;
        }
        if let Some(slot) = self.members.get_mut(usize::from(player.get())) {
            *slot = Some(Member {
                name: None,
                role: Role::Player,
                outfit: None,
                joined: now,
                tokens: (token, None),
                knows_host_password: false,
                ip: ip.to_canonical(),
                introduced: false,
                renamed: None,
                says: Inbox::default(),
                say_allowance: Bucket::full(SAY_BURST, now),
                wear_allowance: Bucket::full(WEAR_BURST, now),
                lines: Outbox::default(),
                roster_sent: 0,
                roster_resends: 0,
            });
        }
    }

    /// A number raised whenever anything the roster tells changes: who is listed, their
    /// names, roles and outfits.
    #[must_use]
    pub const fn roster_version(&self) -> u64 {
        self.roster_version
    }

    /// The token `player` was given as they joined.
    #[must_use]
    pub fn token_of(&self, player: PlayerId) -> Option<Token> {
        self.member(player).map(|member| member.tokens.0)
    }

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
        let from = PlayerId::new(u8::try_from(index).ok()?)?;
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
    /// name and role, and the outfit they wore unless they chose another now. Returns the name.
    pub fn come_back(
        &mut self,
        player: PlayerId,
        (seat, token): (Seat, Token),
        outfit: Option<Outfit>,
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
        self.set_name(player, seat.name.as_ref().unwrap_or(&fallback));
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
        let player = PlayerId::new(u8::try_from(index).ok()?)?;
        self.crown(player);
        let name = self.name_of(player);
        self.announce(&format!("{name} is now the host"));
        Some(player)
    }

    /// Forgets a player who has gone, and tells the others, with `how` they went, as "left".
    pub fn leave(&mut self, player: PlayerId, how: &str) {
        if let Some(dressed) = self.dressed.get_mut(usize::from(player.get())) {
            *dressed = None;
        }
        let gone = self
            .members
            .get_mut(usize::from(player.get()))
            .and_then(Option::take);
        if let Some(name) = gone.and_then(|member| member.name) {
            self.roster_version += 1;
            self.announce(&format!("{} {how}", name.as_str()));
        }
    }

    /// The player's name, or what they are called until they have one.
    #[must_use]
    pub fn name_of(&self, player: PlayerId) -> String {
        self.member(player)
            .and_then(|member| member.name.as_ref())
            .map_or_else(|| default_name(player), |name| name.as_str().to_owned())
    }

    #[must_use]
    pub fn role_of(&self, player: PlayerId) -> Role {
        self.member(player)
            .map_or(Role::Player, |member| member.role)
    }

    /// Whether the name `wanted`, whatever the case of its letters, is another's than
    /// `player`'s: a player's here, or one's who may come back.
    fn is_taken(&self, wanted: &str, player: PlayerId) -> bool {
        let is_wanted = |name: Option<&Name>| {
            name.is_some_and(|name| name.as_str().eq_ignore_ascii_case(wanted))
        };
        let mut others = self.members.iter().enumerate().filter_map(|(index, slot)| {
            let member = slot.as_ref()?;
            (index != usize::from(player.get())).then_some(member)
        });
        others.any(|member| is_wanted(member.name.as_ref()))
            || self.seats.iter().any(|seat| is_wanted(seat.name.as_ref()))
    }

    /// `wanted`, or `wanted` with the lowest number after it that makes it unlike every other
    /// player's name, whatever the case of the letters.
    fn unlike_the_others(&self, player: PlayerId, wanted: &Name) -> Name {
        let taken = |candidate: &str| self.is_taken(candidate, player);
        if !taken(wanted.as_str()) {
            return wanted.clone();
        }
        (2..=SESSION_SIZE + 1)
            .filter_map(|number| {
                let suffix = format!(" {number}");
                let room = MAX_NAME_LENGTH.saturating_sub(suffix.len());
                let base: String = wanted.as_str().chars().take(room).collect();
                Name::new(&format!("{}{suffix}", base.trim_end()))
            })
            .find(|candidate| !taken(candidate.as_str()))
            .unwrap_or_else(|| wanted.clone())
    }

    /// Gives a player a name and lists them, announcing them if they were not listed before.
    fn set_name(&mut self, player: PlayerId, wanted: &Name) {
        let mut name = self.unlike_the_others(player, wanted);
        // "Player" made unlike another's is "Player 2", which is player 2's name to have.
        if reads_as_number(name.as_str())
            && name.as_str() != default_name(player)
            && let Some(own) = Name::new(&default_name(player))
        {
            name = self.unlike_the_others(player, &own);
        }
        let Some(member) = self.member_mut(player) else {
            return;
        };
        let before = member.name.replace(name.clone());
        self.roster_version += 1;
        match before {
            None => self.announce(&format!("{} joined", name.as_str())),
            // A bridge's word come after the server named its player for saying nothing.
            Some(before) if before != name => {
                self.announce(&format!("{} is now {}", before.as_str(), name.as_str()));
            }
            Some(_) => {}
        }
    }

    /// The host, if the session has one. There is never more than one.
    #[must_use]
    pub fn host(&self) -> Option<PlayerId> {
        let index = self
            .members
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|m| m.role == Role::Host))?;
        PlayerId::new(u8::try_from(index).ok()?)
    }

    /// Gives `player` the role `role`, as `crown` does the host's.
    fn set_role(&mut self, player: PlayerId, role: Role) {
        if let Some(member) = self.member_mut(player) {
            member.role = role;
            self.roster_version += 1;
        }
    }

    /// Gives `player` the host's role, which whoever had it loses, so that one player has it:
    /// a host who may come back too, who comes back as a player.
    fn crown(&mut self, player: PlayerId) {
        for member in self.members.iter_mut().flatten() {
            if member.role == Role::Host {
                member.role = Role::Player;
            }
        }
        for seat in &mut self.seats {
            if seat.role == Role::Host {
                seat.role = Role::Player;
            }
        }
        if let Some(member) = self.member_mut(player) {
            member.role = Role::Host;
        }
        self.roster_version += 1;
    }

    /// Whether a player's bridge has said who they are, which it may once.
    #[must_use]
    pub fn is_introduced(&self, player: PlayerId) -> bool {
        self.member(player).is_some_and(|member| member.introduced)
    }

    /// Takes a bridge's word on who its player is: the name, or one made up if it gave none, and
    /// the host's role if `is_host`, from whoever had it; and whether it `knows` the host
    /// password. A bridge may say once; anything after is ignored.
    ///
    /// Returns the name the player now has, if this was their introduction.
    pub fn introduce(
        &mut self,
        player: PlayerId,
        name: Option<&Name>,
        (is_host, knows): (bool, bool),
    ) -> Option<Name> {
        let member = self.member_mut(player)?;
        if member.introduced {
            return None;
        }
        member.introduced = true;
        member.knows_host_password = knows;
        if is_host {
            self.crown(player);
        }
        let fallback = Name::new(&default_name(player))?;
        let usable = name.filter(|wanted| !reads_as_number(wanted.as_str()));
        self.set_name(player, usable.unwrap_or(&fallback));
        let given = self.member(player)?.name.clone()?;
        // Said, or a player would only wonder at the number after their name.
        if let Some(wanted) = name.filter(|&wanted| *wanted != given) {
            let why = if usable.is_some() {
                "is taken".to_owned()
            } else {
                READS_AS_NUMBER.to_owned()
            };
            self.tell(
                player,
                &format!(
                    "{} {why}, so you are {}. /name changes it.",
                    wanted.as_str(),
                    given.as_str()
                ),
            );
        }
        Some(given)
    }

    /// Carries out `/name` for a player: gives them the name `wanted` and tells everyone, or
    /// tells them the name they have if it asks for none. Returns the new name, if there is
    /// one.
    ///
    /// # Errors
    /// Fails, with a line for the player, if the name is not one a player can have, is another
    /// player's, is their own already, or comes too soon after their last change.
    pub fn rename(
        &mut self,
        player: PlayerId,
        wanted: &str,
        now: Instant,
    ) -> Result<Option<Name>, String> {
        let current = self.name_of(player);
        if wanted.is_empty() {
            self.tell(
                player,
                &format!("You are {current}. /name and a new name changes it."),
            );
            return Ok(None);
        }
        // Asked for by name, so refused where a name at joining would be cut or cleaned.
        let name = Name::new(wanted)
            .filter(|name| name.as_str() == wanted)
            .ok_or_else(|| {
                format!("A name is 1 to {MAX_NAME_LENGTH} plain characters, with no accents.")
            })?;
        if name.as_str() == current {
            return Err(format!("You are {current} already."));
        }
        if reads_as_number(name.as_str()) {
            return Err(format!("{} {READS_AS_NUMBER}.", name.as_str()));
        }
        if self.is_taken(name.as_str(), player) {
            return Err(format!(
                "{} is taken; /list shows the names in use.",
                name.as_str()
            ));
        }
        let member = self
            .member_mut(player)
            .ok_or_else(|| format!("There is no player {}.", player.get()))?;
        let is_due = |last: Instant| now.saturating_duration_since(last) >= RENAME_INTERVAL;
        if !member.renamed.is_none_or(is_due) {
            return Err("Wait a moment before changing your name again.".to_owned());
        }
        member.renamed = Some(now);
        member.name = Some(name.clone());
        self.roster_version += 1;
        self.announce(&format!("{current} is now {}", name.as_str()));
        Ok(Some(name))
    }

    /// Passes the host's role to a player and tells everyone. Whoever had it is an ordinary
    /// player again, and is returned.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, if the player is not here or is the host already.
    pub fn make_host(&mut self, player: PlayerId) -> Result<Option<PlayerId>, String> {
        let name = self.name_of(player);
        let member = self
            .member(player)
            .ok_or_else(|| format!("There is no player {}.", player.get()))?;
        if member.role == Role::Host {
            return Err(format!("{name} is the host already."));
        }
        let former = self.host();
        self.crown(player);
        self.announce(&format!("{name} is now the host"));
        Ok(former)
    }

    /// Names the players whose bridges have had long enough to say and have not, and returns
    /// them with their names.
    pub fn name_the_silent(&mut self, now: Instant) -> Vec<(PlayerId, Name)> {
        let silent: Vec<PlayerId> = self
            .members
            .iter()
            .enumerate()
            .filter(|(_, slot)| {
                slot.as_ref().is_some_and(|member| {
                    member.name.is_none()
                        && now.saturating_duration_since(member.joined) >= INTRODUCTION_GRACE
                })
            })
            .filter_map(|(index, _)| PlayerId::new(u8::try_from(index).ok()?))
            .collect();
        silent
            .into_iter()
            .filter_map(|player| {
                let name = Name::new(&default_name(player))?;
                self.set_name(player, &name);
                Some((player, self.member(player)?.name.clone()?))
            })
            .collect()
    }

    /// Makes a player a moderator, or an ordinary player again, and tells everyone.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, if the player is not here, is the host, or already
    /// is what was asked.
    pub fn set_moderator(&mut self, player: PlayerId, moderator: bool) -> Result<(), String> {
        let name = self.name_of(player);
        let member = self
            .member_mut(player)
            .ok_or_else(|| format!("There is no player {}.", player.get()))?;
        let (role, news) = match (member.role, moderator) {
            (Role::Host, _) => return Err(format!("{name} is the host.")),
            (Role::Moderator, true) => return Err(format!("{name} is already a moderator.")),
            (Role::Player, false) => return Err(format!("{name} is not a moderator.")),
            (_, true) => (Role::Moderator, "is now a moderator"),
            (_, false) => (Role::Player, "is no longer a moderator"),
        };
        member.role = role;
        self.roster_version += 1;
        self.announce(&format!("{name} {news}"));
        Ok(())
    }

    /// Whether `player` is listed: they have a name, given or made up.
    #[must_use]
    pub fn is_listed(&self, player: PlayerId) -> bool {
        self.member(player)
            .is_some_and(|member| member.name.is_some())
    }

    /// The outfit `player` chose, or that their number gives them: what they wear but while a
    /// game dresses them otherwise.
    #[must_use]
    pub fn own_outfit(&self, player: PlayerId) -> Outfit {
        let chosen = self.member(player).and_then(|member| member.outfit);
        chosen.unwrap_or(Outfit::of_player(player))
    }

    /// Has `player` wear `outfit` over their own for as long as a game asks, or their own
    /// again with none; everyone is told with the roster when that changes.
    pub fn dress(&mut self, player: PlayerId, outfit: Option<Outfit>) {
        if let Some(dressed) = self.dressed.get_mut(usize::from(player.get()))
            && *dressed != outfit
        {
            *dressed = outfit;
            self.roster_version += 1;
        }
    }

    /// Has a player wear an outfit, which every game is then told with the roster. Asking for
    /// the one already worn changes nothing, so a bridge may ask until it sees it worn.
    pub fn wear(&mut self, player: PlayerId, outfit: Outfit) {
        if let Some(member) = self.member_mut(player)
            && member.outfit != Some(outfit)
        {
            member.outfit = Some(outfit);
            self.roster_version += 1;
        }
    }

    /// Has a player wear the outfit their bridge asked for, as `wear` does, unless the bridge
    /// has asked for more changes than its allowance holds: it asks again until it sees the
    /// outfit worn.
    pub fn wear_asked(&mut self, player: PlayerId, outfit: Outfit, now: Instant) {
        let allowed = self
            .member_mut(player)
            .is_some_and(|member| member.outfit == Some(outfit) || member.may_change_outfit(now));
        if allowed {
            self.wear(player, outfit);
        }
    }

    /// Carries out `/color` for a player: has them wear the outfit called `wanted`, unless
    /// `may_choose` refuses it, and tells them so, or what `may_choose` says of it in place of
    /// that; or tells them the outfits there are if it names none.
    ///
    /// # Errors
    /// Fails, with a line for the player, if no outfit is called that, or as `may_choose` does.
    pub fn choose_outfit(
        &mut self,
        player: PlayerId,
        wanted: &str,
        may_choose: impl FnOnce(Outfit) -> Result<Option<String>, String>,
    ) -> Result<(), String> {
        if wanted.is_empty() {
            // Two lines, as one would be longer than a chat message may be.
            let names: Vec<&str> = Outfit::all().map(Outfit::name).collect();
            let (first, second) = names.split_at(names.len() / 2);
            self.tell(player, &format!("/color and one of: {},", first.join(", ")));
            self.tell(player, &format!("{}.", second.join(", ")));
            return Ok(());
        }
        let outfit = Outfit::named(wanted)
            .ok_or_else(|| format!("{wanted} is not a color; /color lists them."))?;
        let said = may_choose(outfit)?;
        self.wear(player, outfit);
        let said = said.unwrap_or_else(|| format!("You now wear {}.", outfit.name()));
        self.tell(player, &said);
        Ok(())
    }

    /// The player a command named, by number or, whatever the case of the letters, by name.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, if nobody here is so numbered or named.
    pub fn find(&self, target: &Target) -> Result<PlayerId, String> {
        let listed = |player: PlayerId| self.member(player).is_some_and(|m| m.name.is_some());
        match target {
            Target::Number(number) => PlayerId::new(*number)
                .filter(|&player| listed(player))
                .ok_or_else(|| format!("There is no player {number}; /list shows who is here.")),
            Target::Name(wanted) => self
                .roster()
                .into_iter()
                .find(|entry| entry.name.as_str().eq_ignore_ascii_case(wanted))
                .map(|entry| entry.player)
                .ok_or_else(|| format!("Nobody here is called {wanted}; /list shows who is.")),
        }
    }

    /// Everyone who has a name, in order of their numbers.
    #[must_use]
    pub fn roster(&self) -> Vec<RosterEntry> {
        self.members
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| {
                let member = slot.as_ref()?;
                let player = PlayerId::new(u8::try_from(index).ok()?)?;
                let dressed = self.dressed.get(index).copied().flatten();
                Some(RosterEntry {
                    player,
                    role: member.role,
                    outfit: dressed.unwrap_or(self.own_outfit(player)),
                    name: member.name.clone()?,
                })
            })
            .collect()
    }

    /// Who is here, as `/list` tells it: each player's number, name and role, in as many lines as
    /// it takes.
    #[must_use]
    pub fn listing(&self) -> Vec<String> {
        let mut lines = vec![String::new()];
        for entry in self.roster() {
            let role = match entry.role {
                Role::Player => "",
                Role::Moderator => " (moderator)",
                Role::Host => " (host)",
            };
            let item = format!("{} {}{role}", entry.player.get(), entry.name.as_str());
            match lines.last_mut() {
                Some(line) if line.is_empty() => *line = item,
                Some(line) if line.len() + 2 + item.len() <= MAX_MESSAGE_LENGTH => {
                    line.push_str(", ");
                    line.push_str(&item);
                }
                _ => lines.push(item),
            }
        }
        lines
    }

    /// What `/help` tells `player`, a line to each message.
    #[must_use]
    pub fn help_for(&self, player: PlayerId) -> &'static [&'static str] {
        match self.role_of(player) {
            Role::Player => HELP,
            Role::Moderator => MODERATOR_HELP,
            Role::Host => HOST_HELP,
        }
    }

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

/// What a player is called until their bridge has said, or if it never does.
fn default_name(player: PlayerId) -> String {
    format!("Player {}", player.get())
}

/// Whether `name` reads as a player's number, as every command that names a player takes it
/// (by `parse`, which takes a `+` before the digits too), or as an address, as the console's
/// commands take one; or is Player and a number, what a player with no name is called.
fn reads_as_number(name: &str) -> bool {
    let is_number = |text: &str| {
        let digits = text.strip_prefix('+').unwrap_or(text);
        !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
    };
    let name = name.trim().to_ascii_lowercase();
    is_number(&name)
        || name.parse::<std::net::IpAddr>().is_ok()
        || name
            .strip_prefix("player")
            .is_some_and(|rest| is_number(rest.trim_start()))
}

/// What a player who asked for a name like a number is told.
const READS_AS_NUMBER: &str = "reads as a player's number, which commands would take it for";

#[cfg(test)]
mod tests {
    use super::{
        ChatCommand, INTRODUCTION_GRACE, People, SAY_INTERVAL, Spoken, Target, WEAR_INTERVAL,
    };
    use b3313_protocol::secure::Token;
    use b3313_protocol::{Message, Name, Outfit, Packet, PlayerId, Role};
    use std::time::{Duration, Instant};

    fn id(value: u8) -> PlayerId {
        PlayerId::new(value).unwrap_or_else(|| unreachable!())
    }

    fn name(text: &str) -> Name {
        Name::new(text).unwrap_or_else(|| unreachable!("the test's name is not empty"))
    }

    fn token() -> Token {
        Token::generate().unwrap_or_else(|_| unreachable!("the system gives random numbers"))
    }

    /// Where every player of these tests plays from.
    fn home() -> std::net::IpAddr {
        std::net::Ipv4Addr::LOCALHOST.into()
    }

    fn message(text: &str) -> Message {
        Message::new(text).unwrap_or_else(|| unreachable!("the test's message is not empty"))
    }

    /// Everyone named in `names`, in order from player 0; the first is the host.
    fn people(names: &[&str], now: Instant) -> People {
        let mut people = People::default();
        for (index, text) in names.iter().enumerate() {
            let player = id(u8::try_from(index).unwrap_or(0));
            people.join(player, token(), home(), now);
            people.introduce(player, Some(&name(text)), (index == 0, index == 0));
        }
        people
    }

    /// The chat lines waiting for `player`, each once, as "name: text" or, from the server, text.
    fn heard(people: &mut People, player: PlayerId) -> Vec<String> {
        let mut lines = Vec::new();
        // Each packet's lines are acknowledged, as a bridge does, so the next brings the rest.
        loop {
            let packets = people.packets_for(player, false, false);
            let said = packets.into_iter().find_map(|packet| match packet {
                Packet::Said(batch) => Some(batch),
                _ => None,
            });
            let Some(batch) = said else {
                return lines;
            };
            for line in &batch {
                let from = line.from.map(|from| format!("{}: ", people.name_of(from)));
                lines.push(format!(
                    "{}{}",
                    from.unwrap_or_default(),
                    line.text.as_str()
                ));
            }
            if let Some(last) = batch.last() {
                people.acknowledged(player, last.id);
            }
        }
    }

    #[test]
    fn a_chat_line_is_sent_until_its_player_has_it() {
        let mut people = People::default();
        let now = Instant::now();
        people.join(id(0), token(), home(), now);
        people.tell(id(0), "hello");
        let said = |people: &mut People| -> Vec<u16> {
            let packets = people.packets_for(id(0), false, false);
            let lines = packets.into_iter().find_map(|packet| match packet {
                Packet::Said(batch) => Some(batch),
                _ => None,
            });
            lines
                .unwrap_or_default()
                .iter()
                .map(|line| line.id)
                .collect()
        };
        assert_eq!(said(&mut people), [0]);
        assert_eq!(said(&mut people), [0]);
        people.acknowledged(id(0), 0);
        assert_eq!(said(&mut people), [0_u16; 0]);
    }

    #[test]
    fn chat_commands_are_read_with_their_players() {
        let kick = ChatCommand::parse("/kick Luigi the Second");
        let named = Target::Name("Luigi the Second".to_owned());
        assert_eq!(kick, Ok(ChatCommand::Kick(named)));
        assert_eq!(
            ChatCommand::parse("/ban 3"),
            Ok(ChatCommand::Ban(Target::Number(3)))
        );
        assert_eq!(
            ChatCommand::parse("/mod  7 "),
            Ok(ChatCommand::Mod(Target::Number(7)))
        );
        assert_eq!(
            ChatCommand::parse("/host Luigi"),
            Ok(ChatCommand::Host(Target::Name("Luigi".to_owned())))
        );
        assert_eq!(ChatCommand::parse("/list"), Ok(ChatCommand::List));
        assert_eq!(ChatCommand::parse("/end"), Ok(ChatCommand::End));
        assert!(ChatCommand::parse("/kick").is_err_and(|why| why.contains("needs a player")));
        assert!(ChatCommand::parse("/dance").is_err_and(|why| why.contains("not a command")));
    }

    #[test]
    fn a_name_already_taken_gets_a_number_and_a_silent_bridge_gets_one_made_up() {
        let now = Instant::now();
        let mut people = people(&["Mario", "mario"], now);
        people.join(id(2), token(), home(), now);
        assert_eq!(people.name_the_silent(now), []);
        let late = now + INTRODUCTION_GRACE;
        assert_eq!(people.name_the_silent(late), [(id(2), name("Player 2"))]);

        let names: Vec<String> = people
            .roster()
            .iter()
            .map(|entry| entry.name.as_str().to_owned())
            .collect();
        assert_eq!(names, ["Mario", "mario 2", "Player 2"]);
        assert_eq!(people.role_of(id(0)), Role::Host);
        assert_eq!(people.role_of(id(1)), Role::Player);
    }

    /// A number, or Player and a number, would be taken for another player's number by every
    /// command that names a player.
    #[test]
    fn a_name_that_reads_as_a_players_number_is_not_given() {
        let now = Instant::now();
        let mut people = people(&["Mario", "5", "player 7", "Player", "Player"], now);
        assert_eq!(people.name_of(id(1)), "Player 1");
        assert_eq!(people.name_of(id(2)), "Player 2");
        // The second Player is not made Player 2, another's name: they are Player 4.
        assert_eq!(people.name_of(id(3)), "Player");
        assert_eq!(people.name_of(id(4)), "Player 4");
        for wanted in ["5", "+5", "Player 7", "player12", "10.0.0.1"] {
            assert!(people.rename(id(0), wanted, now).is_err(), "{wanted}");
        }
        assert_eq!(
            people.rename(id(0), "Player One", now),
            Ok(Some(name("Player One")))
        );
    }

    /// A player who joins and goes silent over and over keeps a seat each time; the seats kept
    /// are few, and the host's is not the one to go.
    #[test]
    fn seats_kept_are_bounded_and_a_hosts_outlasts_the_others() {
        let now = Instant::now();
        let mut people = people(&["Mario"], now);
        let until = now + Duration::from_secs(60);
        people.hold_seat(id(0), until);
        people.leave(id(0), "lost their connection");
        for round in 0..3 * super::SEATS_KEPT {
            people.join(id(1), token(), home(), now);
            people.introduce(id(1), Some(&name(&format!("Toad {round}"))), (false, false));
            people.hold_seat(id(1), until);
            people.leave(id(1), "lost their connection");
        }
        assert!(people.seats.len() <= super::SEATS_KEPT);
        assert!(people.host_seat_held());
        assert_eq!(people.host_seat_name().map(Name::as_str), Some("Mario"));
    }

    /// A seat keeps what a player chose. A connection that never said who its player is (as
    /// one a first handshake message replayed from the player's own address makes), or said
    /// nothing but that, chose nothing: it must not hold a seat, and so not push out one that
    /// did, however often it joins and is lost.
    #[test]
    fn a_player_who_chose_no_name_keeps_no_seat_to_push_out_one_who_did() {
        let now = Instant::now();
        let mut people = people(&["Peach", "Mario"], now);
        let until = now + Duration::from_secs(60);
        people.hold_seat(id(1), until);
        people.leave(id(1), "lost their connection");
        let late = now + INTRODUCTION_GRACE;
        for _ in 0..3 * super::SEATS_KEPT {
            // Never said: named by the server once the grace is over.
            people.join(id(2), token(), home(), now);
            people.name_the_silent(late);
            // Said, but gave no name, and has no role.
            people.join(id(3), token(), home(), now);
            people.introduce(id(3), None, (false, false));
            for player in [id(2), id(3)] {
                people.hold_seat(player, until);
                people.leave(player, "lost their connection");
            }
        }

        people.join(id(4), token(), home(), late);
        let named = people.introduce(id(4), Some(&name("mario")), (false, false));
        assert_eq!(named, Some(name("mario 2")), "Mario's seat was pushed out");
        // Nor is the name the server gave held from whoever has that number next.
        people.join(id(3), token(), home(), late);
        assert_eq!(
            people.introduce(id(3), None, (false, false)),
            Some(name("Player 3"))
        );
    }

    /// Moderators lost over and over fill every seat with a role: the host's is still not the
    /// one to go.
    #[test]
    fn a_hosts_seat_outlasts_seats_that_all_have_roles() {
        let now = Instant::now();
        let mut people = people(&["Mario"], now);
        let until = now + Duration::from_secs(60);
        people.hold_seat(id(0), until);
        people.leave(id(0), "lost their connection");
        for round in 0..2 * super::SEATS_KEPT {
            people.join(id(1), token(), home(), now);
            people.introduce(id(1), Some(&name(&format!("Toad {round}"))), (false, false));
            assert_eq!(people.set_moderator(id(1), true), Ok(()));
            people.hold_seat(id(1), until);
            people.leave(id(1), "lost their connection");
        }
        assert!(people.seats.len() <= super::SEATS_KEPT);
        assert_eq!(people.host_seat_name().map(Name::as_str), Some("Mario"));
    }

    #[test]
    fn a_bridge_introduces_itself_once() {
        let now = Instant::now();
        let mut people = people(&["Mario", "Luigi"], now);
        // Not the host by saying so later, and not renamed.
        let as_host = (true, true);
        assert_eq!(people.introduce(id(1), Some(&name("Wario")), as_host), None);
        assert_eq!(people.name_of(id(1)), "Luigi");
        assert_eq!(people.role_of(id(1)), Role::Player);
    }

    #[test]
    fn what_a_player_says_reaches_everyone_once_and_commands_reach_nobody() {
        let now = Instant::now();
        let mut people = people(&["Mario", "Luigi"], now);
        heard(&mut people, id(0));
        heard(&mut people, id(1));

        let hello = message("hello");
        assert_eq!(
            people.say(id(1), 0, &hello, now),
            Spoken::Chat(hello.clone())
        );
        // The same message again, as each is sent more than once.
        assert_eq!(people.say(id(1), 0, &hello, now), Spoken::Nothing);
        assert_eq!(heard(&mut people, id(0)), ["Luigi: hello"]);
        assert_eq!(heard(&mut people, id(1)), ["Luigi: hello"]);

        let list = people.say(id(1), 1, &message("/list"), now);
        assert!(matches!(list, Spoken::Command(ChatCommand::List, _)));
        assert_eq!(
            people.say(id(1), 2, &message("/dance"), now),
            Spoken::Nothing
        );
        assert_eq!(heard(&mut people, id(0)), Vec::<String>::new());
        assert_eq!(heard(&mut people, id(1)).len(), 1);
    }

    #[test]
    fn a_flood_of_messages_is_cut_off_until_time_passes() {
        let now = Instant::now();
        let mut people = people(&["Mario", "Luigi"], now);
        let spam = message("spam");
        let sent = |people: &mut People, ids: std::ops::Range<u16>, when: Instant| {
            ids.filter(|&id_| people.say(id(1), id_, &spam, when) != Spoken::Nothing)
                .count()
        };
        assert_eq!(sent(&mut people, 0..20, now), 5);
        assert_eq!(sent(&mut people, 20..40, now + SAY_INTERVAL), 1);
        assert_eq!(sent(&mut people, 40..60, now + Duration::from_secs(60)), 5);
    }

    #[test]
    fn moderators_are_made_and_unmade_but_never_the_host() {
        let now = Instant::now();
        let mut people = people(&["Mario", "Luigi"], now);
        assert_eq!(people.set_moderator(id(1), true), Ok(()));
        assert_eq!(people.role_of(id(1)), Role::Moderator);
        assert!(people.set_moderator(id(1), true).is_err());
        assert!(
            people
                .set_moderator(id(0), false)
                .is_err_and(|why| why.contains("host"))
        );
        assert_eq!(people.set_moderator(id(1), false), Ok(()));
        assert!(people.set_moderator(id(1), false).is_err());
        assert!(people.set_moderator(id(9), true).is_err());
    }

    #[test]
    fn players_are_found_by_number_or_by_name_in_any_case() {
        let now = Instant::now();
        let people = people(&["Mario", "Luigi"], now);
        assert_eq!(people.find(&Target::Number(1)), Ok(id(1)));
        assert_eq!(people.find(&Target::Name("LUIGI".to_owned())), Ok(id(1)));
        assert!(people.find(&Target::Number(5)).is_err());
        assert!(people.find(&Target::Name("Peach".to_owned())).is_err());
    }

    #[test]
    fn the_roster_goes_when_it_changes_and_leaving_is_announced() {
        let now = Instant::now();
        let mut people = people(&["Mario", "Luigi"], now);
        let rosters = |people: &mut People| {
            let packets = people.packets_for(id(0), false, false);
            packets
                .iter()
                .filter(|packet| matches!(packet, Packet::Roster(_)))
                .count()
        };
        assert_eq!(rosters(&mut people), 1);
        assert_eq!(rosters(&mut people), 0);
        heard(&mut people, id(0));

        people.leave(id(1), "left");
        assert_eq!(rosters(&mut people), 1);
        assert_eq!(heard(&mut people, id(0)), ["Luigi left"]);
        assert_eq!(people.listing(), ["0 Mario (host)"]);
    }

    /// Each change of outfit sends everyone the roster; a bridge that flips between two
    /// outfits must not have it sent on every tick.
    #[test]
    fn a_bridge_changes_outfit_only_so_often_and_a_change_refused_lands_when_asked_again() {
        let now = Instant::now();
        let mut people = people(&["Mario", "Luigi"], now);
        let roster_sent = |people: &mut People| {
            let packets = people.packets_for(id(0), false, false);
            packets
                .iter()
                .any(|packet| matches!(packet, Packet::Roster(_)))
        };
        roster_sent(&mut people);
        let (red, blue) = (Outfit::all().next(), Outfit::all().nth(1));
        let (Some(red), Some(blue)) = (red, blue) else {
            unreachable!("there are outfits");
        };

        // A hundred flips in a second, a roster looked for after each, as at every tick.
        let flips = (0..100_u32)
            .filter(|&flip| {
                let outfit = if flip % 2 == 0 { red } else { blue };
                let at = now + WEAR_INTERVAL * flip / 100;
                people.wear_asked(id(1), outfit, at);
                roster_sent(&mut people)
            })
            .count();
        assert!(flips <= 3, "{flips} rosters sent");

        // A change refused is made when the bridge asks again, as it does each second.
        let worn = |people: &People| people.roster().get(1).map(|entry| entry.outfit);
        let later = now + WEAR_INTERVAL * 5;
        for outfit in [red, blue, red] {
            people.wear_asked(id(1), outfit, later);
        }
        assert_eq!(worn(&people), Some(blue));
        people.wear_asked(id(1), red, later + WEAR_INTERVAL);
        assert_eq!(worn(&people), Some(red));
    }
}
