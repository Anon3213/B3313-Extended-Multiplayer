//! Tab completion of the line being typed, as sm64coopdx does it: the word at the cursor is
//! replaced by each name that begins like it, one at a time, in alphabetical order. After a
//! slash the first word is a command's name; the second word of a command whose description
//! names its options in square brackets, as `[start|stop]`, is one of them; any other word is
//! the name of a player.

use super::field::Field;
use b3313_protocol::MAX_MESSAGE_LENGTH;
use b3313_protocol::chat::is_printable;
use std::cmp::Ordering;
use std::ops::Range;

/// What a Tab may complete to.
#[derive(Clone, Debug, Default)]
pub struct Candidates {
    /// Every command word without its slash, with what its description says; a command with
    /// several words, or given by several programs, has an entry for each.
    pub commands: Vec<(String, String)>,
    /// The names of the players in the session.
    pub players: Vec<String>,
}

/// A completion begun and not yet ended by another key.
#[derive(Clone, Debug)]
pub struct Completion {
    /// Where the word being completed starts, and how long what stands there now is.
    start: usize,
    length: usize,
    /// What the word may become, in the order Tab goes through them, and which comes next.
    options: Vec<String>,
    next: usize,
}

impl Completion {
    /// Begins completing the word at the field's cursor, and puts its first option in. None if
    /// a selection is made, or nothing completes the word.
    pub fn begin(field: &mut Field, candidates: &Candidates) -> Option<Self> {
        if field.has_selection() {
            return None;
        }
        let span = word_at(field.text(), field.cursor());
        let options = options_for(field.text(), &span, candidates);
        let mut completion = Self {
            start: span.start,
            length: span.len(),
            options,
            next: 0,
        };
        completion.advance(field).then_some(completion)
    }

    /// Puts the next option in the word's place, going back to the first after the last.
    /// Whether there was one to put.
    pub fn advance(&mut self, field: &mut Field) -> bool {
        let Some(option) = self.options.get(self.next) else {
            return false;
        };
        field.replace(self.start..self.start + self.length, option);
        self.length = option.len();
        self.next = (self.next + 1) % self.options.len();
        true
    }
}

/// The word `cursor` is in or at the end of: from after the space before it to the space after.
fn word_at(text: &str, cursor: usize) -> Range<usize> {
    let before = text.get(..cursor).unwrap_or(text);
    let start = before.rfind(' ').map_or(0, |space| space + 1);
    let end = text
        .get(cursor..)
        .and_then(|after| after.find(' '))
        .map_or(text.len(), |space| cursor + space);
    start..end
}

/// The words that may stand where `span` of `text` does, each one that fits the line, sorted.
fn options_for(text: &str, span: &Range<usize>, candidates: &Candidates) -> Vec<String> {
    let word = text.get(span.clone()).unwrap_or_default();
    let before = text.get(..span.start).unwrap_or_default();
    let place = before.split_whitespace().count();
    let is_command = text.starts_with('/');
    let mut options: Vec<String> = if is_command && place == 0 {
        candidates
            .commands
            .iter()
            .map(|(name, _)| format!("/{name}"))
            .collect()
    } else {
        let command = before.trim_start_matches('/').trim();
        let named: Vec<String> = candidates
            .commands
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(command))
            .flat_map(|(_, about)| bracketed(about))
            .collect();
        if is_command && place == 1 && !named.is_empty() {
            named
        } else {
            candidates.players.clone()
        }
    };
    // A mod's description may name anything, and the line holds only what can be typed into it.
    options.retain(|option| option.chars().all(is_printable));
    options.retain(|option| starts_with_ignoring_case(option, word));
    let room = MAX_MESSAGE_LENGTH + span.len();
    options.retain(|option| text.len() + option.len() <= room);
    options.sort_by(|a, b| by_letters(a, b));
    options.dedup();
    options
}

/// The options a description names in square brackets, as `a` and `b` of `[a|b]`; none if the
/// brackets hold anything else, as a space.
fn bracketed(about: &str) -> Vec<String> {
    let Some((_, rest)) = about.split_once('[') else {
        return Vec::new();
    };
    let Some((inside, _)) = rest.split_once(']') else {
        return Vec::new();
    };
    if inside.contains(' ') {
        return Vec::new();
    }
    inside
        .split('|')
        .filter(|option| !option.is_empty())
        .map(str::to_owned)
        .collect()
}

