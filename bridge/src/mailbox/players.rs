//! The players' slots: the state the game publishes of its own Mario, the other players shown
//! in it, the hits between them, where it drew their names, and the controller held for it.

use super::{Mailbox, RemoteSlot};
use crate::layout::{self, len};
use b3313_protocol::{PLAYER_STATE_SIZE, PlayerState};
use std::io;

/// `hitsOut`: hits the local player landed, written by the game.
const HITS_OUT_ADDRESS: u32 = super::MAILBOX_ADDRESS + layout::MAILBOX_HITS_OUT_OFFSET;
/// `hitsIn`: hits on the local player, written by the bridge.
const HITS_IN_ADDRESS: u32 = super::MAILBOX_ADDRESS + layout::MAILBOX_HITS_IN_OFFSET;
/// Each ring holds its count, then this many entries: slot, kind and two spare bytes.
const HIT_ENTRIES: u32 = layout::HIT_ENTRIES;
const HIT_ENTRY_SIZE: u32 = layout::HIT_SIZE;
pub(super) const LOCAL_PLAYER_ADDRESS: u32 = super::MAILBOX_ADDRESS + layout::MAILBOX_LOCAL_OFFSET;
pub(super) const SEQUENCE_OFFSET: u32 = layout::PLAYER_SLOT_SEQUENCE_OFFSET;
/// `nameTags` in the local slot, written by the game: which of its frames it wrote last, plus
/// one, or 0 in a game built before it said where it drew names; then each frame's tags of
/// slot, width, bottom and half the left, and whether the list of players was drawn.
const NAME_TAGS_ADDRESS: u32 = LOCAL_PLAYER_ADDRESS + layout::PLAYER_SLOT_NAME_TAGS_OFFSET;
const NAME_TAGS_RECORD_SIZE: usize = len::NAME_TAGS_SIZE;
const _: () = assert!(
    len::NAME_TAGS_FRAME_OFFSET == 0
        && len::TAG_FRAME_TAGS_OFFSET == 0
        && len::NAME_TAG_SLOT_OFFSET == 0
        && len::NAME_TAG_WIDTH_OFFSET == 1
        && len::NAME_TAG_Y_OFFSET == 2
        && len::NAME_TAG_HALF_X_OFFSET == 3
        && len::NAME_TAG_SIZE == 4
        && len::TAG_FRAME_LIST_OFFSET == len::NAME_TAGS * len::NAME_TAG_SIZE
        && len::NAME_TAGS_FRAMES_OFFSET + len::TAG_FRAMES * len::TAG_FRAME_SIZE
            == NAME_TAGS_RECORD_SIZE
);
// The state read from the local slot, which goes to the other players, ends before its tags.
const _: () = assert!(PLAYER_STATE_SIZE <= len::PLAYER_SLOT_NAME_TAGS_OFFSET);
const _: () = assert!(
    len::HIT_SLOT_OFFSET == 0
        && len::HIT_KIND_OFFSET == 1
        && len::HIT_SIZE == 4
        && len::HIT_RING_COUNT_OFFSET == 0
        && len::HIT_RING_ENTRIES_OFFSET == 4
);
/// `padIn`: buttons and a stick the game reads for a number of frames in place of its first
/// controller's, written by the bridge whole.
const PAD_IN_ADDRESS: u32 = super::MAILBOX_ADDRESS + layout::MAILBOX_PAD_IN_OFFSET;
const _: () = assert!(
    layout::PAD_IN_BUTTONS_OFFSET == 0
        && layout::PAD_IN_STICK_X_OFFSET == 2
        && layout::PAD_IN_STICK_Y_OFFSET == 3
        && layout::PAD_IN_FRAMES_OFFSET == 4
        && layout::PAD_IN_SIZE == 8
);

const EMPTY_STATE: PlayerState = [0; PLAYER_STATE_SIZE];

/// Buttons and a stick held for the game's first controller, for so many of its frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeldPad {
    /// The controller's buttons, as the game's `OSContPad` has them: A is 0x8000, B 0x4000.
    pub buttons: u16,
    /// The stick, right and up, as the controller reports it: about 80 at the edge.
    pub stick: [i8; 2],
    pub frames: u16,
}

/// A name the game drew lately, over the Mario of the player in `slot`: the box its text was
/// drawn in, in the game's pixels from the picture's left and up from its bottom, as
/// `struct MpNameTag` says it. `left` may be a pixel short of the text's, which the game
/// halves to fit a byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NameTag {
    pub slot: RemoteSlot,
    pub left: u16,
    pub bottom: u8,
    pub width: u8,
}

/// Where the game drew names in its last few frames (`struct MpNameTags`): each name drawn
/// over a Mario, and whether it drew the list of players, which is all names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NameTags {
    pub tags: Vec<NameTag>,
    pub list: bool,
}

