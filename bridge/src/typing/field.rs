//! The text of a line being typed, with a cursor and a selection, and the edits that move them
//! as sm64coopdx's input box does: the cursor and the selection's other end, `anchor`, are
//! offsets in bytes, equal if nothing is selected. The text is printable ASCII (what the
//! game's font draws, `b3313_protocol::chat::is_printable`), so a byte is a character.

use b3313_protocol::MAX_MESSAGE_LENGTH;
use b3313_protocol::chat::is_printable;
use std::ops::Range;

/// Where a key moves the cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    Left,
    Right,
    /// To the start of the word before, or of the one the cursor is in.
    WordLeft,
    /// To the start of the next word, or the end.
    WordRight,
    Start,
    End,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Field {
    text: String,
    cursor: usize,
    anchor: usize,
}

impl Field {
    /// A line as it stands, with the cursor at its end.
    pub fn new(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            cursor: text.len(),
            anchor: text.len(),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub const fn cursor(&self) -> usize {
        self.cursor
    }

    pub const fn anchor(&self) -> usize {
        self.anchor
    }

    pub const fn has_selection(&self) -> bool {
        self.cursor != self.anchor
    }

    fn selection(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    /// Types `character` over the selection, if it is one the game draws and the line has
    /// room for it.
    pub fn insert(&mut self, character: char) {
        let room = MAX_MESSAGE_LENGTH + self.selection().len();
        if is_printable(character) && self.text.len() < room {
            self.replace(self.selection(), character.encode_utf8(&mut [0; 4]));
        }
    }

    /// Puts `with` in place of `span`, which a completion does for a word, and the cursor after it.
    pub fn replace(&mut self, span: Range<usize>, with: &str) {
        let end = span.start + with.len();
        self.text.replace_range(span, with);
        self.cursor = end;
        self.anchor = end;
    }

    /// Deletes the selection, or if there is none the character before the cursor, or the
    /// word before it.
    pub fn backspace(&mut self, by_word: bool) {
        if !self.has_selection() {
            self.cursor = if by_word {
                self.word_start(self.cursor)
            } else {
                self.cursor.saturating_sub(1)
            };
        }
        self.remove_selection();
    }

    /// Deletes the selection, or if there is none the character after the cursor, or up to
    /// the next word.
    pub fn delete(&mut self, by_word: bool) {
        if !self.has_selection() {
            self.cursor = if by_word {
                self.next_word(self.cursor)
            } else {
                (self.cursor + 1).min(self.text.len())
            };
        }
        self.remove_selection();
    }

    fn remove_selection(&mut self) {
        let selected = self.selection();
        self.cursor = selected.start;
        self.anchor = selected.start;
        self.text.replace_range(selected, "");
    }

    /// Moves the cursor, and the selection's other end with it unless `select`, as every move
    /// of sm64coopdx's is from the cursor, not from the selection's edge.
    pub fn move_to(&mut self, reach: Reach, select: bool) {
        self.cursor = match reach {
            Reach::Left => self.cursor.saturating_sub(1),
            Reach::Right => (self.cursor + 1).min(self.text.len()),
            Reach::WordLeft => self.word_start(self.cursor),
            Reach::WordRight => self.next_word(self.cursor),
            Reach::Start => 0,
            Reach::End => self.text.len(),
        };
        if !select {
            self.anchor = self.cursor;
        }
    }

    /// Selects the whole line, with the cursor at its end.
    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.text.len();
    }

    /// The start of the word `from` is in or follows: spaces before it are passed first.
    fn word_start(&self, from: usize) -> usize {
        let bytes = self.text.as_bytes();
        let mut at = from.min(bytes.len());
        while at > 0 && bytes.get(at - 1) == Some(&b' ') {
            at -= 1;
        }
        while at > 0 && bytes.get(at - 1).is_some_and(|&byte| byte != b' ') {
            at -= 1;
        }
        at
    }

    /// The start of the word after the one `from` is in, or the line's end.
    fn next_word(&self, from: usize) -> usize {
        let bytes = self.text.as_bytes();
        let mut at = from.min(bytes.len());
        while bytes.get(at).is_some_and(|&byte| byte != b' ') {
            at += 1;
        }
        while bytes.get(at) == Some(&b' ') {
            at += 1;
        }
        at
    }
}

#[cfg(test)]
mod tests {
    use super::{Field, Reach};
    use b3313_protocol::MAX_MESSAGE_LENGTH;

    fn at(text: &str, cursor: usize, anchor: usize) -> Field {
        let mut field = Field::new(text);
        field.cursor = cursor;
        field.anchor = anchor;
        field
    }

    #[test]
    fn typing_goes_in_at_the_cursor_and_over_a_selection() {
        let mut field = at("hello world", 5, 5);
        field.insert(',');
        assert_eq!((field.text(), field.cursor()), ("hello, world", 6));
        field.move_to(Reach::End, false);
        field.move_to(Reach::WordLeft, true);
        assert_eq!((field.cursor(), field.anchor()), (7, 12));
        field.insert('!');
        assert_eq!(
            (field.text(), field.cursor(), field.anchor()),
            ("hello, !", 8, 8)
        );
        // Nothing the font lacks, nor past the message's length.
        field.insert('\u{e9}');
        assert_eq!(field.text(), "hello, !");
        let mut full = Field::new(&"x".repeat(MAX_MESSAGE_LENGTH));
        full.insert('y');
        assert_eq!(full.text().len(), MAX_MESSAGE_LENGTH);
        // A selection makes room for what replaces it.
        full.move_to(Reach::Left, true);
        full.insert('y');
        assert!(full.text().ends_with('y') && full.text().len() == MAX_MESSAGE_LENGTH);
    }

    #[test]
    fn the_cursor_moves_by_character_word_and_line_and_selects_with_shift() {
        let mut field = Field::new("one  two three");
        field.move_to(Reach::WordLeft, false);
        assert_eq!(field.cursor(), 9);
        field.move_to(Reach::WordLeft, false);
        assert_eq!(field.cursor(), 5);
        field.move_to(Reach::WordRight, false);
        assert_eq!(field.cursor(), 9);
        field.move_to(Reach::Start, true);
        assert_eq!((field.cursor(), field.anchor()), (0, 9));
        field.move_to(Reach::Right, false);
        assert_eq!(
            (field.cursor(), field.anchor()),
            (1, 1),
            "from the cursor, collapsing"
        );
        field.move_to(Reach::Left, false);
        field.move_to(Reach::Left, false);
        assert_eq!(field.cursor(), 0);
        field.move_to(Reach::End, false);
        field.move_to(Reach::Right, false);
        assert_eq!(field.cursor(), 14);
        field.select_all();
        assert_eq!((field.cursor(), field.anchor()), (14, 0));
    }

    #[test]
    fn backspace_and_delete_take_a_character_a_word_or_the_selection() {
        let mut field = at("one two three", 7, 7);
        field.backspace(false);
        assert_eq!(field.text(), "one tw three");
        field.backspace(true);
        assert_eq!((field.text(), field.cursor()), ("one  three", 4));
        field.delete(false);
        assert_eq!(field.text(), "one three");
        field.delete(true);
        assert_eq!(field.text(), "one ");
        field.select_all();
        field.delete(false);
        assert_eq!((field.text(), field.cursor()), ("", 0));
        // At the ends there is nothing to take.
        field.backspace(false);
        field.delete(true);
        assert_eq!(field.text(), "");
        let mut selected = at("abcd", 3, 1);
        selected.backspace(true);
        assert_eq!((selected.text(), selected.cursor()), ("ad", 1));
    }
}
