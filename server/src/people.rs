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

mod chat;
mod chat_command;
mod seats;
#[cfg(test)]
mod tests;

/// For the test that the help names every command (`commands.rs`).
#[cfg(test)]
pub(crate) use chat_command::HOST_HELP;
pub use chat_command::{ChatCommand, Spoken, Target};
pub use seats::{Claimed, Seat};

use crate::limits::Bucket;
use b3313_protocol::secure::Token;
use b3313_protocol::{
    ChatLine, Inbox, MAX_MESSAGE_LENGTH, MAX_NAME_LENGTH, Name, Outbox, Outfit, PlayerId, Role,
    RosterEntry, SESSION_SIZE,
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

/// How long a player waits between two changes of name: long enough that nobody can flicker
/// through names to confuse whoever moderates.
pub(crate) const RENAME_INTERVAL: Duration = Duration::from_secs(10);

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
