//! The text and selection of a one-line text field, apart from drawing it.
//!
//! Offsets are UTF-8 byte offsets that always fall on character boundaries. The platform's input
//! handler speaks UTF-16, so conversions for it are here too.

use std::collections::VecDeque;
use std::ops::Range;

/// The most a field holds, in bytes: more than any path, address or line of chat it is for.
const MOST_TEXT: usize = 4096;

/// How many edits back a field can undo.
const MOST_UNDONE: usize = 100;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditBuffer {
    text: String,
    /// Never reversed: `start <= end`. Empty when only the cursor shows.
    selection: Range<usize>,
    /// Whether the cursor is at the selection's start, as after selecting leftward.
    reversed: bool,
    /// Text an input method is composing, not yet committed.
    marked: Option<Range<usize>>,
    /// The whole text is one word, as in a masked field, whose spaces moving by words would
    /// otherwise show.
    one_word: bool,
    history: History,
}

/// A kind of edit that runs on from the one before it into one step to undo, as typing a word
/// is undone whole rather than a letter at a time. Typing undoes a word at a time: a space or
/// other mark typed after a word begins the next step, which the word after it joins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Run {
    Typing,
    Deleting,
}

/// The field as it was before an edit.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Snapshot {
    text: String,
    selection: Range<usize>,
    reversed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct History {
    undo: VecDeque<Snapshot>,
    redo: Vec<Snapshot>,
    /// The run the last edit was part of, and where it left the cursor: an edit of the same
    /// kind from there joins it.
    run: Option<(Run, usize)>,
}

impl EditBuffer {
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Replaces everything, leaving the cursor at the end. What was typed before is no longer
    /// undone: the text is the panel's now, not the user's.
    pub fn set_text(&mut self, text: &str) {
        text.clone_into(&mut self.text);
        self.selection = self.text.len()..self.text.len();
        self.reversed = false;
        self.marked = None;
        self.history = History::default();
    }

    pub fn set_one_word(&mut self, one_word: bool) {
        self.one_word = one_word;
    }

    /// Makes `change` one step to undo, or part of the step before as `run` says, if it
    /// changes the text.
    pub fn record(&mut self, run: Option<Run>, change: impl FnOnce(&mut Self)) {
        let before = self.snapshot();
        change(self);
        if self.text == before.text {
            return;
        }
        let cursor = self.cursor();
        let ends_a_word = run == Some(Run::Typing) && self.ends_a_word(&before);
        let history = &mut self.history;
        let joins = !ends_a_word
            && run.is_some_and(|run| {
                before.selection.is_empty() && history.run == Some((run, before.selection.start))
            });
        if !joins {
            if history.undo.len() == MOST_UNDONE {
                history.undo.pop_front();
            }
            history.undo.push_back(before);
        }
        history.redo.clear();
        history.run = run.map(|run| (run, cursor));
    }

    /// Whether what was just typed, at the cursor of `before`, begins with no word's character
    /// right after one: the word before it is a step of its own. Not in a field that is one
    /// word, whose steps would show where its spaces are.
    fn ends_a_word(&self, before: &Snapshot) -> bool {
        let at = before.selection.start;
        let typed = self.text.get(at..).and_then(|after| after.chars().next());
        let previous = before
            .text
            .get(..at)
            .and_then(|ahead| ahead.chars().next_back());
        !self.one_word && typed.is_some_and(|c| !is_word(c)) && previous.is_some_and(is_word)
    }

    /// Puts back the text as it was before the last step, saying whether there was one.
    pub fn undo(&mut self) -> bool {
        let Some(earlier) = self.history.undo.pop_back() else {
            return false;
        };
        let now = self.snapshot();
        self.history.redo.push(now);
        self.restore(earlier);
        true
    }

