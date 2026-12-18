//! The link's header: every number the recompiled game's own code must agree on with the
//! bridge, the protocol and the server, written as C++ from the Rust that keeps each, so the
//! game includes it in place of copies of its own. A test holds the committed header to them.

use super::{
    ADDRESS_VARIABLE, FRAME_MOST, KIND_CHAT_COMMAND, KIND_CHAT_COMMANDS, KIND_CHAT_LINE,
    KIND_CHAT_VIEW, KIND_HELLO, KIND_MENU_LISTS, KIND_MENU_OPEN, KIND_MENU_STATE, KIND_NOTICE,
    KIND_PLAYERS, KIND_REFUSED, KIND_SAY, KIND_SESSION, KIND_SET, LANE_BYTES_MOST, LINK_VERSION,
    OWN_ROW, SECRET_SIZE, SECRET_VARIABLE,
};
use crate::game_menu;
use crate::mailbox::REMOTE_SLOTS;
use b3313_protocol::contract::{self, Number, Part};
use std::fmt::Write as _;
use std::path::Path;

/// Where the header is kept, from the bridge's folder.
const HEADER: &str = "link/b3313_link.h";
/// Set, the test writes the header afresh where it would fail it.
const WRITE_VARIABLE: &str = "B3313_WRITE_LINK_HEADER";

/// The bridge's part: the link's own frames, and the names the game is given.
fn bridge_part() -> Part {
    use Number::{Byte, Size, Text};
    vec![
        ("LINK_VERSION", Byte(LINK_VERSION)),
        ("KIND_HELLO", Byte(KIND_HELLO)),
        ("KIND_SESSION", Byte(KIND_SESSION)),
        ("KIND_REFUSED", Byte(KIND_REFUSED)),
        ("KIND_CHAT_LINE", Byte(KIND_CHAT_LINE)),
        ("KIND_CHAT_VIEW", Byte(KIND_CHAT_VIEW)),
        ("KIND_NOTICE", Byte(KIND_NOTICE)),
        ("KIND_PLAYERS", Byte(KIND_PLAYERS)),
        ("KIND_CHAT_COMMAND", Byte(KIND_CHAT_COMMAND)),
        ("KIND_CHAT_COMMANDS", Byte(KIND_CHAT_COMMANDS)),
        ("CHAT_COMMANDS_MOST", Size(super::commands::COMMANDS_MOST)),
        ("CHAT_COMMAND_NAME_MOST", Size(super::commands::NAME_MOST)),
        ("SECRET_SIZE", Size(SECRET_SIZE)),
        ("OWN_ROW", Byte(OWN_ROW)),
        ("REMOTE_SLOTS", Byte(REMOTE_SLOTS)),
        ("FRAME_MOST", Size(FRAME_MOST)),
        ("LANE_BYTES_MOST", Size(LANE_BYTES_MOST)),
        ("ADDRESS_VARIABLE", Text(ADDRESS_VARIABLE)),
        ("SECRET_VARIABLE", Text(SECRET_VARIABLE)),
        ("FOLDER_VARIABLE", Text(crate::server_mods::FOLDER_VARIABLE)),
        ("LIST_VARIABLE", Text(crate::server_mods::LIST_VARIABLE)),
        ("MODS_FOLDER", Text(crate::recomp::MODS)),
    ]
}

/// The part of the game's menu: its frames, the settings it names by number, and what a state
/// says by a number or a flag.
fn menu_part() -> Part {
    use Number::Byte;
    let typing = |most: u8| Byte(most);
    vec![
        ("KIND_MENU_STATE", Byte(KIND_MENU_STATE)),
        ("KIND_MENU_LISTS", Byte(KIND_MENU_LISTS)),
        ("KIND_SAY", Byte(KIND_SAY)),
        ("KIND_SET", Byte(KIND_SET)),
        ("KIND_MENU_OPEN", Byte(KIND_MENU_OPEN)),
        ("SET_MINIMAP", Byte(game_menu::SET_MINIMAP)),
        ("SET_TIMER", Byte(game_menu::SET_TIMER)),
        ("SET_LARGE_CHAT", Byte(game_menu::SET_LARGE_CHAT)),
        ("SET_CHAT_ON_HOVER", Byte(game_menu::SET_CHAT_ON_HOVER)),
        ("SET_CHAT_LINES", Byte(game_menu::SET_CHAT_LINES)),
        ("SET_CHAT_SECONDS", Byte(game_menu::SET_CHAT_SECONDS)),
        ("SET_CHAT_KEY", Byte(game_menu::SET_CHAT_KEY)),
        ("SET_MAP_KEY", Byte(game_menu::SET_MAP_KEY)),
        ("FLAG_MINIMAP", Byte(game_menu::FLAG_MINIMAP)),
        ("FLAG_TIMER", Byte(game_menu::FLAG_TIMER)),
        ("FLAG_LARGE_CHAT", Byte(game_menu::FLAG_LARGE_CHAT)),
        ("FLAG_CHAT_ON_HOVER", Byte(game_menu::FLAG_CHAT_ON_HOVER)),
        ("GAME_NONE", Byte(game_menu::GAME_NONE)),
        ("GAME_HIDE_AND_SEEK", Byte(game_menu::GAME_HIDE_AND_SEEK)),
        ("GAME_RACE", Byte(game_menu::GAME_RACE)),
        ("GAME_HUNT", Byte(game_menu::GAME_HUNT)),
        ("GAME_WHERE_AM_I", Byte(game_menu::GAME_WHERE_AM_I)),
        ("GAME_TAG", Byte(game_menu::GAME_TAG)),
        ("OUTFIT_UNKNOWN", Byte(game_menu::OUTFIT_UNKNOWN)),
        ("CHAT_LINES_LEAST", typing(crate::typing::CHAT_LINES_MIN)),
        ("CHAT_LINES_MOST", typing(crate::typing::CHAT_LINES_MAX)),
        (
            "CHAT_SECONDS_LEAST",
            typing(crate::typing::CHAT_SECONDS_MIN),
        ),
        ("CHAT_SECONDS_MOST", typing(crate::typing::CHAT_SECONDS_MAX)),
    ]
}

