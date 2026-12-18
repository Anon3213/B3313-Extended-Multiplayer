//! What players type and what is said to them: the chat, its commands as each role may give
//! them, the session's rules, roles given, the server owner's lines, the removals asked for
//! in the chat for `serve` to carry out, and pings.

use super::{PING_SENDS, SERVER_NAME, Session};
use crate::commands;
use crate::game_settings;
use crate::limits::holder_of;
use crate::people::{ChatCommand, Spoken};
use crate::rules;
use crate::{Command, Event};

use b3313_protocol::{
    Message, PING_SHOWN, Ping, PlayerId, Position, Role, Rule, Setting, Whereabouts,
};
use std::time::Instant;

impl Session {
    /// Allows `rule` in the session, or turns it off, as the host or, with no player `by`,
    /// the server's owner asked; everyone is told, and every bridge sent the rules.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, if the rule is so already.
    pub fn set_rule(
        &mut self,
        rule: Rule,
        allowed: bool,
        by: Option<PlayerId>,
    ) -> Result<(), String> {
        self.rules.set(rule, allowed)?;
        let who = self.who(by);
        self.people.announce(&rules::changed(&who, rule, allowed));
        if allowed && self.rules.is_held_off(rule) {
            self.people.announce(&format!(
                "{} stay off until the game being played ends.",
                rules::capitalized(rule.word())
            ));
        }
        self.events.push(Event::RulesChanged { rule, allowed, by });
        Ok(())
    }

    /// Gives a game setting the value a word names, as the host or, with no player `by`, the
    /// server's owner asked; everyone is told, and every bridge that can take them is sent
    /// the settings.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, if the word is no value of the setting or the
    /// setting has it already.
    pub fn set_game_setting(
        &mut self,
        setting: Setting,
        word: &str,
        by: Option<PlayerId>,
    ) -> Result<(), String> {
        self.game_settings.set(setting, word)?;
        let who = self.who(by);
        let line = game_settings::changed(&who, setting, self.game_settings.get());
        self.people.announce(&line);
        self.events.push(Event::Settings(line));
        Ok(())
    }

    /// Carries out `/settings`: what the game's settings are in the session.
    fn tell_game_settings(&mut self, player: PlayerId) {
        for line in game_settings::listing(self.game_settings.get()) {
            self.people.tell(player, &line);
        }
    }

    /// Takes something a player typed: chat, which goes to everyone, or a command.
    pub(super) fn hear(&mut self, player: PlayerId, id: u16, said: &Message, now: Instant) {
        let spoken = self.people.say(player, id, said, now);
        if spoken == Spoken::Nothing {
            return;
        }
        self.events.push(Event::Chat {
            from: Some(player),
            name: self.people.name_of(player),
            text: said.clone(),
        });
        if let Spoken::Command(command, allowed) = spoken
            && let Err(why) = self.run_chat_command(player, &command, allowed, now)
        {
            self.people.tell(player, &why);
        }
    }

    /// Whether `actor` may ban `target` in the chat. A ban is of an address, or for IPv6 of
    /// its network (`holder_of`), and removes everyone who plays from it: not the actor
    /// themself, then, nor anyone the actor could not remove alone.
    fn may_ban_address_of(&self, actor: PlayerId, target: PlayerId) -> Result<(), String> {
        let ip_of = |player: PlayerId| {
            let slot = self.players.get(usize::from(player.get()));
            slot.and_then(Option::as_ref)
                .map(|player| holder_of(player.address.ip()))
        };
        let banned = ip_of(target);
        let name = self.people.name_of(target);
        if ip_of(actor) == banned {
            return Err(format!(
                "{name} plays from your own address, which a ban would shut out. /kick removes them."
            ));
        }
        let is_host = self.people.role_of(actor) == Role::Host;
        let spared = self.players().into_iter().find(|&(other, _)| {
            other != target
                && ip_of(other) == banned
                && !is_host
                && self.people.role_of(other).moderates()
        });
        match spared {
            Some((other, _)) => Err(format!(
                "{name} plays from the address {} does, whom only the host can remove. /kick removes {name} alone.",
                self.people.name_of(other)
            )),
            None => Ok(()),
        }
    }