    /// Does again the last step undone, saying whether there was one.
    pub fn redo(&mut self) -> bool {
        let Some(later) = self.history.redo.pop() else {
            return false;
        };
        let now = self.snapshot();
        self.history.undo.push_back(now);
        self.restore(later);
        true
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            selection: self.selection.clone(),
            reversed: self.reversed,
        }
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.text = snapshot.text;
        self.selection = snapshot.selection;
        self.reversed = snapshot.reversed;
        self.marked = None;
        self.history.run = None;
    }

    #[must_use]
    pub fn selection(&self) -> Range<usize> {
        self.selection.clone()
    }

    #[must_use]
    pub fn is_reversed(&self) -> bool {
        self.reversed
    }

    #[must_use]
    pub fn marked(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    #[must_use]
    pub fn cursor(&self) -> usize {
        if self.reversed {
            self.selection.start
        } else {
            self.selection.end
        }
    }

    #[must_use]
    pub fn selected_text(&self) -> &str {
        self.text.get(self.selection.clone()).unwrap_or_default()
    }

    pub fn move_to(&mut self, offset: usize) {
        let offset = self.boundary_at_or_before(offset);
        self.selection = offset..offset;
        self.reversed = false;
    }

    /// Moves the cursor to `offset`, keeping the other end of the selection where it is.
    pub fn select_to(&mut self, offset: usize) {
        let offset = self.boundary_at_or_before(offset);
        if self.reversed {
            self.selection.start = offset;
        } else {
            self.selection.end = offset;
        }
        if self.selection.end < self.selection.start {
            self.reversed = !self.reversed;
            self.selection = self.selection.end..self.selection.start;
        }
    }

    pub fn select_all(&mut self) {
        self.selection = 0..self.text.len();
        self.reversed = false;
    }

    /// Left arrow: one character back, or to the start of a selection.
    pub fn left(&mut self) {
        if self.selection.is_empty() {
            self.move_to(self.previous_boundary(self.cursor()));
        } else {
            self.move_to(self.selection.start);
        }
    }

    /// Right arrow: one character on, or to the end of a selection.
    pub fn right(&mut self) {
        if self.selection.is_empty() {
            self.move_to(self.next_boundary(self.cursor()));
        } else {
            self.move_to(self.selection.end);
        }
    }

    pub fn select_left(&mut self) {
        self.select_to(self.previous_boundary(self.cursor()));
    }

    pub fn select_right(&mut self) {
        self.select_to(self.next_boundary(self.cursor()));
    }

    /// Ctrl+Left: to the start of the word before the cursor.
    pub fn word_left(&mut self) {
        self.move_to(self.word_start_before(self.cursor()));
    }

    /// Ctrl+Right: to the end of the word after the cursor.
    pub fn word_right(&mut self) {
        self.move_to(self.word_end_after(self.cursor()));
    }

    pub fn select_word_left(&mut self) {
        self.select_to(self.word_start_before(self.cursor()));
    }

    pub fn select_word_right(&mut self) {
        self.select_to(self.word_end_after(self.cursor()));
    }

    /// Deletes the selection, or back to the start of the word before the cursor.
    pub fn backspace_word(&mut self) {
        if self.selection.is_empty() {
            self.select_word_left();
        }
        self.replace(None, "");
    }

    /// Deletes the selection, or on to the end of the word after the cursor.
    pub fn delete_word(&mut self) {
        if self.selection.is_empty() {
            self.select_word_right();
        }
        self.replace(None, "");
    }

    /// Selects the word at `offset`, or the run of spaces and marks between words there, as a
    /// double click does.
    pub fn select_word_at(&mut self, offset: usize) {
        let offset = self.boundary_at_or_before(offset);
        if self.one_word {
            self.select_all();
            return;
        }
        let (before, after) = self.text.split_at_checked(offset).unwrap_or_default();
        // At the end of the text the word is the one the text ends with.
        let Some(here) = after.chars().next().or_else(|| before.chars().next_back()) else {
            return;
        };
        let alike = |character: char| is_word(character) == is_word(here);
        let start = before
            .char_indices()
            .rev()
            .take_while(|&(_, character)| alike(character))
            .last()
            .map_or(offset, |(index, _)| index);
        let end = after
            .char_indices()
            .find(|&(_, character)| !alike(character))
            .map_or(self.text.len(), |(index, _)| offset + index);
        self.selection = start..end;
        self.reversed = false;
    }

    /// Where a word before `offset` starts, past any spaces and marks between.
    fn word_start_before(&self, offset: usize) -> usize {
        if self.one_word {
            return 0;
        }
        let before = self.text.get(..offset).unwrap_or_default();
        let mut characters = before
            .char_indices()
            .rev()
            .skip_while(|&(_, c)| !is_word(c));
        let mut start = characters.next().map_or(0, |(index, _)| index);
        for (index, character) in characters {
            if !is_word(character) {
                break;
            }
            start = index;
        }
        start
    }

    /// Where a word after `offset` ends, past any spaces and marks before it.
    fn word_end_after(&self, offset: usize) -> usize {
        if self.one_word {
            return self.text.len();
        }
        self.text
            .get(offset..)
            .unwrap_or_default()
            .char_indices()
            .skip_while(|&(_, c)| !is_word(c))
            .find(|&(_, c)| !is_word(c))
            .map_or(self.text.len(), |(index, _)| offset + index)
    }

    /// Deletes the selection, or the character before the cursor.
    pub fn backspace(&mut self) {
        if self.selection.is_empty() {
            self.select_to(self.previous_boundary(self.cursor()));
        }
        self.replace(None, "");
    }

    /// Deletes the selection, or the character after the cursor.
    pub fn delete(&mut self) {
        if self.selection.is_empty() {
            self.select_to(self.next_boundary(self.cursor()));
        }
        self.replace(None, "");
    }

    /// `new_text` as it goes in place of `range`: on one line, its line breaks made spaces,
    /// and cut short where the field would otherwise pass `MOST_TEXT`. A field is drawn whole
    /// in every frame, so a clipboard of megabytes pasted into one would stall the window.
    fn fitting(&self, range: &Range<usize>, new_text: &str) -> String {
        let kept = self.text.len() - range.len();
        let mut room = MOST_TEXT.saturating_sub(kept).min(new_text.len());
        while !new_text.is_char_boundary(room) {
            room -= 1;
        }
        new_text
            .get(..room)
            .unwrap_or_default()
            .replace(['\r', '\n'], " ")
    }

    /// Replaces `range`, else the text being composed, else the selection, with `new_text`, and
    /// puts the cursor after it. Line breaks become spaces: the field holds one line.
    pub fn replace(&mut self, range: Option<Range<usize>>, new_text: &str) {
        let range = self.target(range);
        let new_text = self.fitting(&range, new_text);
        self.text.replace_range(range.clone(), &new_text);
        let end = range.start + new_text.len();
        self.selection = end..end;
        self.reversed = false;
        self.marked = None;
    }

    /// As `replace`, but marks the new text as being composed, with `selected` (relative to the
    /// new text) as the selection.
    pub fn replace_and_mark(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        selected: Option<Range<usize>>,
    ) {
        let range = self.target(range);
        let new_text = self.fitting(&range, new_text);
        self.text.replace_range(range.clone(), &new_text);
        let end = range.start + new_text.len();
        self.marked = (!new_text.is_empty()).then_some(range.start..end);
        self.selection = match selected {
            Some(selected) => {
                let start = self.boundary_at_or_before(range.start + selected.start);
                start
                    ..self
                        .boundary_at_or_before(range.start + selected.end)
                        .max(start)
            }
            None => end..end,
        };
        self.reversed = false;
    }

    pub fn unmark(&mut self) {
        self.marked = None;
    }

    /// The UTF-8 offset of a UTF-16 offset, as the platform counts.
    #[must_use]
    pub fn offset_from_utf16(&self, utf16: usize) -> usize {
        let mut counted = 0;
        for (offset, character) in self.text.char_indices() {
            if counted >= utf16 {
                return offset;
            }
            counted += character.len_utf16();
        }
        self.text.len()
    }

    #[must_use]
    pub fn offset_to_utf16(&self, offset: usize) -> usize {
        self.text
            .char_indices()
            .take_while(|&(index, _)| index < offset)
            .map(|(_, character)| character.len_utf16())
            .sum()
    }

    #[must_use]
    pub fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range.start)..self.offset_from_utf16(range.end)
    }

    #[must_use]
    pub fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    /// The range an edit applies to, kept within the text and on character boundaries.
    fn target(&self, range: Option<Range<usize>>) -> Range<usize> {
        let range = range
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection.clone());
        let start = self.boundary_at_or_before(range.start);
        start..self.boundary_at_or_before(range.end).max(start)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.text
            .char_indices()
            .rev()
            .map(|(index, _)| index)
            .find(|&index| index < offset)
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.text
            .char_indices()
            .map(|(index, _)| index)
            .find(|&index| index > offset)
            .unwrap_or(self.text.len())
    }

    fn boundary_at_or_before(&self, offset: usize) -> usize {
        let mut offset = offset.min(self.text.len());
        while !self.text.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    }
}

