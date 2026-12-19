//! Connects a running B3313 emulator to multiplayer sessions, and readies the player's game
//! for one: builds its ROM, starts the emulator and joins, as the panel's Play page and
//! `b3313-bridge` both do, on Windows and on Linux. What needs the system's own calls, the
//! emulator's memory and the keys and mouse over its window, is in `process`, `keyboard`,
//! `pointer` and, on Linux, `x11`; the modules that need those are built where they are.

#[cfg(any(windows, target_os = "linux"))]
pub mod assist;
#[cfg(any(windows, target_os = "linux"))]
pub mod bot_games;
pub mod bots;
pub mod client;
pub mod digest;
#[cfg(any(windows, target_os = "linux"))]
pub mod emulator;
pub mod files;
pub mod game;
#[cfg(any(windows, target_os = "linux"))]
mod game_chat;
#[cfg(any(windows, target_os = "linux"))]
pub mod game_menu;
mod game_mode;
#[cfg(any(windows, target_os = "linux"))]
mod game_people;
pub mod game_setup;
pub mod host;
pub mod interpolation;
#[cfg(any(windows, target_os = "linux"))]
pub mod join;
pub mod json;
pub mod keyboard;
pub mod layout;
pub mod mailbox;
pub mod mcp;
pub mod minimap;
#[cfg(any(windows, target_os = "linux"))]
mod minimap_turn;
pub mod mod_link;
mod named;
pub mod object_motion;
pub mod objects;
pub mod pacing;
#[cfg(any(windows, target_os = "linux"))]
mod people;
pub mod picture;
pub mod player;
pub mod pointer;
#[cfg(any(windows, target_os = "linux"))]
pub mod process;
pub mod progress;
pub mod ram;
pub mod recomp;
#[cfg(windows)]
pub mod recomp_download;
#[cfg(any(windows, target_os = "linux"))]
pub mod server_mods;
pub mod session;
pub mod shown;
#[cfg(any(windows, target_os = "linux"))]
mod stars;
pub mod text;
#[cfg(any(windows, target_os = "linux"))]
mod timer;
#[cfg(any(windows, target_os = "linux"))]
mod tracking;
pub mod travel;
pub mod typing;
mod vitals;
#[cfg(target_os = "linux")]
mod x11;
