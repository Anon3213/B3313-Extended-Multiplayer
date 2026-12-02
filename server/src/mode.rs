//! A game played within a session (`b3313_protocol::Mode`), as its server keeps it: which one
//! runs, what it asks of the session while it does, and what each player's bridge was last
//! sent of it, which goes whole as the rules do.
//!
//! A game is a `Game`: the session tells it each tick who is in the session and where, and of
//! players lost and come back; it says what the chat is to say, and whether it is over. While
//! it runs it may hold rules off (`holds_off`), dress players (`dress`), keep a player's place
//! from another (`shows`), refuse a ping, a color or a hit, and judge a star a player
//! collected (`star_collected`); each has a default that changes nothing, so a game asks only
//! for what it needs. A mode more is a type that is a `Game`, a command that starts it
//! (`crate::commands`), and a variant of the protocol's `Mode`.

use crate::rules::Told;
use b3313_protocol::secure::Token;
use b3313_protocol::{Mode, Outfit, Packet, PlayerId, Rules, Star, Whereabouts};
use std::fmt;
use std::time::{Duration, Instant};

/// A player in the session as a game is told of them each tick: only those listed, with a name.
#[derive(Clone, Debug)]
pub(crate) struct Present {
    pub player: PlayerId,
    pub name: String,
    /// The token the player's bridge was given as they joined: whoever comes back showing it
    /// is them.
    pub token: Token,
    /// Where their Mario is, by the server's own latest state of them; none while their game
    /// has none to show, at a menu or stopped.
    pub whereabouts: Option<Whereabouts>,
}

/// What a game has the session say in the chat: to everyone, and to one player.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Said {
    pub everyone: Vec<String>,
    pub to: Vec<(PlayerId, String)>,
}

impl Said {
    pub(crate) fn all(&mut self, line: impl Into<String>) {
        self.everyone.push(line.into());
    }

    pub(crate) fn one(&mut self, player: PlayerId, line: impl Into<String>) {
        self.to.push((player, line.into()));
    }
}

/// Whether a game goes on after a tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Going {
    On,
    /// It ended by its own rules, and said how.
    Over,
}

/// A player's word, through their bridge, that their Mario collected a star; and where the
/// server's own latest state of them, which came within a second, has them.
#[derive(Debug)]
pub(crate) struct Collected<'a> {
    /// The player's name, as the chat says it.
    pub name: String,
    pub star: &'a Star,
    pub at: Whereabouts,
}

/// What a game made of a star collected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Judged {
    /// Nothing: it is no star the game is about.
    Nothing,
    /// It won the game, which is over and said how.
    Won,
    /// It is the game's star, but the server did not have the player where it was: it did
    /// not count.
    Refused,
}

/// A game a session plays.
pub(crate) trait Game: fmt::Debug {
    /// One tick: `roll` is everyone listed in the session now, and `may_come_back` says of a
    /// token whether its player, lost, may still come back to the session.
    fn tick(
        &mut self,
        roll: &[Present],
        may_come_back: &dyn Fn(Token) -> bool,
        now: Instant,
        said: &mut Said,
    ) -> Going;

    /// The player whose bridge was given `shown` is back as `player`, given `given` now.
    fn came_back(&mut self, player: PlayerId, shown: Token, given: Token);

    /// `player` is out of the session, for now or for good: `tick` asks which.
    fn lost(&mut self, player: PlayerId);

    /// Ends the game before its time, as `by` asked, and says how it stood.
    fn stop(&mut self, by: &str, now: Instant, said: &mut Said);

    /// The game as the players' bridges are sent it at `now`.
    fn told(&self, now: Instant) -> Mode;

    /// Raised whenever what `told` says changes but for the time left, which goes with each
    /// sending and is no reason to send.
    fn version(&self) -> u64;

    /// The rules held off while the game runs, as `Rules` with them turned off.
    fn holds_off(&self) -> Rules {
        Rules::ALLOWED
    }

    /// Whether `receiver` may be sent where `other` is, the two being in the same level and
    /// area or not as `same_place` says. Where not, the server sends a state that places
    /// `other` nowhere.
    fn shows(&self, receiver: PlayerId, other: PlayerId, same_place: bool) -> bool {
        let _ = (receiver, other, same_place);
        true
    }