/// Letters and digits of any script make words; an underscore joins them, as in a name.
fn is_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

#[cfg(test)]
mod tests {
    use super::{EditBuffer, Run};

    fn buffer(text: &str) -> EditBuffer {
        let mut buffer = EditBuffer::default();
        buffer.set_text(text);
        buffer
    }

    #[test]
    fn typing_replaces_the_selection_and_moves_the_cursor_after_it() {
        let mut field = buffer("192.168.0.1");
        field.move_to(8);
        field.select_to(11);
        assert_eq!(field.selected_text(), "0.1");
        field.replace(None, "1.20");
        assert_eq!(field.text(), "192.168.1.20");
        assert_eq!(field.selection(), 12..12);
    }

    #[test]
    fn a_field_takes_only_so_much_text_and_only_whole_characters() {
        let mut field = buffer("ab");
        field.replace(None, &"ñ".repeat(super::MOST_TEXT));
        // Two bytes each, after the two already there: as many as fit, and no half of one.
        assert_eq!(field.text().len(), super::MOST_TEXT);
        assert_eq!(field.text().chars().count(), 2 + (super::MOST_TEXT - 2) / 2);
        field.replace(None, "c");
        assert_eq!(field.text().len(), super::MOST_TEXT, "full");
        // What is selected makes room for what replaces it.
        field.select_left();
        field.replace(None, "de");
        assert!(field.text().ends_with("de"));
    }

