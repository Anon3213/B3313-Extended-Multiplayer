// clang-format off
// The link's contract: every number the recompiled game's own code must agree on with B3313
// Extended Multiplayer's bridge, protocol and server, each under the file that keeps it.
//
// Written by the test in bridge/src/mod_link/contract.rs from the Rust code: do not edit it. After
// a change to one of these, run that test with B3313_WRITE_LINK_HEADER set, and copy this file to the
// recompiled game's src/lua/b3313_link.h. LINK_VERSION goes up by one whenever the link's frames or
// the mod messages it carries change, so that the two programs tell each other apart.
#pragma once

#include <cstddef>
#include <cstdint>

namespace b3313_link {
    // bridge/src/mod_link.rs
    constexpr uint8_t link_version = 3;
    constexpr uint8_t kind_hello = 1;
    constexpr uint8_t kind_session = 2;
    constexpr uint8_t kind_refused = 3;
    constexpr uint8_t kind_chat_line = 4;
    constexpr uint8_t kind_chat_view = 5;
    constexpr uint8_t kind_notice = 6;
    constexpr uint8_t kind_players = 7;
    constexpr size_t secret_size = 16;
    constexpr uint8_t own_row = 255;
    constexpr uint8_t remote_slots = 15;
    constexpr size_t frame_most = 1170;
    constexpr size_t lane_bytes_most = 16384;
    constexpr char address_variable[] = "B3313_MOD_LINK";
    constexpr char secret_variable[] = "B3313_MOD_LINK_SECRET";
    constexpr char folder_variable[] = "B3313_SESSION_MODS";
    constexpr char list_variable[] = "B3313_SESSION_MOD_LIST";
    constexpr char mods_folder[] = "lua-mods";

    // protocol/src/mods.rs and offers.rs
    constexpr size_t mod_name_most = 64;
    constexpr size_t mods_most = 32;
    constexpr size_t mods_per_message = 8;
    constexpr size_t path_most = 8;
    constexpr size_t key_most = 64;
    constexpr size_t text_most = 256;
    constexpr size_t items_bytes_most = 1024;
    constexpr size_t items_most = 255;
    constexpr size_t payload_most = 1024;
    constexpr uint8_t kind_mods_run = 39;
    constexpr uint8_t kind_mods_shared = 40;
    constexpr uint8_t kind_mod_out = 41;
    constexpr uint8_t kind_mod_taken = 42;
    constexpr uint8_t kind_mod_in = 43;
    constexpr uint8_t kind_mod_applied = 44;
    constexpr uint8_t kind_mod_cast = 45;
    constexpr uint8_t kind_mario_out = 46;
    constexpr uint8_t kind_marios = 47;
    constexpr size_t mario_bytes = 48;
    constexpr size_t marios_most = 15;
    constexpr uint8_t nobody = 255;
    constexpr uint8_t table_key_integer = 0;
    constexpr uint8_t table_key_text = 1;
    constexpr uint8_t value_nil = 0;
    constexpr uint8_t value_false = 1;
    constexpr uint8_t value_true = 2;
    constexpr uint8_t value_integer = 3;
    constexpr uint8_t value_float = 4;
    constexpr uint8_t value_text = 5;
    constexpr uint8_t value_table = 6;
    constexpr uint8_t out_writes = 0;
    constexpr uint8_t out_seed = 1;
    constexpr uint8_t out_message = 2;
    constexpr uint8_t in_field = 0;
    constexpr uint8_t in_joined = 1;
    constexpr uint8_t in_left = 2;
    constexpr uint8_t in_authority = 3;
    constexpr uint8_t in_seed = 4;
    constexpr uint8_t in_message = 5;
    constexpr size_t bundle_most = 1048576;
    constexpr size_t offers_most = 32;
    constexpr size_t name_most = 63;
    constexpr size_t description_most = 799;
    constexpr uint8_t max_players = 16;
    constexpr uint8_t role_most = 2;

    // server/src/mods/shared.rs
    constexpr size_t table_bytes_most = 131072;
} // namespace b3313_link
