//! The chat and the popups as a recompiled game draws them itself, in sm64coopdx's manner: each
//! line whole in a box of its own at the lower left, the line being typed in a field under
//! them, and the news of players coming, going, dying and moving between levels and areas in
//! boxes at the upper right.
//!
//! A game in an emulator draws rows the bridge cut to its own font (`crate::people`). A
//! recompiled game linked to the bridge (`crate::mod_link`) is given the lines whole instead,
//! and wraps and draws them at the window's resolution; meanwhile the bridge tells the
//! emulator's code to draw no chat (`People::show`), and goes back to that the moment the link
//! is lost, from the rows it went on writing all along.

use b3313_protocol::{Name, PlayerId, RosterEntry};
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

/// The lines kept to give a game that links anew: as many as it may scroll back through.
const LINES_KEPT: usize = 200;
/// The popups kept while the link waits to send them; past these the oldest is lost.
const NOTICES_KEPT: usize = 8;
/// How long after a player came or went the server's word of it is taken for that news, which
/// the game shows as a popup and not in the chat.
const ROSTER_NEWS_WITHIN: Duration = Duration::from_secs(5);
/// The most deaths two states a moment apart can tell of, as `b3313_protocol::Vitals` counts.
const MOST_DEATHS_BETWEEN: u8 = 3;

/// Who said a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Speaker {
    /// A player, by their name and the color of their cap.
    Player { name: String, color: [u8; 3] },
    /// This bridge's own player, as `Player`: the game sounds their lines as sm64coopdx sounds
    /// one's own.
    Me { name: String, color: [u8; 3] },
    /// The server: its news and what its owner types.
    Server,
    /// This bridge, to its own player alone.
    Bridge,
}

/// A line of the chat, whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Line {
    pub speaker: Speaker,
    pub text: String,
    /// Whether it says how things stand, as the time left to join again: a line of the kind
    /// that follows such a line takes its place, where it is.
    pub status: bool,
}

/// A popup: a player's name in the color of their cap, and what became of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Notice {
    pub name: String,
    pub color: [u8; 3],
    pub words: String,
}

/// Another player where the session draws them: by name, in the color of their cap, in a
/// level and area.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Seen {
    pub player: PlayerId,
    pub name: String,
    pub color: [u8; 3],
    pub place: (i16, u8),
}

/// What the game is to show of the chat besides its lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct View {
    /// The line being typed, if the chat is open.
    pub draft: Option<String>,
    /// The mouse rests on the chat's corner, which shows it as an open chat does.
    pub hovering: bool,
    pub large: bool,
    /// The most lines shown at once while it is closed, and for how long after each arrived.
    pub lines_most: u8,
    pub seconds: u8,
    /// How many times the player paged back through the open chat.
    pub pages_back: u16,
    /// Where the cursor and the other end of the selection are in the draft, as byte offsets;
    /// none for a game that speaks a version of the link without them.
    pub cursor: Option<(u8, u8)>,
}

/// The chat as a game that draws it is given it.
#[derive(Debug, Default)]
pub(crate) struct GameChat {
    /// Whether a linked game draws the chat now.
    draws: bool,
    lines: VecDeque<Line>,
    /// How many of the newest lines the game has not been given.
    unsent: usize,
    notices: VecDeque<Notice>,
    told_view: Option<View>,
    pages_back: u16,
    /// Each player's last place seen, and the deaths their last state counted.
    places: BTreeMap<PlayerId, (i16, u8)>,
    deaths: BTreeMap<PlayerId, u8>,
    /// The players who came into the roster or left it of late.
    roster_news: Vec<RosterNews>,
}

/// A player who came into the roster or left it, with their cap's color as that roster had
/// it, since one who left is in it no more when the server says why.
#[derive(Debug)]
struct RosterNews {
    name: String,
    color: [u8; 3],
    came: bool,
    at: Instant,
}

impl GameChat {
    /// Whether a linked game draws the chat now.
    pub(crate) const fn draws(&self) -> bool {
        self.draws
    }

    /// Says whether a linked game draws the chat from now on; whether that changed.
    pub(crate) fn set_draws(&mut self, draws: bool) -> bool {
        let changed = self.draws != draws;
        self.draws = draws;
        if !draws {
            self.notices.clear();
            self.told_view = None;
        }
        changed
    }