    #[test]
    fn deleting_works_on_whole_characters() {
        let mut field = buffer("añb");
        field.left();
        field.backspace();
        assert_eq!(field.text(), "ab");
        assert_eq!(field.cursor(), 1);
        field.delete();
        assert_eq!(field.text(), "a");
        field.backspace();
        field.backspace();
        assert_eq!(field.text(), "", "backspace at the start does nothing");
    }

    #[test]
    fn a_selection_can_cross_its_anchor() {
        let mut field = buffer("abcd");
        field.move_to(2);
        field.select_right();
        field.select_left();
        field.select_left();
        assert_eq!(field.selection(), 1..2);
        assert!(field.is_reversed());
        assert_eq!(field.cursor(), 1);
        field.right();
        assert_eq!(
            field.selection(),
            2..2,
            "right collapses to the selection's end"
        );
    }

    #[test]
    fn the_cursor_moves_and_selects_by_words() {
        let mut field = buffer("join  b3313.example.org:7777");
        field.word_left();
        assert_eq!(field.cursor(), "join  b3313.example.org:".len());
        field.word_left();
        field.word_left();
        assert_eq!(field.cursor(), "join  b3313.".len());
        field.move_to(0);
        field.word_right();
        assert_eq!(field.cursor(), "join".len());
        field.word_right();
        assert_eq!(
            field.cursor(),
            "join  b3313".len(),
            "past the spaces between"
        );
        field.select_word_left();
        assert_eq!(field.selected_text(), "b3313");
        field.move_to(0);
        field.select_word_right();
        field.select_word_right();
        assert_eq!(field.selected_text(), "join  b3313");
        // Letters of any script make words.
        let mut accented = buffer("café señor");
        accented.word_left();
        assert_eq!(accented.selected_text(), "");
        assert_eq!(accented.cursor(), "café ".len());
    }

    #[test]
    fn whole_words_are_deleted_and_double_clicked() {
        let mut field = buffer("hello brave world");
        field.backspace_word();
        assert_eq!(field.text(), "hello brave ");
        field.backspace_word();
        assert_eq!(
            field.text(),
            "hello ",
            "a word goes with the spaces after it"
        );
        field.move_to(0);
        field.delete_word();
        assert_eq!(field.text(), " ");

        let mut clicked = buffer("say hi, Luigi");
        clicked.select_word_at("say h".len());
        assert_eq!(clicked.selected_text(), "hi");
        clicked.select_word_at("say hi".len());
        assert_eq!(
            clicked.selected_text(),
            ", ",
            "the marks and spaces between words"
        );
        clicked.select_word_at(usize::MAX);
        assert_eq!(
            clicked.selected_text(),
            "Luigi",
            "past the end, the last word"
        );
        buffer("").select_word_at(0);
    }

    #[test]
    fn a_masked_field_moves_and_deletes_over_its_whole_text() {
        let mut field = buffer("two words");
        field.set_one_word(true);
        field.move_to(5);
        field.word_left();
        assert_eq!(field.cursor(), 0, "no space shows where it is");
        field.word_right();
        assert_eq!(field.cursor(), field.text().len());
        field.select_word_at(2);
        assert_eq!(field.selected_text(), "two words");
        field.move_to(usize::MAX);
        field.backspace_word();
        assert_eq!(field.text(), "");
    }

    /// Types `text` a character at a time, as the platform hands it to a field.
    fn type_in(field: &mut EditBuffer, text: &str) {
        for character in text.chars() {
            field.record(Some(Run::Typing), |field| {
                field.replace(None, character.encode_utf8(&mut [0; 4]));
            });
        }
    }