    /// What `player` is to wear over `own` while the game runs, if not their own; `others`
    /// are the other players' own outfits.
    fn dress(&self, player: PlayerId, own: Outfit, others: &[Outfit]) -> Option<Outfit> {
        let _ = (player, own, others);
        None
    }

    /// Whether `player` may mark their place for the others.
    ///
    /// # Errors
    /// Fails, with a line for the player, if the game keeps their place from someone.
    fn may_ping(&self, player: PlayerId) -> Result<(), String> {
        let _ = player;
        Ok(())
    }

    /// Whether `player` may choose `outfit` as their own now, and what they are to be told of
    /// it if the game has them wear another meanwhile.
    ///
    /// # Errors
    /// Fails, with a line for the player, if the game keeps that outfit for others.
    fn may_choose(&self, player: PlayerId, outfit: Outfit) -> Result<Option<String>, String> {
        let _ = (player, outfit);
        Ok(None)
    }

    /// Whether a hit of `attacker`'s on `target` may land now.
    fn allows_hit(&self, attacker: PlayerId, target: PlayerId) -> bool {
        let _ = (attacker, target);
        true
    }

    /// A player collected a star, and what the game makes of it; what it says goes into
    /// `said`.
    fn star_collected(
        &mut self,
        collected: &Collected<'_>,
        now: Instant,
        said: &mut Said,
    ) -> Judged {
        let _ = (collected, now, said);
        Judged::Nothing
    }
}

/// The game a session plays, if any, and a number raised whenever what its players are sent of
/// it changes.
#[derive(Debug)]
pub(crate) struct SessionMode {
    game: Option<Box<dyn Game>>,
    version: u64,
    /// The game's own version as last seen, which moves `version` on when it moves.
    game_version: u64,
}

impl Default for SessionMode {
    fn default() -> Self {
        // From 1, so that every player is sent that nothing is played, as the rules go.
        Self {
            game: None,
            version: 1,
            game_version: 0,
        }
    }
}

impl SessionMode {
    pub(crate) fn is_playing(&self) -> bool {
        self.game.is_some()
    }

    /// Whether a game may be started now.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, if a game is played already.
    pub(crate) fn may_start(&self) -> Result<(), String> {
        match self.game {
            Some(_) => Err("A game is being played: /endgame ends it first.".to_owned()),
            None => Ok(()),
        }
    }

    /// Plays `game` from now on.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, if a game is played already.
    pub(crate) fn start(&mut self, game: Box<dyn Game>) -> Result<(), String> {
        self.may_start()?;
        self.game_version = game.version();
        self.game = Some(game);
        self.version += 1;
        Ok(())
    }

    /// Ends the game being played as `by` asked, and has it say how it stood.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, if no game is.
    pub(crate) fn stop(&mut self, by: &str, now: Instant, said: &mut Said) -> Result<(), String> {
        let mut game = self
            .game
            .take()
            .ok_or_else(|| "No game is being played.".to_owned())?;
        game.stop(by, now, said);
        self.version += 1;
        Ok(())
    }

    /// One tick of the game being played, if one is; it is gone once it says it is over.
    pub(crate) fn tick(
        &mut self,
        roll: &[Present],
        may_come_back: &dyn Fn(Token) -> bool,
        now: Instant,
        said: &mut Said,
    ) {
        let Some(game) = self.game.as_mut() else {
            return;
        };
        if game.tick(roll, may_come_back, now, said) == Going::Over {
            self.game = None;
            self.version += 1;
            return;
        }
        if game.version() != self.game_version {
            self.game_version = game.version();
            self.version += 1;
        }
    }

    pub(crate) fn came_back(&mut self, player: PlayerId, shown: Token, given: Token) {
        if let Some(game) = self.game.as_mut() {
            game.came_back(player, shown, given);
        }
    }

    pub(crate) fn lost(&mut self, player: PlayerId) {
        if let Some(game) = self.game.as_mut() {
            game.lost(player);
        }
    }