    /// Carries out a command `actor` gave in the chat, if their role is one `allowed` it.
    fn run_chat_command(
        &mut self,
        actor: PlayerId,
        command: &ChatCommand,
        allowed: commands::Rule,
        now: Instant,
    ) -> Result<(), String> {
        let role = self.people.role_of(actor);
        if !allowed.may.allows(role) {
            return Err(allowed.refusal.to_owned());
        }
        match command {
            ChatCommand::Help => {
                for line in self.people.help_for(actor) {
                    self.people.tell(actor, line);
                }
            }
            ChatCommand::List => {
                for line in self.people.listing() {
                    self.people.tell(actor, &line);
                }
            }
            ChatCommand::Kick(target) | ChatCommand::Ban(target) => {
                let target = self.people.find(target)?;
                if target == actor {
                    return Err("You cannot remove yourself.".to_owned());
                }
                match self.people.role_of(target) {
                    Role::Host => {
                        return Err("Nobody can remove the host.".to_owned());
                    }
                    Role::Moderator if role != Role::Host => {
                        return Err("Only the host can remove a moderator.".to_owned());
                    }
                    Role::Moderator | Role::Player => {}
                }
                if matches!(command, ChatCommand::Ban(_)) {
                    self.may_ban_address_of(actor, target)?;
                }
                let order = match command {
                    ChatCommand::Ban(_) => Command::Ban(target),
                    _ => Command::Kick(target),
                };
                let meant = self.joined_of(target).map(|joined| (joined, actor));
                self.orders.push((order, meant));
            }
            ChatCommand::Mod(target) | ChatCommand::Unmod(target) => {
                let target = self.people.find(target)?;
                self.set_moderator(target, matches!(command, ChatCommand::Mod(_)))?;
            }
            ChatCommand::Host(target) => {
                let target = self.people.find(target)?;
                self.make_host(target)?;
            }
            ChatCommand::Color(wanted) => {
                let mode = &self.mode;
                let may_choose = |outfit| mode.may_choose(actor, outfit);
                self.people.choose_outfit(actor, wanted, may_choose)?;
            }
            ChatCommand::Name(wanted) => {
                if let Some(name) = self.people.rename(actor, wanted, now)? {
                    self.events.push(Event::Named(actor, name));
                }
            }
            ChatCommand::End => self.orders.push((Command::End, None)),
            ChatCommand::Rules => self.tell_rules(actor),
            ChatCommand::Allow(which) => self.set_rule(*which, true, Some(actor))?,
            ChatCommand::Forbid(which) => self.set_rule(*which, false, Some(actor))?,
            ChatCommand::Settings => self.tell_game_settings(actor),
            ChatCommand::Setting(which, word) => {
                self.set_game_setting(*which, word, Some(actor))?;
            }
            ChatCommand::Ping => self.ping(actor, now)?,
            ChatCommand::Hide(start) => self.start_hide_and_seek(start, Some(actor), now)?,
            ChatCommand::Race(start) => self.start_race(start, Some(actor), now)?,
            ChatCommand::Hunt(start) => self.start_hunt(start, Some(actor), now)?,
            ChatCommand::WhereAmI(start) => self.start_where_am_i(start, Some(actor), now)?,
            ChatCommand::Tag(start) => self.start_tag(start, Some(actor), now)?,
            ChatCommand::EndGame => self.end_game(Some(actor), now)?,
            ChatCommand::Timer(order) => {
                for line in self.order_timer(*order, Some(actor), now)? {
                    self.people.tell(actor, &line);
                }
            }
        }
        Ok(())
    }