fn starts_with_ignoring_case(option: &str, prefix: &str) -> bool {
    option
        .get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}

/// Alphabetical without regard to case, and by case only between names that are alike.
fn by_letters(a: &str, b: &str) -> Ordering {
    let lower = |text: &str| text.to_ascii_lowercase();
    lower(a).cmp(&lower(b)).then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::{Candidates, Completion};
    use crate::typing::field::Field;

    fn candidates() -> Candidates {
        let command = |name: &str, about: &str| (name.to_owned(), about.to_owned());
        Candidates {
            commands: vec![
                command("warp", "to a level"),
                command("Whisper", ""),
                command("timer", "the time [show|hide]"),
                command("timer", "the time [start|stop|reset]"),
                command("goto", "to a player"),
                command("drink", "one of [café|tea]"),
            ],
            players: ["luigi", "Mario", "LUCAS", "Mario", "wario"]
                .map(str::to_owned)
                .to_vec(),
        }
    }

    /// The line after each Tab, the first with the cursor at `cursor`, until it begins again.
    fn tabs(line: &str, cursor: usize, times: usize) -> Vec<String> {
        let mut field = Field::new(line);
        field.move_to(crate::typing::field::Reach::Start, false);
        for _ in 0..cursor {
            field.move_to(crate::typing::field::Reach::Right, false);
        }
        let mut shown = Vec::new();
        let Some(mut completion) = Completion::begin(&mut field, &candidates()) else {
            return shown;
        };
        shown.push(field.text().to_owned());
        for _ in 1..times {
            completion.advance(&mut field);
            shown.push(field.text().to_owned());
        }
        shown
    }

    #[test]
    fn a_command_is_completed_in_alphabetical_order_and_wraps() {
        assert_eq!(tabs("/w", 2, 4), ["/warp", "/Whisper", "/warp", "/Whisper"]);
        assert_eq!(tabs("/ti", 3, 2), ["/timer", "/timer"]);
        assert_eq!(tabs("/zzz", 4, 1), Vec::<String>::new());
    }

    #[test]
    fn the_second_word_of_a_command_is_one_of_the_options_its_descriptions_name() {
        assert_eq!(
            tabs("/timer ", 7, 6),
            [
                "/timer hide",
                "/timer reset",
                "/timer show",
                "/timer start",
                "/timer stop",
                "/timer hide"
            ]
        );
        assert_eq!(
            tabs("/timer s", 8, 3),
            ["/timer show", "/timer start", "/timer stop"]
        );
        // Nor one the line cannot hold, whose letters are more than a byte.
        assert_eq!(tabs("/drink ", 7, 2), ["/drink tea", "/drink tea"]);
        // No options named: a player is taken instead, as for any later word.
        assert_eq!(tabs("/goto lu", 8, 2), ["/goto LUCAS", "/goto luigi"]);
        assert_eq!(tabs("/warp x", 7, 1), Vec::<String>::new());
    }

    #[test]
    fn any_other_word_is_a_player_sorted_without_duplicates_at_the_cursor() {
        assert_eq!(tabs("hi ma", 5, 2), ["hi Mario", "hi Mario"]);
        assert_eq!(
            tabs("lu and wa", 2, 3),
            ["LUCAS and wa", "luigi and wa", "LUCAS and wa"]
        );
        // The whole word at the cursor is replaced, not only what is before it.
        assert_eq!(tabs("hello wxyz", 8, 1), Vec::<String>::new());
    }

    #[test]
    fn nothing_is_completed_over_a_selection_or_past_the_message_length() {
        let mut field = Field::new("lu");
        field.select_all();
        assert!(Completion::begin(&mut field, &candidates()).is_none());
        assert_eq!(field.text(), "lu");

        let long = format!("{} lu", "x".repeat(b3313_protocol::MAX_MESSAGE_LENGTH - 5));
        let mut field = Field::new(&long);
        // "LUCAS" would make 101 characters, "luigi" too.
        assert!(Completion::begin(&mut field, &candidates()).is_none());
    }
}
