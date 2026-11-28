//! Connects a running B3313 emulator to multiplayer sessions, and readies the player's game
//! for one: builds its ROM, starts the emulator and joins, as the panel's Play page and
//! `b3313-bridge` both do.

#[cfg(windows)]
pub mod assist;
#[cfg(windows)]
pub mod bot_games;
pub mod bots;
pub mod client;
#[cfg(windows)]
pub mod emulator;
pub mod files;
pub mod game;
pub mod game_setup;
pub mod host;
pub mod interpolation;
#[cfg(windows)]
pub mod join;
pub mod json;
pub mod keyboard;
pub mod layout;
pub mod mailbox;
pub mod minimap;
#[cfg(windows)]
mod minimap_turn;
pub mod object_motion;
pub mod objects;
pub mod pacing;
#[cfg(windows)]
mod people;
pub mod player;
pub mod pointer;
#[cfg(windows)]
pub mod process;
pub mod progress;
pub mod ram;
#[cfg(windows)]
pub mod session;
pub mod text;
pub mod travel;
pub mod typing;