    /// Adds a line. One that says how things stand takes the place of the newest if that says
    /// so too, as the game's own takes it.
    pub(crate) fn add(&mut self, line: Line) {
        if line.status && self.lines.back().is_some_and(|newest| newest.status) {
            self.lines.pop_back();
            self.unsent = self.unsent.saturating_sub(1);
        }
        self.lines.push_back(line);
        self.unsent += 1;
        let over = self.lines.len().saturating_sub(LINES_KEPT);
        self.lines.drain(..over);
        self.unsent = self.unsent.min(self.lines.len());
    }

    fn notice(&mut self, notice: Notice) {
        if !self.draws {
            return;
        }
        if self.notices.len() == NOTICES_KEPT {
            self.notices.pop_front();
        }
        self.notices.push_back(notice);
    }

    /// Notes who came into the roster and who left it, as the server's word of that follows.
    pub(crate) fn note_roster(
        &mut self,
        before: &[RosterEntry],
        after: &[RosterEntry],
        now: Instant,
    ) {
        self.roster_news
            .retain(|news| now.saturating_duration_since(news.at) < ROSTER_NEWS_WITHIN);
        let has =
            |roster: &[RosterEntry], name: &Name| roster.iter().any(|entry| &entry.name == name);
        let news = |entry: &RosterEntry, came| RosterNews {
            name: entry.name.as_str().to_owned(),
            color: entry.outfit.cap(),
            came,
            at: now,
        };
        for entry in after.iter().filter(|entry| !has(before, &entry.name)) {
            self.roster_news.push(news(entry, true));
        }
        for entry in before.iter().filter(|entry| !has(after, &entry.name)) {
            self.roster_news.push(news(entry, false));
            self.places.remove(&entry.player);
            self.deaths.remove(&entry.player);
        }
    }

    /// Takes a line of the server's: its word that a player came or went, just after the roster
    /// said so, is a popup, in sm64coopdx's words where it has them; any other is a line.
    pub(crate) fn server_said(&mut self, text: &str) {
        let news = self.roster_news.iter().find_map(|news| {
            let words = text.strip_prefix(news.name.as_str())?.strip_prefix(' ')?;
            let words = match (news.came, words) {
                (true, "joined") => "connected",
                (false, "left") => "disconnected",
                (false, other) => other,
                (true, _) => return None,
            };
            Some(Notice {
                name: news.name.clone(),
                color: news.color,
                words: words.to_owned(),
            })
        });
        match news {
            Some(notice) if self.draws => self.notice(notice),
            _ => self.add(Line {
                speaker: Speaker::Server,
                text: text.to_owned(),
                status: false,
            }),
        }
    }

    /// Notes the deaths a player's latest state counts: one more than before, and up to a few
    /// more, is that many deaths, and a popup says so.
    pub(crate) fn note_deaths(
        &mut self,
        player: PlayerId,
        deaths: u8,
        who: impl FnOnce() -> Option<(String, [u8; 3])>,
    ) {
        let before = self.deaths.insert(player, deaths);
        let died = before
            .is_some_and(|before| (1..=MOST_DEATHS_BETWEEN).contains(&deaths.wrapping_sub(before)));
        if died && let Some((name, color)) = who() {
            self.notice(Notice {
                name,
                color,
                words: "died".to_owned(),
            });
        }
    }

    /// Notes where the others are, each by name and color, with this player in `mine`: a
    /// player who moved to another level says so as sm64coopdx does, by this player's own
    /// level, and one who moved within it says so when the area is this player's. Nothing is
    /// said of a player first seen, nor when this player moves.
    pub(crate) fn note_places(&mut self, others: &[Seen], mine: Option<(i16, u8)>) {
        for other in others {
            let Some(before) = self.places.insert(other.player, other.place) else {
                continue;
            };
            let Some(words) = moved(before, other.place, mine) else {
                continue;
            };
            self.notice(Notice {
                name: other.name.clone(),
                color: other.color,
                words,
            });
        }
    }

    /// Pages the open chat back through older lines, or forward again. A page of the game's is
    /// as high as its highest line, so no more pages than lines are ever needed to reach the
    /// oldest; the game stops at the oldest where fewer are.
    pub(crate) fn page(&mut self, older: bool) {
        self.pages_back = if older {
            self.pages_back
                .saturating_add(1)
                .min(u16::try_from(self.lines.len()).unwrap_or(u16::MAX))
        } else {
            self.pages_back.saturating_sub(1)
        };
    }

    /// The chat closed: it shows its newest lines again.
    pub(crate) const fn page_to_newest(&mut self) {
        self.pages_back = 0;
    }

    pub(crate) const fn pages_back(&self) -> u16 {
        self.pages_back
    }

