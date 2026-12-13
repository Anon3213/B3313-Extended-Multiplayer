//! The world the game generates its levels from, and the progress of its save.

use super::Mailbox;
use crate::layout::{self, len};
use b3313_protocol::{PROGRESS_SIZE, Progress, WorldInputs};
use std::io;

const LOCAL_WORLD_ADDRESS: u32 = super::MAILBOX_ADDRESS + layout::MAILBOX_LOCAL_WORLD_OFFSET;
const SESSION_WORLD_ADDRESS: u32 = super::MAILBOX_ADDRESS + layout::MAILBOX_SESSION_WORLD_OFFSET;
const WORLD_SEQUENCE_OFFSET: u32 = layout::WORLD_SEQUENCE_OFFSET;
/// `progressOut`, written by the game, and `progressIn`, by the bridge: the network part of a
/// progress block, the save file played and a spare byte, then the sequence.
const PROGRESS_OUT_ADDRESS: u32 = super::MAILBOX_ADDRESS + layout::MAILBOX_PROGRESS_OUT_OFFSET;
pub(super) const PROGRESS_IN_ADDRESS: u32 =
    super::MAILBOX_ADDRESS + layout::MAILBOX_PROGRESS_IN_OFFSET;
const PROGRESS_RECORD_SIZE: usize = len::PROGRESS_SEQUENCE_OFFSET;
pub(super) const PROGRESS_SEQUENCE_OFFSET: u32 = layout::PROGRESS_SEQUENCE_OFFSET;
const _: () = assert!(PROGRESS_SIZE + 2 == PROGRESS_RECORD_SIZE);
const _: () = assert!(PROGRESS_SIZE == len::PROGRESS_SAVE_FILE_OFFSET);

impl<M: crate::ram::ProcessMemory> Mailbox<'_, M> {
    /// Reads the world this game generated with before it had a session world, if it has one.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn read_local_world(&self) -> io::Result<Option<WorldInputs>> {
        let world: Option<WorldInputs> = self.read_guarded(
            LOCAL_WORLD_ADDRESS,
            LOCAL_WORLD_ADDRESS + WORLD_SEQUENCE_OFFSET,
        )?;
        // The first byte is `valid`: zero until the game has generated a level.
        Ok(world.filter(|world| world.first().is_some_and(|&valid| valid != 0)))
    }

    /// Reads the session's world as the game has it, `valid` byte and all, which may not be
    /// the one last written, as after a save state from before the session is loaded.
    ///
    /// Returns `None` if a write of it was under way on every attempt.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn read_session_world(&self) -> io::Result<Option<WorldInputs>> {
        self.read_guarded(
            SESSION_WORLD_ADDRESS,
            SESSION_WORLD_ADDRESS + WORLD_SEQUENCE_OFFSET,
        )
    }

    /// Gives the game the session's world, which it generates every later level from.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn write_session_world(&self, world: &WorldInputs) -> io::Result<()> {
        self.write_guarded(
            SESSION_WORLD_ADDRESS,
            SESSION_WORLD_ADDRESS + WORLD_SEQUENCE_OFFSET,
            world,
        )
    }

    /// Reads the progress of the save file the game last played in, with the file's number, 1
    /// to 4: the game publishes it as Mario updates, so it still stands outside a level.
    ///
    /// Returns `None` before any file has been played, or if the game was writing it on every
    /// attempt.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn read_progress_out(&self) -> io::Result<Option<(u8, Progress)>> {
        let record: Option<[u8; PROGRESS_RECORD_SIZE]> = self.read_guarded(
            PROGRESS_OUT_ADDRESS,
            PROGRESS_OUT_ADDRESS + PROGRESS_SEQUENCE_OFFSET,
        )?;
        Ok(record.and_then(|record| {
            let (block, rest) = record.split_first_chunk::<PROGRESS_SIZE>()?;
            let &save_file = rest.first()?;
            (save_file != 0).then(|| (save_file, Progress::from_bytes(*block)))
        }))
    }

    /// Gives the game the session's progress, to add to its save.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn write_session_progress(&self, progress: &Progress) -> io::Result<()> {
        let mut record = [0; PROGRESS_RECORD_SIZE];
        if let Some(block) = record.first_chunk_mut::<PROGRESS_SIZE>() {
            *block = *progress.bytes();
        }
        self.write_guarded(
            PROGRESS_IN_ADDRESS,
            PROGRESS_IN_ADDRESS + PROGRESS_SEQUENCE_OFFSET,
            &record,
        )
    }
}
