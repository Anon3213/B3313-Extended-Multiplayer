//! A session's timer, and the stars each player collected since it was last reset: a run, as a
//! speedrun is timed, which every player's game shows in its list of players
//! (`b3313_protocol::Timer`, sent whole as the rules are).
//!
//! The timer begins as the first player joins a session nobody has been in for longer than a
//! bridge goes on trying to join again, so a lone player whose connection dropped comes back to
//! the run they left. The host, or the server's owner, starts, stops and resets it; anyone may
//! ask what it reads. A star counts for whoever collected it while the timer runs, once for each
//! player, and only once the session took it (`Session::take_star`): a star had before counts
//! too, as a run's stars are those its players reached, whoever reached them first. A game
//! played within the session leaves the timer alone: each keeps its own clock in the chat, and
//! the host resets the timer as a game begins if they want the two together.

use crate::mode::{self, Attendance as _, Back, Entrants, Present};
use crate::rules::Told;
use crate::stars::MOST_STARS;
use b3313_protocol::secure::Token;
use b3313_protocol::{PlayerId, REJOIN_WINDOW, SESSION_SIZE, Star, Timer, clock};
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// What `/timer`, or the console's `timer`, asks of the session's timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// Say what it reads, and the stars each player collected since it was reset: anyone may.
    Tell,
    /// Count on from where it stopped.
    Start,
    /// Stop counting, and counting stars, until started again.
    Stop,
    /// Count from nothing again, from now, and everyone's stars from none.
    Reset,
}

impl Order {
    /// Reads what follows the command's word: nothing, `start`, `stop` or `reset`.
    ///
    /// # Errors
    /// Fails, with a line for whoever typed it, on anything else.
    pub fn parse(words: &str) -> Result<Self, String> {
        match words.trim().to_ascii_lowercase().as_str() {
            "" => Ok(Self::Tell),
            "start" => Ok(Self::Start),
            "stop" => Ok(Self::Stop),
            "reset" => Ok(Self::Reset),
            _ => Err(
                "The timer takes start, stop or reset, or nothing to say what it reads.".to_owned(),
            ),
        }
    }

    /// The order as the console's owner types it, as `timer stop`.
    #[must_use]
    pub fn as_typed(self) -> String {
        let word = match self {
            Self::Tell => return "timer".to_owned(),
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Reset => "reset",
        };
        format!("timer {word}")
    }
}

/// A star as the timer counts it for a player: its level, area and behavior parameters, which
/// tell an area's stars apart.
type StarKey = (i16, u8, u32);

/// What the timer keeps of a player: the stars they collected in this run, at most as many as
/// the session's record of stars holds, and since when they have been out of the session.
#[derive(Debug, Default)]
struct Run {
    stars: HashSet<StarKey>,
    out_since: Option<Instant>,
}

/// The session's timer, and who collected which stars since it was last reset.
#[derive(Debug)]
pub(crate) struct SessionTimer {
    /// What it had counted when it was last started or stopped.
    counted: Duration,
    /// When it was last started, while it runs.
    since: Option<Instant>,
    /// Each player who collected a star in this run, and which, followed through joining again.
    collectors: Entrants<Run>,
    /// Since when nobody has been in the session; none while someone is, and before anyone
    /// joined, which `begun` tells apart.
    empty_since: Option<Instant>,
    begun: bool,
    /// Raised whenever what the players are sent changes but for the time, which goes with
    /// each sending and is no reason to send.
    version: u64,
}

impl Default for SessionTimer {
    fn default() -> Self {
        // From 1, so that every player is sent it, as the rules go.
        Self {
            counted: Duration::ZERO,
            since: None,
            collectors: Entrants::default(),
            empty_since: None,
            begun: false,
            version: 1,
        }
    }
}

impl SessionTimer {
    /// What it reads at `now`.
    pub(crate) fn reads(&self, now: Instant) -> Duration {
        let running = self.since.map(|since| now.saturating_duration_since(since));
        self.counted + running.unwrap_or_default()
    }

    pub(crate) const fn is_running(&self) -> bool {
        self.since.is_some()
    }

