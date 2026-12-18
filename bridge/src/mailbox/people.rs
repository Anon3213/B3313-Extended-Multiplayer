//! Who the players are, as the game draws them, and the chat it shows.

use super::{Mailbox, RemoteSlot};
use crate::layout::{self, byte, len};
use crate::text::{self, ChatSize, NAME_BYTES, ROW_BYTES, TEXT_END};
use b3313_protocol::{GameSettings, Outfit, Role};
use std::io;

/// `people`, written by the bridge: the local player's role, each remote slot's role, the
/// three bytes of the session's game settings, the local player's name and each remote slot's,
/// the order to put names over Marios in, four spare bytes, then the sequence. Who the players
/// are is written apart from the order, which changes as they move, under the same sequence.
pub(super) const PEOPLE_ADDRESS: u32 = super::MAILBOX_ADDRESS + layout::MAILBOX_PEOPLE_OFFSET;
const PEOPLE_RECORD_SIZE: usize = len::PEOPLE_NAME_ORDER_OFFSET;
const NAME_ORDER_ADDRESS: u32 = PEOPLE_ADDRESS + layout::PEOPLE_NAME_ORDER_OFFSET;
/// The order's bytes: one for each slot, the last of them for none.
pub const NAME_ORDER_BYTES: usize = len::PLAYER_SLOTS;
/// The remote slots, nearest first, each its number plus one (`shown::name_order`).
pub type NameOrder = [u8; NAME_ORDER_BYTES];
/// `ping`: the player's round trip, as text of up to `PING_BYTES` less one characters.
const PING_ADDRESS: u32 = PEOPLE_ADDRESS + layout::PEOPLE_PING_OFFSET;
pub const PING_BYTES: usize = len::PING_BYTES;
pub type PingText = [u8; PING_BYTES];
const _: () = assert!(
    len::PEOPLE_NAME_ORDER_OFFSET + NAME_ORDER_BYTES <= len::PEOPLE_PING_OFFSET
        && len::PEOPLE_PING_OFFSET + PING_BYTES <= len::PEOPLE_SEQUENCE_OFFSET
        && len::PEOPLE_NAME_ORDER_OFFSET.is_multiple_of(4)
        && len::PEOPLE_PING_OFFSET.is_multiple_of(4)
        && NAME_ORDER_BYTES >= len::PUPPETS
);
pub(super) const PEOPLE_SEQUENCE_OFFSET: u32 = layout::PEOPLE_SEQUENCE_OFFSET;
const PEOPLE_LOCAL_NAME_OFFSET: usize = len::PEOPLE_LOCAL_NAME_OFFSET;
const PEOPLE_SETTINGS_OFFSET: usize = len::PEOPLE_SETTINGS_OFFSET;
/// The bytes of `settings` in `struct MpPeople`, before the local name.
const SETTINGS_BYTES: usize = PEOPLE_LOCAL_NAME_OFFSET - PEOPLE_SETTINGS_OFFSET;
const _: () = assert!(SETTINGS_BYTES == 3);
/// In a player's byte of `struct MpPeople`, beside the role in its low bits: that the high
/// four bits are the outfit they wear. Clear, as in a slot nobody is in, the game draws its own.
const PERSON_DRESSED: u8 = byte::PERSON_DRESSED;

/// A player as the game is told of them.
#[derive(Clone, Copy, Debug)]
pub struct Person<'a> {
    pub role: Role,
    pub outfit: Outfit,
    pub name: &'a str,
}
const PEOPLE_NAMES_OFFSET: usize = len::PEOPLE_NAMES_OFFSET;
/// A name for each remote slot; the role of the game's slot more than there are remote
/// players stays empty.
const PEOPLE_SLOTS: usize = len::PUPPETS;
const _: () = assert!(PEOPLE_NAMES_OFFSET + PEOPLE_SLOTS * NAME_BYTES == PEOPLE_RECORD_SIZE);
/// `chat`, written by the bridge: a count, how many of the newest rows to show, how many more
/// frames a line is being typed for, whether the text is large, a spare byte, a ring of rows,
/// then the line being typed.
const CHAT_ADDRESS: u32 = super::MAILBOX_ADDRESS + layout::MAILBOX_CHAT_OFFSET;
/// Where `shown` is in it; `typing` and `large` are the bytes after, and the three are
/// written as one word with the spare byte.
const CHAT_SHOWN_OFFSET: u32 = layout::CHAT_SHOWN_OFFSET;
const _: () = assert!(
    layout::CHAT_TYPING_OFFSET == CHAT_SHOWN_OFFSET + 1
        && layout::CHAT_LARGE_OFFSET == CHAT_SHOWN_OFFSET + 2
        && CHAT_SHOWN_OFFSET.is_multiple_of(4)
);
const CHAT_ROWS_ADDRESS: u32 = CHAT_ADDRESS + layout::CHAT_ROWS_OFFSET;
const CHAT_ROWS: u32 = layout::CHAT_ROWS;
const CHAT_DRAFT_ADDRESS: u32 = CHAT_ADDRESS + layout::CHAT_DRAFT_OFFSET;
/// The most rows the game shows at once.
pub const CHAT_SHOWN_MOST: u8 = byte::CHAT_SHOWN_MOST;
/// How many of its frames the game takes a line to be typed for, after being told one is: it
/// counts them down, and at 0 gives the controller back to Mario.
const TYPING_LEASE: u8 = byte::TYPING_LEASE;