    #[test]
    fn typing_is_undone_a_run_at_a_time_and_done_again() {
        let mut field = buffer("");
        type_in(&mut field, "Mario");
        field.record(None, |field| field.replace(None, " and Luigi"));
        field.record(Some(Run::Deleting), EditBuffer::backspace);
        field.record(Some(Run::Deleting), EditBuffer::backspace);
        assert_eq!(field.text(), "Mario and Lui");
        assert!(field.undo());
        assert_eq!(
            field.text(),
            "Mario and Luigi",
            "both letters deleted come back"
        );
        assert!(field.undo());
        assert_eq!(field.text(), "Mario", "the paste is a step of its own");
        assert_eq!(field.cursor(), 5);
        assert!(field.redo());
        assert_eq!(field.text(), "Mario and Luigi");
        assert!(field.undo());
        assert!(field.undo());
        assert_eq!(field.text(), "");
        assert!(!field.undo(), "nothing before the first edit");
        // An edit after undoing leaves nothing to do again.
        type_in(&mut field, "Wario");
        assert!(!field.redo());
        // Typing elsewhere starts a run of its own.
        field.move_to(0);
        type_in(&mut field, "!");
        assert!(field.undo());
        assert_eq!(field.text(), "Wario");
    }

    #[test]
    fn a_sentence_typed_in_one_go_is_undone_a_word_at_a_time() {
        let mut field = buffer("");
        type_in(&mut field, "Mario and  Luigi!");
        assert!(field.undo());
        assert_eq!(field.text(), "Mario and  Luigi");
        assert!(field.undo());
        assert_eq!(field.text(), "Mario and");
        assert!(field.undo());
        assert_eq!(field.text(), "Mario");
        assert!(field.undo());
        assert_eq!(field.text(), "");
        assert!(!field.undo());
        // A masked field is one word: its steps would show where its spaces are.
        field.set_one_word(true);
        type_in(&mut field, "two words");
        assert!(field.undo());
        assert_eq!(field.text(), "");
    }

    #[test]
    fn only_so_many_edits_are_undone_and_none_past_the_panel_s_own_text() {
        let mut field = buffer("");
        for _ in 0..super::MOST_UNDONE + 5 {
            field.record(None, |field| field.replace(None, "x"));
        }
        let mut undone = 0;
        while field.undo() {
            undone += 1;
        }
        assert_eq!(undone, super::MOST_UNDONE);
        assert_eq!(field.text().len(), 5);
        type_in(&mut field, "abc");
        field.set_text("from the panel");
        assert!(!field.undo());
        // A change that changes nothing is no step.
        field.record(None, |field| field.replace(None, ""));
        assert!(!field.undo());
    }

    #[test]
    fn pasted_line_breaks_become_spaces() {
        let mut field = buffer("");
        field.replace(None, "one\r\ntwo\n");
        assert_eq!(field.text(), "one  two ");
    }

    #[test]
    fn composition_is_marked_until_committed() {
        let mut field = buffer("x");
        field.replace_and_mark(None, "ni", Some(2..2));
        assert_eq!(field.text(), "xni");
        assert_eq!(field.marked(), Some(1..3));
        assert_eq!(field.selection(), 3..3);
        // Committing replaces what was composed.
        field.replace(None, "你");
        assert_eq!(field.text(), "x你");
        assert_eq!(field.marked(), None);
        assert_eq!(field.cursor(), "x你".len());
    }

    #[test]
    fn utf16_offsets_map_to_character_boundaries() {
        // 'é' is one UTF-16 unit and two bytes; '😀' is two units and four bytes.
        let field = buffer("é😀z");
        assert_eq!(field.offset_from_utf16(1), 2);
        assert_eq!(field.offset_from_utf16(3), 6);
        assert_eq!(field.offset_from_utf16(99), 7);
        assert_eq!(field.offset_to_utf16(6), 3);
        assert_eq!(field.range_to_utf16(&(0..7)), 0..4);
    }

    #[test]
    fn edits_far_outside_the_text_stay_inside_it() {
        let mut field = buffer("ab");
        field.replace(Some(5..9), "c");
        assert_eq!(field.text(), "abc");
        field.move_to(100);
        assert_eq!(field.cursor(), 3);
        let mut accented = buffer("é");
        accented.replace(Some(1..1), "x");
        assert_eq!(
            accented.text(),
            "xé",
            "an offset inside a character moves to its start"
        );
    }
}
