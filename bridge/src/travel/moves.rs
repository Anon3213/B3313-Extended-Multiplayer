//! What travel does to the game, and how it is done on the game itself.

use crate::game::{self, Area, GamePosition};
use crate::mailbox::{HeldPad, Mailbox};
use crate::ram::ProcessMemory;
use std::io;

/// What travel does to the game: the game's own state and controller, in tests a record.
pub trait Moves {
    /// # Errors
    /// Fails if the game's memory cannot be read.
    fn areas(&mut self) -> io::Result<Vec<Area>>;
    /// # Errors
    /// Fails if the game's memory cannot be written.
    fn start_level(&mut self, level: i16) -> io::Result<()>;
    /// # Errors
    /// Fails if the game's memory cannot be written.
    fn warp(&mut self, level: u8, area: u8, node: u8) -> io::Result<()>;
    /// # Errors
    /// Fails if the game's memory cannot be written.
    fn teleport(&mut self, to: GamePosition) -> io::Result<()>;
    /// # Errors
    /// Fails if the game's memory cannot be written.
    fn hold(&mut self, pad: HeldPad) -> io::Result<()>;
}

/// `Moves` on the game itself, through its RAM.
#[derive(Debug)]
pub struct GameMoves<'r, 'a, M> {
    pub mailbox: &'r Mailbox<'a, M>,
}

impl<M: ProcessMemory> Moves for GameMoves<'_, '_, M> {
    fn areas(&mut self) -> io::Result<Vec<Area>> {
        game::areas(self.mailbox.ram())
    }

    fn start_level(&mut self, level: i16) -> io::Result<()> {
        game::start_level(self.mailbox.ram(), level)
    }

    fn warp(&mut self, level: u8, area: u8, node: u8) -> io::Result<()> {
        game::warp(self.mailbox.ram(), level, area, node)
    }

    fn teleport(&mut self, to: GamePosition) -> io::Result<()> {
        game::teleport(self.mailbox.ram(), to)
    }

    fn hold(&mut self, pad: HeldPad) -> io::Result<()> {
        self.mailbox.hold_pad(&pad)
    }
}