impl<M: crate::ram::ProcessMemory> Mailbox<'_, M> {
    /// Reads the state this game publishes about its own Mario.
    ///
    /// Returns `None` until the game has published one, as before its first level, or if the
    /// game was writing it on every attempt; the next update will succeed.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn read_local_player(&self) -> io::Result<Option<PlayerState>> {
        Ok(self.read_local_published()?.map(|(state, _)| state))
    }

    /// Reads the state as `read_local_player` does, with how many times the game had
    /// published its Mario then, doubled: that count moves on in every frame in which the
    /// game runs its objects, and stands still while it is paused, between two areas, or at a
    /// menu after play.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn read_local_published(&self) -> io::Result<Option<(PlayerState, u32)>> {
        let read: Option<(PlayerState, u32)> =
            self.read_guarded_at(LOCAL_PLAYER_ADDRESS, LOCAL_PLAYER_ADDRESS + SEQUENCE_OFFSET)?;
        // The first byte is `active`: zero until the game has a Mario to tell of.
        Ok(read.filter(|(state, _)| state.first().is_some_and(|&active| active != 0)))
    }

    /// The game's count of the frames it has run, which goes on while it is paused and
    /// stands still only when the game does not run at all: it crashed, or its emulator is
    /// held. Not of the mailbox: the game's own, at one place in every version.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn frames_run(&self) -> io::Result<u32> {
        self.ram.read_u32(crate::ram::GLOBAL_TIMER_ADDRESS)
    }

    /// Shows another player in this game.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn write_remote_player(&self, slot: RemoteSlot, state: &PlayerState) -> io::Result<()> {
        self.write_guarded(slot.address(), slot.address() + SEQUENCE_OFFSET, state)
    }

    /// Removes another player from this game.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn clear_remote_player(&self, slot: RemoteSlot) -> io::Result<()> {
        self.write_remote_player(slot, &EMPTY_STATE)
    }

    /// How many hits the game has written to `hitsOut` since it booted.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn hits_out_count(&self) -> io::Result<u32> {
        self.ram.read_u32(HITS_OUT_ADDRESS)
    }

    /// Reads the hits the game wrote after the first `seen`, and returns them as (remote slot index,
    /// kind code) with the new count. Unchecked: the caller validates both.
    ///
    /// The game writes an entry before raising the count, so every entry below it is complete. If
    /// more than the ring holds were written since, the oldest are lost.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn read_hits_out(&self, seen: u32) -> io::Result<(Vec<(u8, u8)>, u32)> {
        let (entries, count) =
            self.read_ring::<{ len::HIT_SIZE }>(HITS_OUT_ADDRESS, HIT_ENTRIES, seen)?;
        let hits = entries
            .iter()
            .map(|&[slot, kind, ..]| (slot, kind))
            .collect();
        Ok((hits, count))
    }

    /// How many hits the bridges have written to `hitsIn` since the game booted.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn hits_in_count(&self) -> io::Result<u32> {
        self.ram.read_u32(HITS_IN_ADDRESS)
    }

    /// Adds a hit on the local player by the player shown in `attacker`, after the `count` written
    /// so far, and returns the new count. The entry goes in before the count rises, so the game
    /// never reads a half-written one.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn write_hit_in(&self, count: u32, attacker: RemoteSlot, kind: u8) -> io::Result<u32> {
        let entry = Self::hit_entry(HITS_IN_ADDRESS, count);
        self.ram.write(entry, &[attacker.index(), kind, 0, 0])?;
        let count = count.wrapping_add(1);
        self.ram.write(HITS_IN_ADDRESS, &count.to_be_bytes())?;
        Ok(count)
    }

    /// The address of entry `index` of the ring at `ring`; the index wraps within the ring.
    fn hit_entry(ring: u32, index: u32) -> u32 {
        ring + layout::HIT_RING_ENTRIES_OFFSET + (index % HIT_ENTRIES) * HIT_ENTRY_SIZE
    }

    /// Where the game drew the other players' names in its last few frames, or `None` from a
    /// game that does not say: one built before it did, or one that has drawn no frame of play
    /// yet. Read whole and unguarded, as the game writes it: of the frame it is drawing now,
    /// whose picture is not yet made, a tag may be missing, and the frames before are whole.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn name_tags(&self) -> io::Result<Option<NameTags>> {
        let mut record = [0; NAME_TAGS_RECORD_SIZE];
        self.ram.read(NAME_TAGS_ADDRESS, &mut record)?;
        if record.first().is_none_or(|&frame| frame == 0) {
            return Ok(None);
        }
        let frames = record
            .get(len::NAME_TAGS_FRAMES_OFFSET..)
            .unwrap_or_default();
        let mut told = NameTags::default();
        for frame in frames.as_chunks::<{ len::TAG_FRAME_SIZE }>().0 {
            let (tags, rest) = frame
                .split_at_checked(len::TAG_FRAME_LIST_OFFSET)
                .unwrap_or_default();
            told.list |= rest.first().is_some_and(|&list| list != 0);
            for &[slot, width, bottom, half_left] in tags.as_chunks::<{ len::NAME_TAG_SIZE }>().0 {
                // A tag of no width is none.
                if let Some(slot) = RemoteSlot::new(slot).filter(|_| width != 0) {
                    told.tags.push(NameTag {
                        slot,
                        left: u16::from(half_left) * 2,
                        bottom,
                        width,
                    });
                }
            }
        }
        Ok(Some(told))
    }

    /// Holds buttons and the stick for the game's first controller, which it reads in place
    /// of the controller's own for `pad.frames` of its frames; a hold of none lets go at once.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn hold_pad(&self, pad: &HeldPad) -> io::Result<()> {
        let [high, low] = pad.buttons.to_be_bytes();
        let [frames_high, frames_low] = pad.frames.to_be_bytes();
        let [x] = pad.stick[0].to_be_bytes();
        let [y] = pad.stick[1].to_be_bytes();
        // Whole, in one write, the frames last of it: the game never reads a new hold's
        // frames with the last one's buttons.
        self.ram.write(
            PAD_IN_ADDRESS,
            &[high, low, x, y, frames_high, frames_low, 0, 0],
        )
    }

    /// How many frames the game will still read the held controller for: what it has yet to
    /// count down of the hold last given it.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn pad_frames_left(&self) -> io::Result<u16> {
        const { assert!(layout::PAD_IN_FRAMES_OFFSET == 4) };
        // The frames are the upper half of the hold's second word.
        let frames = self
            .ram
            .read_u32(PAD_IN_ADDRESS + layout::PAD_IN_FRAMES_OFFSET)?;
        let [high, low, ..] = frames.to_be_bytes();
        Ok(u16::from_be_bytes([high, low]))
    }
}