    /// A player joined, the first in the session if `first`: a session nobody has been in
    /// for longer than a lost player is still trying to join it again begins a run.
    pub(crate) fn joined(&mut self, first: bool, now: Instant) {
        let is_over = |left: Instant| now.saturating_duration_since(left) > REJOIN_WINDOW;
        if first && (!self.begun || self.empty_since.is_some_and(is_over)) {
            self.reset(now);
        }
        self.begun = true;
        self.empty_since = None;
    }

    /// Nobody is in the session at `now`: since then, if nobody was a moment ago either.
    pub(crate) fn emptied(&mut self, now: Instant) {
        self.empty_since.get_or_insert(now);
    }

    /// Counts from nothing, from `now`, and every player's stars from none.
    pub(crate) fn reset(&mut self, now: Instant) {
        self.counted = Duration::ZERO;
        self.since = Some(now);
        self.collectors = Entrants::default();
        self.version += 1;
    }

    /// Counts on from where it stopped.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, if it runs already.
    pub(crate) fn start(&mut self, now: Instant) -> Result<(), String> {
        if self.is_running() {
            return Err("The timer is running already.".to_owned());
        }
        self.since = Some(now);
        self.version += 1;
        Ok(())
    }

    /// Stops counting, the time and the stars alike.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, if it is stopped already.
    pub(crate) fn stop(&mut self, now: Instant) -> Result<(), String> {
        if !self.is_running() {
            return Err("The timer is stopped already.".to_owned());
        }
        self.counted = self.reads(now);
        self.since = None;
        self.version += 1;
        Ok(())
    }

    /// `collector` collected `star`, and the session took it into its record of stars:
    /// whether it counted, as one they had not collected since the reset, while the timer
    /// runs. A player's count goes no higher than the record holds stars, which a bridge
    /// reporting stars that are not there could otherwise raise without end.
    pub(crate) fn star_collected(&mut self, collector: &Present, star: &Star) -> bool {
        if !self.is_running() {
            return false;
        }
        let key = (star.level, star.area, star.parameters);
        if self.collectors.of(collector.player).is_none() {
            self.collectors.enter(collector, Run::default());
        }
        let Some(entrant) = self.collectors.of_mut(collector.player) else {
            return false;
        };
        let stars = &mut entrant.part.stars;
        if stars.len() >= MOST_STARS || !stars.insert(key) {
            return false;
        }
        self.version += 1;
        true
    }

    /// `back` came back: their stars are theirs again. With no seat the session kept for them,
    /// as for one who never chose a name, only if they are out of the session, so the token is
    /// nobody's here.
    pub(crate) fn came_back(&mut self, back: Back) {
        if self.collectors.came_back(back) {
            self.version += 1;
        }
    }

    /// `player` is out of the session, for now or for good.
    pub(crate) fn lost(&mut self, player: PlayerId) {
        if self.collectors.lost(player) {
            self.version += 1;
        }
    }

    /// Follows who is out of the session at `now`, and forgets the stars of those out of it
    /// for longer than `kept_for` whose seat, by `has_seat`, the session keeps no longer
    /// either. The session keeps no seat for a player with no name of their own and no role,
    /// and they come back to their stars by their token all the same.
    pub(crate) fn turn(
        &mut self,
        now: Instant,
        kept_for: Duration,
        has_seat: &dyn Fn(Token) -> bool,
    ) {
        for entrant in self.collectors.iter_mut() {
            let out_since = entrant.part.out_since;
            entrant.part.out_since = entrant.player.is_none().then(|| out_since.unwrap_or(now));
        }
        let is_recent = |since: Instant| now.saturating_duration_since(since) <= kept_for;
        self.collectors.drop_gone_by(|entrant| {
            entrant.part.out_since.is_some_and(is_recent) || entrant.holds_any(has_seat)
        });
    }

    /// The stars `player` collected in this run.
    fn stars_of(&self, player: PlayerId) -> usize {
        self.collectors
            .of(player)
            .map_or(0, |entrant| entrant.part.stars.len())
    }