/// The server's part: what it keeps of a mod's tables.
fn server_part() -> Part {
    let most = b3313_server::TABLE_BYTES_MOST;
    vec![("TABLE_BYTES_MOST", Number::Size(most))]
}

/// The mailbox's part: what the game's mods read of the other players in this project's ROM,
/// whose mailbox and puppets the recompiled game runs as the console would.
fn mailbox_part() -> Part {
    /// Each number of the layout under its own name.
    macro_rules! words {
        ($($name:ident),* $(,)?) => {
            vec![$((stringify!($name), Number::Word(crate::layout::$name))),*]
        };
    }
    words![
        MAILBOX_ADDR,
        MAILBOX_MAGIC_OFFSET,
        MAILBOX_MAGIC,
        MAILBOX_VERSION_OFFSET,
        MAILBOX_VERSION,
        MAILBOX_BRIDGE_LEASE_OFFSET,
        MAILBOX_PLAYERS_OFFSET,
        MAILBOX_PEOPLE_OFFSET,
        PLAYER_SLOT_SIZE,
        PLAYER_SLOT_ACTIVE_OFFSET,
        PLAYER_SLOT_AREA_INDEX_OFFSET,
        PLAYER_SLOT_LEVEL_NUM_OFFSET,
        PLAYER_SLOT_POS_OFFSET,
        PLAYER_SLOT_ANGLE_OFFSET,
        PLAYER_SLOT_HEALTH_OFFSET,
        PEOPLE_LOCAL_NAME_OFFSET,
        PEOPLE_NAMES_OFFSET,
        PEOPLE_SETTINGS_OFFSET,
        PEOPLE_PING_OFFSET,
        PING_BYTES,
        NAME_BYTES,
        PRIVATE_ADDR,
        PUPPET_RUNTIME_SLOT,
        PUPPET_RUNTIME_SIZE,
        PUPPETS,
    ]
}

/// The header, each part under the file it is kept in, each name as the game writes it: the
/// Rust name in small letters.
fn render() -> String {
    let parts = [
        ("bridge/src/mod_link.rs", bridge_part()),
        ("bridge/src/game_menu.rs", menu_part()),
        ("TrollEngine/Multiplayer/mailbox.h", mailbox_part()),
        ("protocol/src/mods.rs and offers.rs", contract::part()),
        ("server/src/mods/shared.rs", server_part()),
    ];
    // Generated, so kept as written from formatters, which would part it from this test.
    let mut text = String::from(
        "// clang-format off\n\
         // The link's contract: every number the recompiled game's own code must agree on \
         with B3313\n\
         // Extended Multiplayer's bridge, protocol and server, each under the file that keeps \
         it.\n\
         //\n\
         // Written by the test in bridge/src/mod_link/contract.rs from the Rust code: do not \
         edit it. After\n\
         // a change to one of these, run that test with B3313_WRITE_LINK_HEADER set, and copy \
         this file to the\n\
         // recompiled game's src/lua/b3313_link.h. LINK_VERSION goes up by one whenever the \
         link's frames or\n\
         // the mod messages it carries change, so that the two programs tell each other apart.\n\
         #pragma once\n\
         \n\
         #include <cstddef>\n\
         #include <cstdint>\n\
         \n\
         namespace b3313_link {\n",
    );
    for (index, (source, part)) in parts.iter().enumerate() {
        if index > 0 {
            text.push('\n');
        }
        let _ = writeln!(text, "    // {source}");
        for (name, number) in part {
            let name = name.to_ascii_lowercase();
            let _ = match number {
                Number::Byte(value) => writeln!(text, "    constexpr uint8_t {name} = {value};"),
                Number::Size(value) => writeln!(text, "    constexpr size_t {name} = {value};"),
                Number::Word(value) => {
                    writeln!(text, "    constexpr uint32_t {name} = 0x{value:X};")
                }
                Number::Text(value) => writeln!(text, "    constexpr char {name}[] = \"{value}\";"),
            };
        }
    }
    text.push_str("} // namespace b3313_link\n");
    text
}

/// The committed header is the one the Rust code writes, so the game, once it has a copy,
/// agrees with this bridge on every number of the link.
#[test]
fn the_link_header_is_current() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(HEADER);
    let written = render();
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    if committed != written && std::env::var_os(WRITE_VARIABLE).is_some() {
        let wrote = std::fs::write(&path, &written);
        assert!(wrote.is_ok(), "cannot write {}: {wrote:?}", path.display());
        return;
    }
    assert!(
        committed == written,
        "{} is not current: run this test with {WRITE_VARIABLE} set",
        path.display()
    );
}

/// Every name is written once, as C++ takes a name.
#[test]
fn each_name_is_given_once() {
    let mut names: Vec<String> = render()
        .lines()
        .filter_map(|line| line.trim().strip_prefix("constexpr "))
        .filter_map(|line| {
            line.split(" = ")
                .next()?
                .split(' ')
                .nth(1)
                .map(str::to_owned)
        })
        .collect();
    let all = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), all);
}