    /// Carries out `/rules`: what the session allows, and what a game holds off meanwhile.
    fn tell_rules(&mut self, player: PlayerId) {
        let listing = rules::listing(self.rules.get());
        self.people.tell(player, &listing);
        let held: Vec<&str> = self.mode.holds_off().turned_off().map(Rule::word).collect();
        if !held.is_empty() {
            let held = held.join(" and ");
            let line = format!("A game is being played: {held} are off until it ends.");
            self.people.tell(player, &line);
        }
    }

    /// Makes a player a moderator, or an ordinary player again, and tells everyone.
    ///
    /// # Errors
    /// Fails, with why, if the player is not here, is the host, or already is what was asked.
    pub fn set_moderator(&mut self, player: PlayerId, moderator: bool) -> Result<(), String> {
        self.people.set_moderator(player, moderator)?;
        self.events
            .push(Event::RoleChanged(player, self.people.role_of(player)));
        Ok(())
    }

    /// Makes a player the host and tells everyone; whoever was the host is an ordinary player
    /// again.
    ///
    /// # Errors
    /// Fails, with why, if the player is not here or is the host already.
    pub fn make_host(&mut self, player: PlayerId) -> Result<(), String> {
        let former = self.people.make_host(player)?;
        self.report_host(player, former);
        Ok(())
    }

    /// Says something to everyone from the server's owner, at its console or in the panel.
    pub fn say_as_server(&mut self, text: &Message) {
        self.hear_server(text);
        self.events.push(Self::said_by_server(text));
    }

    /// Shows everyone a line of the server owner's, reporting nothing: for a line said in
    /// every session of a server at once, which is reported once.
    pub fn hear_server(&mut self, text: &Message) {
        self.people
            .announce(&format!("[{SERVER_NAME}] {}", text.as_str()));
    }

    /// What is reported of a line the server's owner said.
    #[must_use]
    pub fn said_by_server(text: &Message) -> Event {
        Event::Chat {
            from: None,
            name: SERVER_NAME.to_owned(),
            text: text.clone(),
        }
    }

    /// Where the player numbered `player` is in the order of joining, if one is here.
    fn joined_of(&self, player: PlayerId) -> Option<u64> {
        let slot = self.players.get(usize::from(player.get()))?;
        slot.as_ref().map(|player| player.joined)
    }

    /// What `take_orders_asked` gives, without who asked: for tests of one session alone,
    /// which has no other sessions for a ban to be checked against.
    #[cfg(test)]
    pub(crate) fn take_orders(&mut self) -> Vec<Command> {
        let asked = self.take_orders_asked().into_iter();
        asked.map(|(order, _)| order).collect()
    }

    /// The orders asked for in the chat since the last call, each with who asked for it if it
    /// was a removal, to be told if it is refused after all; for `Sessions::take_orders`, which
    /// checks a ban against the other sessions before `serve` carries it out. Not a removal of
    /// a player who has left since: whoever has their number now was not meant, and who asked
    /// is told that nobody was removed.
    pub(crate) fn take_orders_asked(&mut self) -> Vec<(Command, Option<PlayerId>)> {
        let mut carried_out = Vec::new();
        for (order, meant) in std::mem::take(&mut self.orders) {
            let (Command::Kick(player) | Command::Ban(player)) = order else {
                carried_out.push((order, None));
                continue;
            };
            match meant {
                Some((joined, actor)) if self.joined_of(player) == Some(joined) => {
                    carried_out.push((order, Some(actor)));
                }
                Some((_, actor)) => self
                    .people
                    .tell(actor, "They left before that; nobody was removed."),
                None => {}
            }
        }
        carried_out
    }

    /// Tells `asker` that their ban of `target` is refused: a ban is the whole server's, and
    /// someone in another game's session plays from that address, whom only the server's
    /// owner may shut out with them.
    pub fn refuse_ban_of_shared_address(&mut self, asker: PlayerId, target: PlayerId) {
        let name = self.people.name_of(target);
        let why = format!(
            "{name} shares an address with another version's player: /kick, or ask the server owner."
        );
        self.people.tell(asker, &why);
    }