    /// What the player `told` is to be sent of the game now, if they are due it: when it
    /// changes, a few times after, and on `quiet_resend` ticks, as the rules go.
    pub(crate) fn packet_due(
        &self,
        told: &mut Told,
        (resend, quiet_resend): (bool, bool),
        now: Instant,
    ) -> Option<Packet> {
        let due = told.is_due(self.version, resend, quiet_resend);
        due.then(|| Packet::Mode(self.game.as_ref().map(|game| game.told(now))))
    }

    pub(crate) fn holds_off(&self) -> Rules {
        self.game
            .as_ref()
            .map_or(Rules::ALLOWED, |game| game.holds_off())
    }

    pub(crate) fn shows(&self, receiver: PlayerId, other: PlayerId, same_place: bool) -> bool {
        let game = self.game.as_ref();
        game.is_none_or(|game| game.shows(receiver, other, same_place))
    }

    pub(crate) fn dress(&self, player: PlayerId, own: Outfit, others: &[Outfit]) -> Option<Outfit> {
        self.game.as_ref()?.dress(player, own, others)
    }

    /// # Errors
    /// Fails as `Game::may_ping` does.
    pub(crate) fn may_ping(&self, player: PlayerId) -> Result<(), String> {
        self.game
            .as_ref()
            .map_or(Ok(()), |game| game.may_ping(player))
    }

    /// # Errors
    /// Fails as `Game::may_choose` does.
    pub(crate) fn may_choose(
        &self,
        player: PlayerId,
        outfit: Outfit,
    ) -> Result<Option<String>, String> {
        let game = self.game.as_ref();
        game.map_or(Ok(None), |game| game.may_choose(player, outfit))
    }

    pub(crate) fn allows_hit(&self, attacker: PlayerId, target: PlayerId) -> bool {
        let game = self.game.as_ref();
        game.is_none_or(|game| game.allows_hit(attacker, target))
    }

    /// Tells the game being played, if one is, of a star collected; it is gone once the star
    /// wins it.
    pub(crate) fn star_collected(
        &mut self,
        collected: &Collected<'_>,
        now: Instant,
        said: &mut Said,
    ) -> Judged {
        let Some(game) = self.game.as_mut() else {
            return Judged::Nothing;
        };
        let judged = game.star_collected(collected, now, said);
        if judged == Judged::Won {
            self.game = None;
            self.version += 1;
        }
        judged
    }
}

/// A span of a game as the chat says it, as `1:05`.
pub(crate) fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// Whole seconds of `time`, any part of one counted as one.
pub(crate) fn seconds_up(time: Duration) -> u64 {
    time.as_secs() + u64::from(time.subsec_nanos() > 0)
}

/// Words and their items in as few lines of the chat as hold them: `lead` before the first,
/// the items after it with commas between, and a full stop after the last.
pub(crate) fn packed(lead: &str, items: &[String]) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = lead.to_owned();
    let mut first = true;
    for item in items {
        let separator = if first { " " } else { ", " };
        if !first
            && line.len() + separator.len() + item.len() + 1 > b3313_protocol::MAX_MESSAGE_LENGTH
        {
            line.push(',');
            lines.push(std::mem::take(&mut line));
            line.clone_from(item);
        } else {
            line.push_str(separator);
            line.push_str(item);
        }
        first = false;
    }
    line.push('.');
    lines.push(line);
    lines
}

#[cfg(test)]
mod tests {
    use super::packed;
    use b3313_protocol::MAX_MESSAGE_LENGTH;

    #[test]
    fn items_are_packed_into_lines_of_the_chat_with_none_cut() {
        assert_eq!(packed("Lasted:", &["Peach".to_owned()]), ["Lasted: Peach."]);
        let many: Vec<String> = (0..16)
            .map(|number| format!("Player number {number:02}"))
            .collect();
        let lines = packed("Found, in order:", &many);
        assert!(lines.len() > 1, "{lines:?}");
        assert!(
            lines.iter().all(|line| line.len() <= MAX_MESSAGE_LENGTH),
            "{lines:?}"
        );
        let joined = lines.join(" ");
        for item in &many {
            assert!(joined.contains(item.as_str()), "{item}");
        }
        assert!(joined.ends_with("Player number 15."));
    }
}