    /// The timer as the players' bridges are sent it at `now`.
    pub(crate) fn told(&self, now: Instant) -> Timer {
        let mut stars = [0; SESSION_SIZE];
        for (number, count) in stars.iter_mut().enumerate() {
            let player = u8::try_from(number).ok().and_then(PlayerId::new);
            let collected = player.map_or(0, |player| self.stars_of(player));
            *count = u16::try_from(collected).unwrap_or(u16::MAX);
        }
        Timer {
            running: self.is_running(),
            counted: self.reads(now),
            stars,
        }
    }

    /// What the player `told` is to be sent of the timer now, if they are due it: when it
    /// changes, a few times after, and on `quiet_resend` ticks, as the rules go.
    pub(crate) fn packet_due(
        &self,
        told: &mut Told,
        (resend, quiet_resend): (bool, bool),
        now: Instant,
    ) -> Option<b3313_protocol::Packet> {
        let due = told.is_due(self.version, resend, quiet_resend);
        due.then(|| b3313_protocol::Packet::Timer(self.told(now)))
    }

    /// What `/timer` says: what it reads, whether it runs, and the stars of each player in the
    /// session who collected any since the reset, the most first, named by `name_of`.
    pub(crate) fn reading(
        &self,
        now: Instant,
        name_of: impl Fn(PlayerId) -> String,
    ) -> Vec<String> {
        let standing = if self.is_running() {
            "running"
        } else {
            "stopped"
        };
        let mut lines = vec![format!(
            "The timer reads {}, {standing}.",
            clock(self.reads(now))
        )];
        let mut counted: Vec<(PlayerId, usize)> = (self.collectors.iter())
            .filter_map(|entrant| Some((entrant.player?, entrant.part.stars.len())))
            .filter(|&(_, stars)| stars > 0)
            .collect();
        counted.sort_by_key(|&(player, stars)| (std::cmp::Reverse(stars), player.get()));
        if counted.is_empty() {
            lines.push("Nobody collected a star since it was reset.".to_owned());
        } else {
            let each: Vec<String> = (counted.iter())
                .map(|&(player, stars)| format!("{} {stars}", name_of(player)))
                .collect();
            lines.extend(mode::packed("Stars since it was reset:", &each));
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::{Order, SessionTimer};
    use crate::mode::{Back, Present};
    use crate::rules::Told;
    use crate::stars::MOST_STARS;
    use b3313_protocol::secure::Token;
    use b3313_protocol::{Packet, PlayerId, Position, REJOIN_WINDOW, Star};
    use std::time::{Duration, Instant};

    fn id(number: u8) -> PlayerId {
        PlayerId::new(number).unwrap_or_else(|| unreachable!("a player's number"))
    }

    fn token() -> Token {
        Token::generate().unwrap_or_else(|_| unreachable!("the system gives random numbers"))
    }

    fn present(number: u8, token: Token) -> Present {
        Present {
            player: id(number),
            name: format!("Player {number}"),
            token,
            whereabouts: None,
            vitals: None,
        }
    }

    fn star(parameters: u32) -> Star {
        Star {
            level: 9,
            area: 1,
            parameters,
            position: Position::new([0.0, 0.0, 0.0]).unwrap_or_else(|| unreachable!("a place")),
        }
    }

    /// The player whose bridge was given `shown` back as player `number`, by a seat the
    /// session kept for them or not.
    fn back(number: u8, shown: Token, seated: bool) -> Back {
        Back {
            player: id(number),
            shown,
            given: token(),
            seated,
        }
    }

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn orders_are_read_in_any_case_and_nothing_else_is_one() {
        assert_eq!(Order::parse(""), Ok(Order::Tell));
        assert_eq!(Order::parse(" START "), Ok(Order::Start));
        assert_eq!(Order::parse("stop"), Ok(Order::Stop));
        assert_eq!(Order::parse("Reset"), Ok(Order::Reset));
        assert!(Order::parse("pause").is_err_and(|why| why.contains("start, stop or reset")));
    }

    /// It runs from the first join, stops and starts where it stopped, and a reset counts from
    /// nothing again; asking for what it is already is refused.
    #[test]
    fn the_timer_runs_from_the_first_join_and_stops_starts_and_resets_as_asked() {
        let start = Instant::now();
        let mut timer = SessionTimer::default();
        assert!(!timer.is_running(), "nobody has joined");
        timer.joined(true, start);
        assert_eq!(timer.reads(start + 5 * SECOND), 5 * SECOND);
        assert!(
            timer
                .start(start)
                .is_err_and(|why| why.contains("running already"))
        );
        assert_eq!(timer.stop(start + 10 * SECOND), Ok(()));
        assert_eq!(timer.reads(start + 60 * SECOND), 10 * SECOND, "stopped");
        assert!(
            timer
                .stop(start)
                .is_err_and(|why| why.contains("stopped already"))
        );
        assert_eq!(timer.start(start + 60 * SECOND), Ok(()));
        assert_eq!(timer.reads(start + 65 * SECOND), 15 * SECOND);
        timer.reset(start + 70 * SECOND);
        assert_eq!(timer.reads(start + 72 * SECOND), 2 * SECOND);
        assert!(timer.is_running(), "a reset runs from nothing");
    }

    /// A session left empty goes on with its run for whoever comes back within the time a
    /// bridge tries to join again, and begins another for whoever comes after.
    #[test]
    fn a_session_left_empty_keeps_its_run_only_while_its_players_may_come_back() {
        let start = Instant::now();
        let mut timer = SessionTimer::default();
        timer.joined(true, start);
        timer.emptied(start + 10 * SECOND);
        timer.joined(true, start + 20 * SECOND);
        assert_eq!(
            timer.reads(start + 30 * SECOND),
            30 * SECOND,
            "the run went on"
        );
        timer.joined(false, start + 30 * SECOND);
        timer.emptied(start + 40 * SECOND);
        let later = start + 41 * SECOND + REJOIN_WINDOW;
        timer.joined(true, later);
        assert_eq!(timer.reads(later + SECOND), SECOND, "a new run");
    }

    /// Each star counts once for each player who collects it, and only while the timer runs;
    /// a player who joins again under another number keeps theirs, and a reset clears all.
    #[test]
    fn each_star_counts_once_a_player_while_the_timer_runs_and_follows_them_back() {
        let start = Instant::now();
        let mut timer = SessionTimer::default();
        timer.joined(true, start);
        let marios = token();
        let mario = present(0, marios);
        let luigi = present(1, token());
        assert!(timer.star_collected(&mario, &star(1)));
        assert!(
            !timer.star_collected(&mario, &star(1)),
            "the same star again"
        );
        assert!(
            timer.star_collected(&luigi, &star(1)),
            "another player's own"
        );
        assert!(timer.star_collected(&mario, &star(2)));
        let told = timer.told(start);
        assert_eq!(told.stars.get(..3), Some(&[2, 1, 0][..]));
        assert!(told.running);
        // Stopped, nothing counts.
        assert_eq!(timer.stop(start + SECOND), Ok(()));
        assert!(!timer.star_collected(&luigi, &star(3)));
        assert_eq!(timer.start(start + 2 * SECOND), Ok(()));
        // Mario joins again as player 5: his stars are his there, and none are left at 0.
        timer.lost(id(0));
        assert_eq!(timer.told(start).stars.first(), Some(&0));
        timer.came_back(back(5, marios, true));
        let told = timer.told(start);
        assert_eq!(
            (told.stars.first(), told.stars.get(5)),
            (Some(&0), Some(&2))
        );
        let lines = timer.reading(start + 2 * SECOND, |player| format!("P{}", player.get()));
        assert_eq!(
            lines,
            [
                "The timer reads 0:01, running.",
                "Stars since it was reset: P5 2, P1 1."
            ]
        );
        timer.reset(start + 3 * SECOND);
        assert_eq!(timer.told(start).stars, [0; b3313_protocol::SESSION_SIZE]);
        let lines = timer.reading(start + 3 * SECOND, |_| String::new());
        assert_eq!(
            lines.get(1).map(String::as_str),
            Some("Nobody collected a star since it was reset.")
        );
    }

    /// Through the session: each player's stars reach everyone's bridge, a star the session
    /// refused counts for nobody, anyone may ask what the timer reads, only the host changes
    /// it, and a player who joins again keeps their stars.
    #[test]
    fn a_sessions_players_are_told_the_timer_and_each_others_stars() {
        use crate::mode::table::{HOME, Table, at, contains, star};
        let mut table = Table::new(&["Mario", "Luigi"]);
        let place = [300.0, 0.0, 300.0];
        let first = star(HOME, 1, place);
        table.collect(0, at(HOME, place), first);
        table.collect(1, at(HOME, place), first);
        table.collect(1, at(HOME, place), first);
        // Far from where its bridge says the star was: refused.
        table.collect(0, at(HOME, [5000.0, 0.0, 5000.0]), star(HOME, 2, place));
        let told = |table: &Table, port| table.timers.get(&port).map(|timer| timer.stars);
        let counts = told(&table, 1).map(|stars| (stars[0], stars[1]));
        assert_eq!(counts, Some((1, 1)), "each counts the star once");
        assert!(table.timers.get(&0).is_some_and(|timer| timer.running));

        table.say(1, "/timer stop");
        assert!(contains(&table.heard(1), "Only the host"));
        table.say(1, "/timer");
        let said = table.heard(1);
        assert!(contains(&said, "running."), "{said:?}");
        // As many each: by number.
        assert!(
            contains(&said, "Stars since it was reset: Mario 1, Luigi 1."),
            "{said:?}"
        );

        table.say(0, "/timer stop");
        assert!(contains(&table.heard(1), "Mario stopped the timer at"));
        assert!(table.timers.get(&1).is_some_and(|timer| !timer.running));
        table.collect(0, at(HOME, place), star(HOME, 3, place));
        assert_eq!(told(&table, 1).map(|stars| stars[0]), Some(1), "stopped");
        table.say(0, "/timer stop");
        assert!(contains(&table.heard(0), "stopped already"));
        table.say(0, "/timer start");
        assert!(contains(&table.heard(1), "Mario started the timer at"));

        // Luigi joins again, as player 2: his star is his there.
        let token = table.tokens.get(&1).copied();
        table.leave(1, true);
        table.pass(Duration::from_secs(3));
        table.join_as(2, "Luigi", (None, token));
        table.settle();
        let number = table
            .number_of("Luigi")
            .map(|player| usize::from(player.get()));
        let luigis = number.and_then(|number| told(&table, 0)?.get(number).copied());
        assert_eq!(luigis, Some(1));

        table.say(0, "/timer reset");
        assert!(contains(&table.heard(2), "Mario reset the timer"));
        assert_eq!(told(&table, 0), Some([0; b3313_protocol::SESSION_SIZE]));
    }

    /// A star the session's record of stars did not take counts for nobody, so a bridge
    /// reporting more stars in an area than the record holds counts no more than it keeps.
    #[test]
    fn only_stars_the_record_took_count() {
        use crate::mode::table::{HOME, Table, at, star};
        let mut table = Table::new(&["Mario"]);
        let place = [300.0, 0.0, 300.0];
        // The record holds 32 stars of an area.
        for parameters in 1..=33 {
            table.collect(0, at(HOME, place), star(HOME, parameters, place));
        }
        let counted = table.timers.get(&0).map(|timer| timer.stars[0]);
        assert_eq!(counted, Some(32));
    }

    /// However many stars a player is said to collect, their count goes no higher than the
    /// record of stars holds.
    #[test]
    fn a_players_count_goes_no_higher_than_the_record_holds() {
        let start = Instant::now();
        let mut timer = SessionTimer::default();
        timer.joined(true, start);
        let mario = present(0, token());
        let most = u32::try_from(MOST_STARS).unwrap_or(u32::MAX);
        let counted = (0..=most)
            .filter(|&parameters| timer.star_collected(&mario, &star(parameters)))
            .count();
        assert_eq!(counted, MOST_STARS);
        let told = timer.told(start).stars.first().copied();
        assert_eq!(told.map(usize::from), Some(MOST_STARS));
    }

    /// A player out of the session keeps their stars for as long as they may join again,
    /// with a seat kept for them or not, and longer only with one.
    #[test]
    fn stars_are_kept_while_their_player_may_come_back() {
        let start = Instant::now();
        let kept_for = REJOIN_WINDOW;
        let mut timer = SessionTimer::default();
        timer.joined(true, start);
        let (marios, luigis) = (token(), token());
        let seated = |token| token == luigis;
        assert!(timer.star_collected(&present(0, marios), &star(1)));
        assert!(timer.star_collected(&present(1, luigis), &star(1)));
        timer.lost(id(0));
        timer.lost(id(1));
        timer.turn(start, kept_for, &seated);
        timer.turn(start + kept_for, kept_for, &seated);
        // Mario, with no seat, is back in time, as player 3.
        timer.came_back(back(3, marios, false));
        assert_eq!(timer.told(start).stars.get(3), Some(&1));
        timer.lost(id(3));
        timer.turn(start + kept_for, kept_for, &seated);
        timer.turn(start + 3 * kept_for, kept_for, &seated);
        timer.came_back(back(4, marios, false));
        assert_eq!(timer.told(start).stars.get(4), Some(&0), "too late");
        // Luigi's seat is still kept.
        timer.came_back(back(5, luigis, true));
        assert_eq!(timer.told(start).stars.get(5), Some(&1));
    }

    /// A player back whose introduction came after they collected a star as a newcomer is one
    /// collector with their own stars, and once they are gone nobody given their number next
    /// has any of them.
    #[test]
    fn a_late_introduction_leaves_one_collector_to_a_number() {
        let start = Instant::now();
        let mut timer = SessionTimer::default();
        timer.joined(true, start);
        let marios = token();
        assert!(timer.star_collected(&present(0, marios), &star(1)));
        assert!(timer.star_collected(&present(0, marios), &star(2)));
        timer.lost(id(0));
        let again = token();
        assert!(timer.star_collected(&present(5, again), &star(3)));
        timer.came_back(Back {
            player: id(5),
            shown: marios,
            given: again,
            seated: true,
        });
        assert_eq!(timer.told(start).stars.get(5), Some(&2));
        timer.lost(id(5));
        assert_eq!(timer.told(start).stars.get(5), Some(&0));
        let reading = timer.reading(start, |player| format!("P{}", player.get()));
        assert_eq!(
            reading.get(1).map(String::as_str),
            Some("Nobody collected a star since it was reset."),
            "{reading:?}"
        );
    }

    /// A player whose seat the session does not keep, as one who chose no name, has their
    /// stars back as they join again by their token, and only that player.
    #[test]
    fn a_player_with_no_name_of_their_own_keeps_their_stars_through_joining_again() {
        use crate::mode::table::{HOME, Table, at, star};
        let mut table = Table::new(&["Mario", ""]);
        let place = [300.0, 0.0, 300.0];
        table.collect(1, at(HOME, place), star(HOME, 1, place));
        let token = table.tokens.get(&1).copied();
        table.leave(1, true);
        table.pass(Duration::from_secs(30));
        // Another player, joining first, takes the number and the name, and not the stars.
        table.join(3, "");
        table.join_as(2, "", (None, token));
        table.settle();
        let joined = (table.number_of("Player 1"), table.number_of("Player 2"));
        assert_eq!(joined, (Some(id(1)), Some(id(2))), "as the counts read");
        let stars = table.timers.get(&0).map(|timer| timer.stars);
        assert_eq!(stars.map(|stars| (stars[1], stars[2])), Some((0, 1)));
    }

    /// Each player is sent the timer when it changes, and not again for a star that did not
    /// count.
    #[test]
    fn players_are_sent_the_timer_when_it_changes() {
        let start = Instant::now();
        let mut timer = SessionTimer::default();
        let mut told = Told::default();
        let quiet = (false, false);
        assert!(
            timer.packet_due(&mut told, quiet, start).is_some(),
            "at first"
        );
        assert!(timer.packet_due(&mut told, quiet, start).is_none());
        timer.joined(true, start);
        let sent = timer.packet_due(&mut told, quiet, start + SECOND);
        assert!(
            matches!(sent, Some(Packet::Timer(timer)) if timer.running && timer.counted == SECOND)
        );
        let mario = present(0, token());
        assert!(timer.star_collected(&mario, &star(1)));
        assert!(
            timer.packet_due(&mut told, quiet, start).is_some(),
            "a star counted"
        );
        assert!(!timer.star_collected(&mario, &star(1)));
        assert!(
            timer.packet_due(&mut told, quiet, start).is_none(),
            "nothing changed"
        );
    }
}