    /// Marks where `player`'s Mario is, by the server's own latest state of them, for the
    /// others: on the minimaps of those in their level, and in everyone's chat, which says the
    /// level and area to those elsewhere. At most once in `PING_SHOWN`.
    ///
    /// # Errors
    /// Fails, with a line for the player, if they have no Mario in a level, pinged a moment
    /// ago, or nobody else is in the session, or the game being played keeps their place from
    /// someone.
    fn ping(&mut self, player: PlayerId, now: Instant) -> Result<(), String> {
        self.mode.may_ping(player)?;
        let index = usize::from(player.get());
        let pinger = self.players.get(index).and_then(Option::as_ref);
        let here = pinger
            .and_then(|pinger| pinger.latest)
            .map(|(_, state)| Whereabouts::of(&state));
        let (Some(pinger), Some(here)) = (pinger, here) else {
            return Err("You are in no level now, so there is no place to mark.".to_owned());
        };
        let position = Position::new(here.position)
            .ok_or_else(|| "Your game says no place for you to mark now.".to_owned())?;
        let is_too_soon = pinger
            .pinged_at
            .is_some_and(|at| now.saturating_duration_since(at) < PING_SHOWN);
        if is_too_soon {
            return Err("Wait a moment before marking your place again.".to_owned());
        }
        let ping = Ping {
            from: player,
            id: self.pings_made,
            level: here.level,
            area: here.area,
            position,
        };
        let name = self.people.name_of(player);
        let mut told = Vec::new();
        let mut marked = 0_usize;
        for (other, slot) in self.players.iter_mut().enumerate() {
            let Some(receiver) = slot.as_mut().filter(|_| other != index) else {
                continue;
            };
            // Only a player in the level has a minimap the place can be on; the others, and
            // those at a menu, are told where it is in words.
            let there = receiver
                .latest
                .map(|(_, state)| Whereabouts::of(&state))
                .filter(|there| there.level == here.level);
            let line = match there {
                Some(there) => {
                    receiver.pings.push((ping, PING_SENDS));
                    marked += 1;
                    if there.area == here.area {
                        format!("{name} pinged where they are.")
                    } else {
                        format!(
                            "{name} pinged where they are, in area {} of this level.",
                            here.area
                        )
                    }
                }
                None => format!(
                    "{name} pinged where they are, in level {}, area {}.",
                    here.level, here.area
                ),
            };
            told.extend(Self::id(other).map(|other| (other, line)));
        }
        if told.is_empty() {
            return Err("Nobody else is in the session to see it.".to_owned());
        }
        for (other, line) in &told {
            self.people.tell(*other, line);
        }
        self.pings_made = self.pings_made.wrapping_add(1);
        if let Some(pinger) = self.players.get_mut(index).and_then(Option::as_mut) {
            pinger.pinged_at = Some(now);
        }
        self.people
            .tell(player, &ping_receipt(marked, told.len() - marked));
        Ok(())
    }
}

/// What a player who pinged is told: how many have the place on their minimaps, being in the
/// level, and how many elsewhere were told of it in words.
fn ping_receipt(marked: usize, elsewhere: usize) -> String {
    let players = |count: usize| match count {
        1 => "1 other player".to_owned(),
        count => format!("{count} other players"),
    };
    match (marked, elsewhere) {
        (0, elsewhere) => format!(
            "Nobody else is in this level to see your place on the minimap; {} told where you are.",
            if elsewhere == 1 {
                "1 other player was".to_owned()
            } else {
                format!("{elsewhere} other players were")
            }
        ),
        (marked, 0) => format!(
            "Your place is marked for {} in this level.",
            players(marked)
        ),
        (marked, elsewhere) => format!(
            "Your place is marked for {} in this level, and {} elsewhere told of it.",
            players(marked),
            elsewhere
        ),
    }
}