impl<M: crate::ram::ProcessMemory> Mailbox<'_, M> {
    /// Tells the game who the players are: the local player, and the player in each remote
    /// slot, for the names it draws, its player list, and the colors each Mario wears.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn write_people(
        &self,
        local: &Person<'_>,
        others: &[(RemoteSlot, Person<'_>)],
        settings: GameSettings,
    ) -> io::Result<()> {
        // A slot nobody is in has no name: only the end code, as every byte of a name's field
        // after its characters is.
        let mut record = [TEXT_END; PEOPLE_RECORD_SIZE];
        let mut put = |who_at: usize, name_at: usize, person: &Person<'_>| {
            if let Some(byte) = record.get_mut(who_at) {
                let outfit = person.outfit.code() << byte::PERSON_OUTFIT_SHIFT;
                *byte = person.role.code() | PERSON_DRESSED | outfit;
            }
            if let Some(field) = record.get_mut(name_at..name_at + NAME_BYTES) {
                field.copy_from_slice(&text::field::<NAME_BYTES>(person.name));
            }
        };
        put(
            len::PEOPLE_LOCAL_ROLE_OFFSET,
            PEOPLE_LOCAL_NAME_OFFSET,
            local,
        );
        for (slot, person) in others {
            let index = usize::from(slot.index());
            let name_at = PEOPLE_NAMES_OFFSET + index * NAME_BYTES;
            put(len::PEOPLE_ROLES_OFFSET + index, name_at, person);
        }
        // The three bytes beside the roles are the settings: the flags, the knockback, and a
        // byte the game does not read.
        let [flags, knockback] = settings.encode();
        if let Some(bytes) =
            record.get_mut(PEOPLE_SETTINGS_OFFSET..PEOPLE_SETTINGS_OFFSET + SETTINGS_BYTES)
        {
            bytes.copy_from_slice(&[flags, knockback, 0]);
        }
        self.write_guarded(
            PEOPLE_ADDRESS,
            PEOPLE_ADDRESS + PEOPLE_SEQUENCE_OFFSET,
            &record,
        )
    }

    /// Tells the game in which order to put names over the other players' Marios: it draws
    /// them over the first few in view.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn write_name_order(&self, order: &NameOrder) -> io::Result<()> {
        self.write_guarded(
            NAME_ORDER_ADDRESS,
            PEOPLE_ADDRESS + PEOPLE_SEQUENCE_OFFSET,
            order,
        )
    }

    /// Tells the game the player's round trip to the server, as text its list of players
    /// shows beside them; empty, it shows none.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn write_ping(&self, text: &PingText) -> io::Result<()> {
        self.write_guarded(PING_ADDRESS, PEOPLE_ADDRESS + PEOPLE_SEQUENCE_OFFSET, text)
    }

    /// How many chat rows the bridges have written to `chat` since the game booted.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn chat_count(&self) -> io::Result<u32> {
        self.ram.read_u32(CHAT_ADDRESS)
    }

    /// Adds a row of chat after the `count` written so far, and returns the new count.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn write_chat_row(&self, count: u32, row: &[u8; ROW_BYTES]) -> io::Result<u32> {
        let stride = u32::try_from(ROW_BYTES).map_err(io::Error::other)?;
        self.ram
            .write(CHAT_ROWS_ADDRESS + (count % CHAT_ROWS) * stride, row)?;
        let count = count.wrapping_add(1);
        // Last, so the game never draws a half-written row.
        self.ram.write(CHAT_ADDRESS, &count.to_be_bytes())?;
        Ok(count)
    }

    /// Writes `row` over the newest row of chat, the last of the `count` written so far: for a
    /// row that counts something down, which would otherwise push the others off as it went.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn rewrite_chat_row(&self, count: u32, row: &[u8; ROW_BYTES]) -> io::Result<()> {
        self.rewrite_chat_rows(count, std::slice::from_ref(row))
    }

    /// Writes `rows`, newest first, over the newest rows of chat of the `count` written so
    /// far, and no more than the ring holds: for showing earlier rows where the newest were,
    /// while the player scrolls the chat back, and the newest again after.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn rewrite_chat_rows(&self, count: u32, rows: &[[u8; ROW_BYTES]]) -> io::Result<()> {
        let stride = u32::try_from(ROW_BYTES).map_err(io::Error::other)?;
        for (back, row) in (1..=CHAT_ROWS).zip(rows) {
            let slot = count.wrapping_sub(back) % CHAT_ROWS;
            self.ram.write(CHAT_ROWS_ADDRESS + slot * stride, row)?;
        }
        Ok(())
    }

    /// Has the game draw the newest `rows` rows of the chat, or none, in text of `size`. If
    /// `typing`, it also draws the line being typed under them, all in a box, and shows Mario
    /// no key or button, for the next `TYPING_LEASE` of its frames: so this is called again
    /// and again while a line is typed, and a bridge that stops calling it has stopped typing.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn show_chat(&self, rows: u8, typing: bool, size: ChatSize) -> io::Result<()> {
        let lease = if typing { TYPING_LEASE } else { 0 };
        let large = u8::from(size == ChatSize::Large);
        // A whole word, as every write is: the three, and the spare byte after them.
        self.ram.write(
            CHAT_ADDRESS + CHAT_SHOWN_OFFSET,
            &[rows.min(CHAT_SHOWN_MOST), lease, large, 0],
        )
    }

    /// Gives the game the line being typed, as the row it draws; an empty one for none, which
    /// has the game draw no box, though it may still be keeping the keys from Mario.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn write_chat_draft(&self, row: &[u8; ROW_BYTES]) -> io::Result<()> {
        self.ram.write(CHAT_DRAFT_ADDRESS, row)
    }
}
