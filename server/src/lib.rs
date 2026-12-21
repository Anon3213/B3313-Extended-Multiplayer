//! Session server: admits up to `MAX_PLAYERS` bridges for each version of the game and relays
//! each one's state to the others playing that version.
//!
//! `Session` holds all the rules and does no I/O, so tests can drive it directly; `sessions`
//! keeps one for each game, and `serve` connects them to a socket, through the gate that every
//! packet passes first. What a session does is reported as `Event`s, each in a `Report` that
//! says which session, and `commands` is the one list of what can be typed at it.

pub mod address;
pub mod bans;
mod coins;
pub mod commands;
pub mod config;
pub mod console;
mod event;
mod game_settings;
mod gate;
pub mod health;
pub mod hide_and_seek;
pub mod hunt;
pub mod key_file;
mod kind;
mod limits;
mod mode;
mod mods;
pub mod movement;
pub mod objects;
pub mod people;
pub mod port_map;
pub mod progress;
pub mod race;
mod rules;
pub mod saving;
mod serve;
mod session;
mod sessions;
pub mod stars;
pub mod tag;
pub mod timer;
mod upnp;
pub mod where_am_i;

pub use config::Config;
pub use console::{Command, Order};
pub use event::{Event, HitRejection, Listed, Report, Status, TickReport, Trouble, span};
pub use kind::Kind;
pub use mods::{TABLE_BYTES_MOST, offered};
#[cfg(fuzzing)]
pub use upnp::fuzz_read_answer;

pub use serve::{StopOnDrop, Stopped, serve, serve_with_console};
pub use session::{
    FAR_UPDATE_TICKS, INTERACTION_REACH, OBJECT_REFRESH_TICKS, QUIET_RESEND_TICKS, SERVER_NAME,
    SETTLING_RESENDS, Session, TICK_INTERVAL, WORLD_RESEND_TICKS,
};
