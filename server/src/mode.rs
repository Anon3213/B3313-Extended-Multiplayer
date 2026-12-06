//! A game played within a session (`b3313_protocol::Mode`), as its server keeps it: which one
//! runs, what it asks of the session while it does, and what each player's bridge was last
//! sent of it, which goes whole as the rules do.
//!
//! A game is a `Game`: the session tells it each tick who is in the session and where, and of
//! players lost and come back; it says what the chat is to say, and whether it is over. While
//! it runs it may hold rules off (`holds_off`), dress players (`dress`), keep a player's place
//! from another (`shows`), refuse a ping, a color or a hit, let the hits it counts land while
//! hits are turned off (`counts_hit`), and judge a star a player collected (`star_collected`)
//! or a hit that landed (`hit_landed`); each has a default that
//! changes nothing, so a game asks only for what it needs. A mode more is a type that is a
//! `Game`, a command that starts it (`crate::commands`), and a variant of the protocol's `Mode`.
//!
//! Who plays a game is kept by `Entrants`, which follows each player through joining again
//! under another number, and tells their deaths from their states' `Vitals`. What several
//! games share besides is in `shared`.

use crate::rules::Told;
use b3313_protocol::secure::Token;
use b3313_protocol::{
    MAX_MESSAGE_LENGTH, MAX_PHASE_SECONDS, Mode, Outfit, Packet, PlayerId, Rules, Star, Vitals,
    Whereabouts,
};
use std::fmt;
use std::time::{Duration, Instant};

mod shared;
pub(crate) use shared::{
    AWAY_ALLOWED, NOT_LISTED, dress_marked, may_choose_marked, minutes, number_of, seconds,
    seekers_outfit, touching, two_in_a_level,
};
#[cfg(test)]
pub(crate) use shared::{TAG_HEIGHT, TAG_REACH};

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
    /// Their health and deaths, by the same state; none with it.
    pub vitals: Option<Vitals>,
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
    pub player: PlayerId,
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
    /// It counted toward the game, which goes on.
    Counted,
    /// It won the game, which is over and said how.
    Won,
    /// It is the game's star, but the server did not have the player where it was: it did
    /// not count.
    Refused,
}

/// A player back in the session under a new number.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Back {
    pub player: PlayerId,
    /// A token their bridge was given before: the one it showed, or the one the seat kept that
    /// they took back by name.
    pub shown: Token,
    /// The token their bridge was given now.
    pub given: Token,
    /// Whether the session knew them by a seat it kept or by their number still here. Else
    /// the token is all it went by, and only someone out of the session is theirs: a token
    /// kept of someone still here may be one their bridge was given joins ago.
    pub seated: bool,
}

/// Who of a game's entrants is in the session, as the session tells it of players lost and
/// come back.
pub(crate) trait Attendance {
    /// `back` came back: whether they were an entrant.
    fn came_back(&mut self, back: Back) -> bool;

    /// `player`, about to be lost to the session, may come back to it until `until`, as their
    /// bridge said it would be back or went silent: they stay an entrant until then, whether
    /// or not the session keeps them a seat.
    fn awaits(&mut self, player: PlayerId, until: Instant);

    /// `player` is out of the session, for now or for good: whether they were an entrant.
    fn lost(&mut self, player: PlayerId) -> bool;
}

/// A game that ends by its own rules, and says how.
pub(crate) trait Ends {
    type Ending;

    /// Why the game is over at `now`, if it is.
    fn ending(&self, now: Instant) -> Option<Self::Ending>;

    /// Says how the game ended.
    fn finish(&self, ending: &Self::Ending, said: &mut Said);

    /// Whether the game goes on at `now`; if not, it says how it ended.
    fn going(&self, now: Instant, said: &mut Said) -> Going {
        match self.ending(now) {
            Some(ending) => {
                self.finish(&ending, said);
                Going::Over
            }
            None => Going::On,
        }
    }
}

/// A game a session plays.
pub(crate) trait Game: fmt::Debug {
    /// One tick: `roll` is everyone listed in the session now, and `may_come_back` says of a
    /// token whether its player, lost, may still come back to the session by a seat it keeps.
    fn tick(
        &mut self,
        roll: &[Present],
        may_come_back: &dyn Fn(Token) -> bool,
        now: Instant,
        said: &mut Said,
    ) -> Going;

    /// Who plays it, whom the session tells of players lost and come back.
    fn entrants(&mut self) -> &mut dyn Attendance;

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