    /// The frames that give the game what it has yet to be given: every line kept if `whole`,
    /// as for a game linked anew, else the new ones, the popups, and the view if it changed.
    pub(crate) fn frames(&mut self, whole: bool, view: View) -> Vec<Vec<u8>> {
        let new = if whole { self.lines.len() } else { self.unsent };
        let mut frames: Vec<Vec<u8>> = (self.lines.iter())
            .skip(self.lines.len() - new)
            .map(crate::mod_link::chat_line_frame)
            .collect();
        self.unsent = 0;
        frames.extend(
            self.notices
                .drain(..)
                .map(|notice| crate::mod_link::notice_frame(&notice)),
        );
        if whole || self.told_view.as_ref() != Some(&view) {
            frames.push(crate::mod_link::chat_view_frame(&view));
            self.told_view = Some(view);
        }
        frames
    }
}

/// What to say of a player who went from `before` to `now`, with this player in `mine`.
fn moved(before: (i16, u8), now: (i16, u8), mine: Option<(i16, u8)>) -> Option<String> {
    if before == now {
        return None;
    }
    let (level, area) = now;
    if level != before.0 {
        let my_level = mine.map(|(level, _)| level);
        return Some(if my_level == Some(before.0) {
            "left this level".to_owned()
        } else if my_level == Some(level) {
            "entered this level".to_owned()
        } else {
            format!("entered\nlevel {level}, area {area}")
        });
    }
    if mine == Some(before) {
        Some("left this area".to_owned())
    } else if mine == Some(now) {
        Some("entered this area".to_owned())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{GameChat, Line, Notice, Seen, Speaker, View, moved};
    use b3313_protocol::{Name, Outfit, PlayerId, Role, RosterEntry};
    use std::time::{Duration, Instant};

    fn player(number: u8) -> PlayerId {
        PlayerId::new(number).unwrap_or_else(|| unreachable!("a player's number"))
    }

    fn entry(number: u8, name: &str) -> RosterEntry {
        RosterEntry {
            player: player(number),
            role: Role::Player,
            outfit: Outfit::of_player(player(number)),
            name: Name::new(name).unwrap_or_else(|| unreachable!("a name")),
        }
    }

    fn bridge_line(text: &str, status: bool) -> Line {
        Line {
            speaker: Speaker::Bridge,
            text: text.to_owned(),
            status,
        }
    }

    fn view() -> View {
        View {
            draft: None,
            hovering: false,
            large: false,
            lines_most: 6,
            seconds: 8,
            pages_back: 0,
            cursor: None,
        }
    }

    fn drawing() -> GameChat {
        let mut chat = GameChat::default();
        chat.set_draws(true);
        chat
    }

    #[test]
    fn a_player_moving_is_told_by_where_this_player_is() {
        let here = Some((6, 1));
        assert_eq!(
            moved((9, 1), (6, 2), here).as_deref(),
            Some("entered this level")
        );
        assert_eq!(
            moved((6, 2), (9, 1), here).as_deref(),
            Some("left this level")
        );
        assert_eq!(
            moved((9, 1), (12, 3), here).as_deref(),
            Some("entered\nlevel 12, area 3")
        );
        assert_eq!(
            moved((6, 2), (6, 1), here).as_deref(),
            Some("entered this area")
        );
        assert_eq!(
            moved((6, 1), (6, 2), here).as_deref(),
            Some("left this area")
        );
        assert_eq!(
            moved((6, 2), (6, 3), here),
            None,
            "another area of this level"
        );
        assert_eq!(moved((6, 1), (6, 1), here), None);
    }

    #[test]
    fn a_player_first_seen_is_no_news_and_one_who_moves_is() {
        let mut chat = drawing();
        let luigi = |place| {
            [Seen {
                player: player(2),
                name: "Luigi".to_owned(),
                color: [0, 0xC0, 0x20],
                place,
            }]
        };
        chat.note_places(&luigi((9, 1)), Some((6, 1)));
        assert!(chat.frames(false, view()).len() == 1, "only the view");
        chat.note_places(&luigi((6, 1)), Some((6, 1)));
        let frames = chat.frames(false, view());
        assert_eq!(frames.len(), 1, "the popup, the view unchanged: {frames:?}");
        assert!(
            frames
                .first()
                .is_some_and(|frame| frame.ends_with(b"entered this level")),
            "{frames:?}"
        );
    }

    #[test]
    fn the_servers_word_that_a_player_came_or_went_is_a_popup_and_other_words_are_lines() {
        let now = Instant::now();
        let mut chat = drawing();
        let mario = [entry(1, "Mario")];
        let both = [entry(1, "Mario"), entry(2, "Luigi")];
        let luigi = Outfit::of_player(player(2)).cap();
        chat.note_roster(&mario, &both, now);
        chat.server_said("Luigi joined");
        chat.server_said("Luigi is now the host");
        assert_eq!(chat.notices.len(), 1);
        assert_eq!(
            chat.notices.front(),
            Some(&Notice {
                name: "Luigi".to_owned(),
                color: luigi,
                words: "connected".to_owned()
            })
        );
        assert_eq!(
            chat.lines.back().map(|line| line.text.as_str()),
            Some("Luigi is now the host")
        );
        // One who left is named in the color the roster had for them before.
        chat.note_roster(&both, &mario, now);
        chat.server_said("Luigi lost their connection");
        assert_eq!(
            chat.notices.back(),
            Some(&Notice {
                name: "Luigi".to_owned(),
                color: luigi,
                words: "lost their connection".to_owned()
            })
        );
        // Long after, the same words are a line like any other.
        chat.note_roster(&mario, &mario, now + Duration::from_secs(60));
        chat.server_said("Luigi left");
        assert_eq!(
            chat.lines.back().map(|line| line.text.as_str()),
            Some("Luigi left")
        );
    }

    #[test]
    fn a_game_that_does_not_draw_gets_its_servers_news_as_lines_and_no_popups() {
        let now = Instant::now();
        let mut chat = GameChat::default();
        chat.note_roster(&[], &[entry(2, "Luigi")], now);
        chat.server_said("Luigi joined");
        chat.note_deaths(player(2), 0, || None);
        chat.note_deaths(player(2), 1, || Some(("Luigi".to_owned(), [1, 2, 3])));
        assert!(chat.notices.is_empty());
        assert_eq!(
            chat.lines.back().map(|line| line.text.as_str()),
            Some("Luigi joined")
        );
    }

    #[test]
    fn a_death_is_one_more_counted_and_a_count_begun_anew_is_none() {
        let mut chat = drawing();
        let luigi = || Some(("Luigi".to_owned(), [0, 0, 0]));
        chat.note_deaths(player(2), 7, luigi);
        assert!(chat.notices.is_empty(), "the first count seen");
        chat.note_deaths(player(2), 8, luigi);
        chat.note_deaths(player(2), 8, luigi);
        assert_eq!(chat.notices.len(), 1);
        chat.note_deaths(player(2), 0, luigi);
        assert_eq!(chat.notices.len(), 1, "a bridge that began again");
    }

    #[test]
    fn a_status_line_takes_the_place_of_the_one_before_it() {
        let mut chat = drawing();
        chat.add(bridge_line("Connection lost.", false));
        chat.add(bridge_line("Joining again, 2:00 left.", true));
        chat.add(bridge_line("Joining again, 1:59 left.", true));
        assert_eq!(chat.lines.len(), 2);
        assert_eq!(chat.unsent, 2);
        let frames = chat.frames(false, view());
        assert_eq!(frames.len(), 3, "two lines and the view");
        assert!(
            frames
                .get(1)
                .is_some_and(|frame| frame.ends_with(b"1:59 left."))
        );
    }

    #[test]
    fn a_game_linked_anew_is_given_every_line_kept_and_then_only_new_ones() {
        let mut chat = drawing();
        for text in ["one", "two"] {
            chat.add(bridge_line(text, false));
        }
        assert_eq!(chat.frames(false, view()).len(), 3);
        assert!(
            chat.frames(false, view()).is_empty(),
            "nothing new, the view the same"
        );
        chat.add(bridge_line("three", false));
        assert_eq!(chat.frames(true, view()).len(), 4, "all three and the view");
        let open = View {
            draft: Some("hi".to_owned()),
            ..view()
        };
        assert_eq!(chat.frames(false, open).len(), 1, "the view, changed");
    }

    #[test]
    fn paging_back_stops_at_the_newest_and_the_oldest_and_closing_returns_there() {
        let mut chat = drawing();
        chat.page(true);
        assert_eq!(chat.pages_back(), 0, "nothing to page back to");
        for text in ["one", "two"] {
            chat.add(bridge_line(text, false));
        }
        chat.page(false);
        assert_eq!(chat.pages_back(), 0);
        for _ in 0..5 {
            chat.page(true);
        }
        assert_eq!(chat.pages_back(), 2, "no more pages than lines");
        chat.page_to_newest();
        assert_eq!(chat.pages_back(), 0);
    }
}