    /// Whether the game makes something of a hit of `attacker`'s on `target` now, as a
    /// hunter's on a runner costs a life. Such a hit lands while the session's hits are turned
    /// off (`b3313_protocol::Rule::Hits`), so that the game can be played, and no other does;
    /// `allows_hit` still has its say.
    fn counts_hit(&self, attacker: PlayerId, target: PlayerId) -> bool {
        let _ = (attacker, target);
        false
    }

    /// A hit of `attacker`'s landed on `target`, the server having taken it as it takes every
    /// hit (`allows_hit` among its checks): once for each hit, never for one refused.
    fn hit_landed(
        &mut self,
        attacker: PlayerId,
        target: PlayerId,
        now: Instant,
        said: &mut Said,
    ) -> Going {
        let _ = (attacker, target, now, said);
        Going::On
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

    /// Raised whenever the game played, or what its players are told of it, changes.
    pub(crate) const fn version(&self) -> u64 {
        self.version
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
        let going = game.tick(roll, may_come_back, now, said);
        self.follow(going);
    }

    /// Follows what the game being played did: gone if it is over, and sent anew if what its
    /// players are told of it changed.
    fn follow(&mut self, going: Going) {
        if going == Going::Over {
            self.game = None;
            self.version += 1;
            return;
        }
        if let Some(game) = self.game.as_ref()
            && game.version() != self.game_version
        {
            self.game_version = game.version();
            self.version += 1;
        }
    }

    pub(crate) fn came_back(&mut self, back: Back) {
        if let Some(game) = self.game.as_mut() {
            game.entrants().came_back(back);
        }
    }

    pub(crate) fn awaits(&mut self, player: PlayerId, until: Instant) {
        if let Some(game) = self.game.as_mut() {
            game.entrants().awaits(player, until);
        }
    }

    pub(crate) fn lost(&mut self, player: PlayerId) {
        if let Some(game) = self.game.as_mut() {
            game.entrants().lost(player);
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

    pub(crate) fn counts_hit(&self, attacker: PlayerId, target: PlayerId) -> bool {
        let game = self.game.as_ref();
        game.is_some_and(|game| game.counts_hit(attacker, target))
    }

    /// Tells the game being played, if one is, of a hit that landed; it is gone if that ended
    /// it.
    pub(crate) fn hit_landed(
        &mut self,
        attacker: PlayerId,
        target: PlayerId,
        now: Instant,
        said: &mut Said,
    ) {
        let Some(game) = self.game.as_mut() else {
            return;
        };
        let going = game.hit_landed(attacker, target, now, said);
        self.follow(going);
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
        self.follow(if judged == Judged::Won {
            Going::Over
        } else {
            Going::On
        });
        judged
    }
}

/// The most tokens kept for one entrant: each joining again adds one, and their bridge shows
/// the newest.
const TOKENS_KEPT: usize = 4;

/// Someone playing a game: the session's numbers change as players join again, so a player is
/// known by the tokens their bridges were given.
#[derive(Debug)]
pub(crate) struct Entrant<T> {
    tokens: Vec<Token>,
    /// Their number now, or none while they are out of the session and may come back.
    pub player: Option<PlayerId>,
    /// Until when, out of the session, they are waited for with no seat kept for them: the
    /// session keeps none for a player with no name of their own and no role, who comes back
    /// by their token all the same. None while in it, and for one who left for good.
    kept_until: Option<Instant>,
    /// Their name as last listed.
    pub name: String,
    /// Their vitals as last seen, which their next tell their deaths by.
    vitals: Option<Vitals>,
    /// What the game keeps of them.
    pub part: T,
}

impl<T> Entrant<T> {
    /// Whether any token their bridges were given is as `is` asks.
    pub(crate) fn holds_any(&self, is: impl Fn(Token) -> bool) -> bool {
        self.tokens.iter().any(|&token| is(token))
    }
}

/// Everyone playing a game, in the order they entered it.
#[derive(Debug)]
pub(crate) struct Entrants<T> {
    list: Vec<Entrant<T>>,
    /// Raised whenever who the entrants are, or the number one has, changes: a game that
    /// sends players by number sends anew.
    renumbered: u64,
}

impl<T> Default for Entrants<T> {
    fn default() -> Self {
        Self {
            list: Vec::new(),
            renumbered: 0,
        }
    }
}

impl<T> Entrants<T> {
    /// Enters the player `present` with `part`.
    pub(crate) fn enter(&mut self, present: &Present, part: T) {
        self.list.push(Entrant {
            tokens: vec![present.token],
            player: Some(present.player),
            kept_until: None,
            name: present.name.clone(),
            vitals: present.vitals,
            part,
        });
        self.renumbered += 1;
    }

    pub(crate) const fn renumbered(&self) -> u64 {
        self.renumbered
    }

    pub(crate) fn of(&self, player: PlayerId) -> Option<&Entrant<T>> {
        self.list
            .iter()
            .find(|entrant| entrant.player == Some(player))
    }

    pub(crate) fn of_mut(&mut self, player: PlayerId) -> Option<&mut Entrant<T>> {
        let mut entrants = self.list.iter_mut();
        entrants.find(|entrant| entrant.player == Some(player))
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &Entrant<T>> {
        self.list.iter()
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = &mut Entrant<T>> {
        self.list.iter_mut()
    }

    /// How many entrants' parts are as `is` asks.
    pub(crate) fn count(&self, is: impl Fn(&T) -> bool) -> usize {
        self.list.iter().filter(|entrant| is(&entrant.part)).count()
    }

    /// The players now in the session whose parts are as `is` asks.
    pub(crate) fn players(&self, is: impl Fn(&T) -> bool) -> b3313_protocol::PlayerSet {
        (self.list.iter())
            .filter(|entrant| is(&entrant.part))
            .filter_map(|entrant| entrant.player)
            .collect()
    }

    /// Follows the players on `roll`: their names, and their deaths, which are returned with
    /// how many each died since the last tick.
    pub(crate) fn follow(&mut self, roll: &[Present]) -> Vec<(PlayerId, u8)> {
        let mut died = Vec::new();
        for entrant in &mut self.list {
            let Some(player) = entrant.player else {
                continue;
            };
            let Some(present) = roll.iter().find(|present| present.player == player) else {
                continue;
            };
            entrant.name.clone_from(&present.name);
            // A game away keeps its count, and tells its deaths once back.
            let Some(vitals) = present.vitals else {
                continue;
            };
            let deaths = entrant
                .vitals
                .replace(vitals)
                .map_or(0, |before| vitals.deaths_since(before));
            if deaths > 0 {
                died.push((player, deaths));
            }
        }
        died
    }

    /// Takes out, and returns, those out of the session who may not come back to it at `now`:
    /// neither waited for (`Attendance::awaits`) nor holding a seat, by `may_come_back`.
    pub(crate) fn drop_gone(
        &mut self,
        may_come_back: &dyn Fn(Token) -> bool,
        now: Instant,
    ) -> Vec<Entrant<T>> {
        self.drop_gone_by(|entrant| {
            let waited_for = entrant.kept_until.is_some_and(|until| now < until);
            waited_for || entrant.holds_any(may_come_back)
        })
    }

    /// Takes out, and returns, those out of the session of whom `may_come_back` says not.
    pub(crate) fn drop_gone_by(
        &mut self,
        may_come_back: impl Fn(&Entrant<T>) -> bool,
    ) -> Vec<Entrant<T>> {
        let is_gone = |entrant: &Entrant<T>| entrant.player.is_none() && !may_come_back(entrant);
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.list)
            .into_iter()
            .partition(|entrant| is_gone(entrant));
        self.list = kept;
        if !gone.is_empty() {
            self.renumbered += 1;
        }
        gone
    }

    /// Those on `roll` who are not entrants yet.
    pub(crate) fn newcomers<'r>(&self, roll: &'r [Present]) -> Vec<&'r Present> {
        let known = |present: &&Present| self.of(present.player).is_some();
        roll.iter().filter(|present| !known(present)).collect()
    }
}

impl<T> Attendance for Entrants<T> {
    fn came_back(&mut self, back: Back) -> bool {
        let found = (self.list.iter()).position(|entrant| entrant.tokens.contains(&back.shown));
        let Some(at) = found else {
            return false;
        };
        if !back.seated
            && self
                .list
                .get(at)
                .is_some_and(|entrant| entrant.player.is_some())
        {
            return false;
        }
        // An introduction that came late, after the session listed the player under a name
        // of its own, may find them entered already as a newcomer: that entry is this same
        // connection's, and goes, so that one number is never two entrants'.
        let is_newcomer_entry =
            |index: usize, entrant: &Entrant<T>| index != at && entrant.player == Some(back.player);
        let before = (self.list.iter().take(at).enumerate())
            .filter(|&(index, entrant)| is_newcomer_entry(index, entrant))
            .count();
        let mut index = 0;
        self.list.retain(|entrant| {
            let keep = !is_newcomer_entry(index, entrant);
            index += 1;
            keep
        });
        let Some(entrant) = self.list.get_mut(at.saturating_sub(before)) else {
            return false;
        };
        entrant.player = Some(back.player);
        entrant.kept_until = None;
        if entrant.tokens.len() >= TOKENS_KEPT {
            entrant.tokens.remove(0);
        }
        entrant.tokens.push(back.given);
        self.renumbered += 1;
        true
    }

    fn awaits(&mut self, player: PlayerId, until: Instant) {
        if let Some(entrant) = self.of_mut(player) {
            entrant.kept_until = Some(until);
        }
    }

    fn lost(&mut self, player: PlayerId) -> bool {
        // Every entrant of that number, should two ever have it: one left holding it would be
        // whoever takes the number next.
        let mut was = false;
        for entrant in (self.list.iter_mut()).filter(|entrant| entrant.player == Some(player)) {
            entrant.player = None;
            was = true;
        }
        if was {
            self.renumbered += 1;
        }
        was
    }
}

/// The time left until `until` at `now` as a bridge is sent it: whole seconds, any part of one
/// counted as one, and no more than a bridge is told.
pub(crate) fn seconds_left(until: Instant, now: Instant) -> u16 {
    let left = seconds_up(until.saturating_duration_since(now));
    u16::try_from(left)
        .unwrap_or(MAX_PHASE_SECONDS)
        .min(MAX_PHASE_SECONDS)
}

/// `line` if the chat holds it whole, else the lines `or` makes: as a line naming players,
/// which may be many and long, in place of the lines `packed` makes of their names.
pub(crate) fn fitting(line: String, or: impl FnOnce() -> Vec<String>) -> Vec<String> {
    if line.len() <= MAX_MESSAGE_LENGTH {
        vec![line]
    } else {
        or()
    }
}

/// `count` of the numbers below `of`, all different, chosen by `random`, in the order chosen;
/// all of them if there are no more.
pub(crate) fn choose(random: u64, of: usize, count: usize) -> Vec<usize> {
    let mut left: Vec<usize> = (0..of).collect();
    let mut state = random;
    let mut chosen = Vec::new();
    while chosen.len() < count && !left.is_empty() {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let length = u64::try_from(left.len()).unwrap_or(u64::MAX);
        let index = usize::try_from(mixed(state) % length).unwrap_or(0);
        // Below the length, as the remainder of a division by it.
        chosen.push(left.swap_remove(index));
    }
    chosen
}

/// The `SplitMix64` generator's mixing of one number into another: enough to spread one random number into
/// several choices, with no crate for it.
const fn mixed(state: u64) -> u64 {
    let mut z = state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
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

/// Names as the chat lists a few: `Mario`, `Mario and Luigi`, `Mario, Luigi and Peach`.
pub(crate) fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod long_names;
#[cfg(test)]
pub(crate) mod table;

#[cfg(test)]
mod tests {
    use super::{choose, listed, packed};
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

    #[test]
    fn a_few_names_are_listed_with_and_before_the_last() {
        let names = |list: &[&str]| -> Vec<String> { list.iter().map(|&n| n.to_owned()).collect() };
        assert_eq!(listed(&names(&[])), "");
        assert_eq!(listed(&names(&["Mario"])), "Mario");
        assert_eq!(listed(&names(&["Mario", "Luigi"])), "Mario and Luigi");
        assert_eq!(
            listed(&names(&["Mario", "Luigi", "Peach"])),
            "Mario, Luigi and Peach"
        );
    }

    /// Each number is chosen at most once, never one out of range, and every number is chosen
    /// sometime: different random numbers choose differently.
    #[test]
    fn choosing_takes_different_numbers_in_range_and_each_sometime() {
        let mut seen = [false; 5];
        for random in 0..64_u64 {
            let chosen = choose(random.wrapping_mul(0x1234_5678_9ABC), 5, 3);
            assert_eq!(chosen.len(), 3);
            for &number in &chosen {
                assert!(number < 5);
                assert_eq!(chosen.iter().filter(|&&n| n == number).count(), 1);
                if let Some(slot) = seen.get_mut(number) {
                    *slot = true;
                }
            }
        }
        assert_eq!(seen, [true; 5]);
        assert_eq!(choose(7, 2, 5).len(), 2, "no more than there are");
        assert_eq!(choose(7, 0, 1), Vec::<usize>::new());
    }
}
