#ifndef MULTIPLAYER_MAILBOX_H
#define MULTIPLAYER_MAILBOX_H

#include <PR/ultratypes.h>
#include "types.h"

// External programs read and write this RAM directly, by the numbers in this file: after
// changing it, run scripts/make_layout.py, which writes them out for the bridge, and raise
// MP_MAILBOX_VERSION, which a bridge must find equal to its own. A change that only gives a
// meaning to bytes that games and bridges of before leave 0 and never read, as MpNameTags
// did, keeps the version, so that old and new still play together. It reads each `#define MP_...` that is a plain
// number, each member's offset from the note before it, and each struct's size from its
// check at the end of this file.
//
// Range chosen by surveying a running game for RAM it never touches.
// GhostPeach.asm reads a flag at 0x807D0000, between the mailbox and the game's private data.
#define MP_MAILBOX_ADDR 0x807C0200
// The multiplayer code segment; Multiplayer/segment.asm and boot.c must agree. It began at
// 0x807C8000, and has four times been brought down toward the mailbox when it filled: three
// times into room the mailbox had spare, and then by closing every gap between the
// mailbox's records. The mailbox ends where it begins, so the next time it fills, or the
// mailbox grows, something must move or shrink: see the second segment below.
#define MP_CODE_ADDR 0x807C56C0
#define MP_CODE_END 0x807CC000
// After the code, private object sync data (Multiplayer/objects.c); never loaded from the ROM.
#define MP_COPIES_ADDR 0x807CC000
#define MP_COPIES_END 0x807D0000
#define MP_PRIVATE_ADDR 0x807D0100
// struct MpPrivate (puppet.c) begins with one struct PuppetRuntime per puppet: its object, then
// the last whole copy of its slot. Tools and the recompiled game's mods read them at this stride.
#define MP_PUPPET_RUNTIME_SLOT 4
#define MP_PUPPET_RUNTIME_SIZE 0x84
#define MP_WORLD_STASH_ADDR 0x807D0A00
#define MP_OBJECT_IDS_ADDR 0x807D0C00
// A second segment loaded from the ROM, as the first is full: the font names and chat are
// drawn in, and the display lists that go with it and the minimap (Multiplayer/font.c,
// map.c). boot.c loads it and segment.asm must agree. It starts in the room the object
// numbers leave of theirs and runs into what was the front of the puppets' animation cache,
// which has what is left; every byte it takes is one the cache loses, so it holds only what
// the first cannot.
#define MP_CODE2_ADDR 0x807D1600
#define MP_CODE2_END 0x807D2040
// The font comes first in it. It is Multiplayer/font.bin: a byte for each cell's advance,
// then the texture, then its palettes.
#define MP_FONT_ADDR MP_CODE2_ADDR
// The minimap the bridge draws and the game shows (struct MpMap), never loaded from the ROM:
// after the second segment, in what was the front of the animation cache too. Halving the
// font's texture (Multiplayer/font.h) gave the cache back most of what the map took.
#define MP_MAP_ADDR 0x807D2040
#define MP_MAP_END 0x807D2870
#define MP_ANIM_CACHE_ADDR MP_MAP_END
// aiseg2p1's code starts here; see AI/ai segment.asm.
#define MP_ANIM_CACHE_END 0x807E0000

#define MP_MAILBOX_MAGIC 0x42334D50 // "B3MP"
#define MP_MAILBOX_VERSION 25
#define MP_PLAYER_SLOTS 16
// Every other player in a full session. Slot 15 stays unused.
#define MP_PUPPETS 15

// Where the game drew the other players' names in its last frames, so that the bridge can blank
// them in a picture of the game it gives a bot that is not to read them (bridge/src/bots/told.rs),
// with nothing changed in the game: before, the bridge had the game draw numbers for names a few
// frames while it took the picture, which whoever watched saw blink. A picture is of a frame or
// two before, so the game keeps its last MP_TAG_FRAMES frames' places, one after another in a
// ring, and the bridge blanks all of them. Written by the game in `local` alone, outside its
// sequence: the bridge reads the record whole, and of the frame being written it needs nothing.
#define MP_NAME_TAGS 6
#define MP_TAG_FRAMES 3
// One name drawn over a Mario: whose, and the box its text was drawn in. One of no width is
// none, as text drawn is at least its outline wide.
struct MpNameTag {
    /*0x0*/ u8 slot;  // The remote slot it is the name of.
    /*0x1*/ u8 width; // In pixels.
    /*0x2*/ u8 y;     // The text's lower edge, up from the screen's bottom.
    /*0x3*/ u8 halfX; // Its left edge, halved to fit a byte.
};
// One frame's names, and whether it drew the list of players, every name in which is a player's.
struct MpTagFrame {
    /*0x00*/ struct MpNameTag tags[MP_NAME_TAGS];
    /*0x18*/ u8 list;
    /*0x19*/ u8 pad[3];
};
struct MpNameTags {
    // Which of `frames` the game wrote last, plus one. A game built before this record leaves it
    // 0, and its bridge has it draw numbers for names to keep them from a picture.
    /*0x00*/ u8 frame;
    /*0x01*/ u8 pad[3];
    /*0x04*/ struct MpTagFrame frames[MP_TAG_FRAMES];
};

// One player's visible state. In `players`, external programs write it, so the game validates every
// field before using it. In `local`, the game publishes its own Mario in the same format.
//
// Writer and reader run at the same time, so `sequence` guards each slot: the writer makes it odd
// before changing the fields and even again after. A reader keeps its copy only if the sequence was
// even and unchanged around the copy.
struct MpPlayerSlot {
    /*0x00*/ u8 active;
    /*0x01*/ u8 areaIndex;
    /*0x02*/ s16 levelNum;
    /*0x04*/ Vec3f pos;
    /*0x10*/ Vec3s angle;
    /*0x16*/ s16 animID;
    /*0x18*/ s16 animFrame;
    // The numbered object Mario stands on (Multiplayer/objects.c), or 0, and where on it: his
    // place from the object's, turned back by the way the object faces. A platform is not where
    // every game has it: each runs its own, begun when that game came to the area. So a player
    // riding one is drawn on each game's own copy of it, not at `pos`, which may be in the air.
    /*0x1A*/ u16 platform;
    /*0x1C*/ Vec3s platformOffset;
    // Written by bridges, never by the game, which leaves them 0 in `local` and never reads
    // them: a bridge puts them in each state it sends, and they travel in the protocol's
    // `PlayerState` (`b3313_protocol::Vitals`). `health` is 0 when not told, else one more
    // than the wedges of the player's power meter (1 to 9); `deaths` counts the times their
    // Mario died since their bridge began, wrapping.
    /*0x22*/ u8 health;
    /*0x23*/ u8 deaths;
    // In `local` alone: see struct MpNameTags. Unused in `players`, whose writer leaves it 0.
    /*0x24*/ struct MpNameTags nameTags;
    /*0x7C*/ u32 sequence;
};

// Attacks that landed, as the protocol's HitKind codes. The victim's game decides their effect.
#define MP_HIT_PUNCH 1
#define MP_HIT_KICK 2
#define MP_HIT_TRIP 3
#define MP_HIT_ENTRIES 8

// One attack: in `hitsOut`, the local player hit the player in remote slot `slot`; in `hitsIn`,
// the player in remote slot `slot` hit the local player. Readers validate both fields.
struct MpHit {
    /*0x0*/ u8 slot;
    /*0x1*/ u8 kind;
    /*0x2*/ u8 pad[2];
};

// A ring with one writer, which fills entry `count % MP_HIT_ENTRIES` and then raises `count`, so
// every entry below `count` is complete. A reader keeps its own count of the entries it has taken.
struct MpHitRing {
    /*0x00*/ u32 count;
    /*0x04*/ struct MpHit entries[MP_HIT_ENTRIES];
};

// The tracker floats, in the order Multiplayer/world.c lists them.
#define MP_TRACKER_FLOATS 69

// Everything B3313 reads to generate a level, so that every player can generate the same one.
// In `localWorld`, the game publishes the values it generated with while it had no session world.
// In `sessionWorld`, the bridge writes the session's values, which the game swaps in while it
// generates a level. Guarded by `sequence` like a player slot.
struct MpWorld {
    /*0x000*/ u8 valid;
    /*0x001*/ u8 nightModeSetting;
    /*0x002*/ u16 personalizationRandSeed;
    /*0x004*/ u16 trackerFlags;
    /*0x006*/ u16 totalStars;
    /*0x008*/ u16 redStars;
    /*0x00A*/ u8 rtcHour;
    /*0x00B*/ u8 rtcMinute;
    /*0x00C*/ u8 rtcSecond;
    /*0x00D*/ u8 pad[3];
    /*0x010*/ f32 trackers[MP_TRACKER_FLOATS];
    /*0x124*/ u8 reserved[0x13C - 0x124];
    /*0x13C*/ u32 sequence;
};

// Object sync names objects by their spawn-order number (Multiplayer/objects.c), from 1 to at most
// one per pool slot. Masks hold one bit per number, bit `n % 8` of byte `n / 8`; bit 0 is unused.
#define MP_OBJECT_IDS 240
#define MP_OBJECT_MASK_BYTES 32
#define MP_OBJECTS_IN_ENTRIES 64
#define MP_INTERACTION_ENTRIES 16

// MpObjectState flags: how the owner's copy of an object is right now.
#define MP_OBJECT_INTANGIBLE (1 << 0)
#define MP_OBJECT_RENDERED (1 << 1)  // GRAPH_RENDER_ACTIVE
#define MP_OBJECT_INVISIBLE (1 << 2) // GRAPH_RENDER_INVISIBLE
// The object has spawned enemies that are still about, so copies keep running their own behavior
// to spawn theirs, and follow only where the owner's is and how it looks.
#define MP_OBJECT_PARENT (1 << 3)
// The upper half of the flags: for a spawned enemy, the kind games make for themselves that it
// is, from 1 (Multiplayer/objects.c), or 0.
#define MP_OBJECT_KIND_SHIFT 4
#define MP_OBJECT_KIND_MASK 0xF
// In a spawner's state, where there is no kind: every enemy it has spawned and still has is of
// a kind games make for themselves. Its copies then do as it does and do not run: run, each
// would decide by its own Mario whether its enemies are loaded, and an enemy made there from
// the owner's state would be unloaded again by a spawner whose Mario is far off.
#define MP_OBJECT_REPLICATES (1 << MP_OBJECT_KIND_SHIFT)

// One synced object's state, which its owner's game publishes and every other game mirrors. The
// part from `id` on is what travels over the network; the bridge fills in the level and area.
struct MpObjectState {
    /*0x00*/ s16 levelNum;
    /*0x02*/ u8 areaIndex;
    /*0x03*/ u8 pad;
    /*0x04*/ u16 id;
    /*0x06*/ u16 action;
    /*0x08*/ Vec3f pos;
    /*0x14*/ f32 velY;
    /*0x18*/ f32 forwardVel;
    /*0x1C*/ s16 faceYaw;
    /*0x1E*/ s16 moveYaw;
    /*0x20*/ s16 facePitch;
    /*0x22*/ s16 faceRoll;
    /*0x24*/ u16 timer;
    /*0x26*/ u8 subAction;
    /*0x27*/ s8 health;
    /*0x28*/ s16 scale[3]; // In 256ths.
    /*0x2E*/ s8 animIndex; // Into the object's own oAnimations, or -1.
    /*0x2F*/ u8 opacity;
    /*0x30*/ s16 animFrame;
    /*0x32*/ u8 flags;
    /*0x33*/ u8 check; // A byte of the object's behavior: a state is only for one of the same.
    /*0x34*/ u32 behParams; // oBehParams: what a spawner remembers, and what a spawned enemy is.
};

// A claim on a copy of an object another game runs, which the local Mario attacked or picked up,
// with the oInteractStatus the touch gave it: the game runs the object itself from then on, and
// the server makes it the owner. Readers validate both fields.
struct MpInteraction {
    /*0x0*/ s16 levelNum;
    /*0x2*/ u8 areaIndex;
    /*0x3*/ u8 pad;
    /*0x4*/ u16 id;
    /*0x6*/ u16 pad2;
    /*0x8*/ u32 status;
};

// A ring like MpHitRing.
struct MpInteractionRing {
    /*0x00*/ u32 count;
    /*0x04*/ struct MpInteraction entries[MP_INTERACTION_ENTRIES];
};

// Spawned enemies gone from the game that runs them, by name (Multiplayer/objects.c), as a ring
// like MpHitRing: in `childrenGoneOut` the game reports its own, so the server hears at once.
// Readers validate the names.
#define MP_NAME_ENTRIES 32
struct MpNameRing {
    /*0x00*/ u32 count;
    /*0x04*/ u16 names[MP_NAME_ENTRIES];
};

// The spawned enemies alive in an area, by name, as the games that run them last said: the
// server's whole list, which the bridge writes when it changes and now and then. A game removes
// its copy of another game's enemy that is not in it. Being the whole list, one that is lost on
// the way is made good by the next, where word of each enemy's going could be lost for good.
// `count` is MP_LIVE_UNKNOWN when there are too many to list. Guarded by `sequence` like a
// player slot.
#define MP_LIVE_CHILDREN 48
#define MP_LIVE_UNKNOWN 0xFF
struct MpLiveChildren {
    /*0x00*/ s16 levelNum;
    /*0x02*/ u8 areaIndex;
    /*0x03*/ u8 count;
    /*0x04*/ u16 names[MP_LIVE_CHILDREN];
    /*0x64*/ u32 sequence;
};

// Which objects of an area the local game runs for everyone, and which their owners have reported
// gone. Written by the bridge from the server's word, guarded by `sequence` like a player slot.
struct MpObjectsOwned {
    /*0x00*/ s16 levelNum;
    /*0x02*/ u8 areaIndex;
    /*0x03*/ u8 pad;
    /*0x04*/ u8 owned[MP_OBJECT_MASK_BYTES];
    /*0x24*/ u8 gone[MP_OBJECT_MASK_BYTES];
    /*0x44*/ u8 reserved[0x4C - 0x44];
    /*0x4C*/ u32 sequence;
};

// States from other objects' owners, as a ring like MpHitRing. The game applies each entry once.
struct MpObjectsIn {
    /*0x000*/ u32 count;
    /*0x004*/ struct MpObjectState entries[MP_OBJECTS_IN_ENTRIES];
};

// What the local game publishes each frame: the state of every synced object it owns, and which
// synced objects of the area are gone here. Guarded by `sequence`, which comes first because the
// bridge reads only the first `count` states.
struct MpObjectsOut {
    /*0x00*/ u32 sequence;
    /*0x04*/ s16 levelNum;
    /*0x06*/ u8 areaIndex;
    /*0x07*/ u8 pad;
    /*0x08*/ u16 count;
    /*0x0A*/ u16 pad2;
    /*0x0C*/ u8 gone[MP_OBJECT_MASK_BYTES];
    /*0x2C*/ struct MpObjectState states[MP_OBJECT_IDS];
};

// The bytes of a save file that hold stars: courseStars through extraStars. B3313's later courses
// run on past courseStars into courseCoinScores, which it never uses for coins.
#define MP_STAR_BYTES 58
// The save flags that are progress: the caps, keys, doors, DDD, the moat, the 50-star door and the
// castle's secret stars. The rest belong to the player, such as where their lost cap is, or are not
// known to be progress. The protocol keeps the same (SHARED_SAVE_FLAGS), which the bridge checks.
#define MP_SHARED_SAVE_FLAGS 0x1F10FFFE

// A save file's progress, which players share (Multiplayer/progress.c). In `progressOut`, the game
// publishes its current file's; in `progressIn`, the bridge writes the session's, which the game
// adds to its file. The part through `betaKeys` travels over the network. Guarded by `sequence`
// like a player slot.
struct MpProgress {
    /*0x00*/ u32 flags; // Save flags shared by everyone; see MP_SHARED_SAVE_FLAGS.
    /*0x04*/ u8 stars[MP_STAR_BYTES];
    /*0x3E*/ u16 keyFlags;
    /*0x40*/ u16 betaKeys; // B3313's beta keys, which it keeps outside the save file.
    /*0x42*/ u8 saveFile;  // In `progressOut`: the file last played in, 1 to 4; 0 before one is.
    /*0x43*/ u8 pad;
    /*0x44*/ u32 sequence;
};

// Coins collected, which players share (Multiplayer/objects.c): in `coinsOut` the local Mario's, in
// `coinsIn` other players' in this level. `name` is the coin's, or 0 if it has none. In `coinsOut`,
// `value` is the low byte of the coin's oDamageOrCoinValue, which B3313's own coins make 0 or less:
// one of 0 or less counts for nobody else, and the game tells of none worth more than
// MP_MAX_COIN_VALUE, which no coin is. In `coinsIn`, a coin worth nothing is
// one collected before this game came to the area, and one worth more than MP_MAX_COIN_VALUE one
// collected now that counts for nobody else: both go, uncounted, and the first is owed if it is not
// here yet. Readers validate every field.
#define MP_COIN_ENTRIES 16
// The most a coin is worth, a blue coin's 5 with room to spare; anything more is not a coin. The
// protocol keeps the same (MAX_COIN_VALUE), which the bridge checks.
#define MP_MAX_COIN_VALUE 10
struct MpCoin {
    /*0x0*/ s16 levelNum;
    /*0x2*/ u8 areaIndex;
    /*0x3*/ u8 value;
    /*0x4*/ u16 name;
    /*0x6*/ u16 pad;
};

// A ring like MpHitRing.
struct MpCoinRing {
    /*0x00*/ u32 count;
    /*0x04*/ struct MpCoin entries[MP_COIN_ENTRIES];
};

// Text the bridge writes is plain characters, the codes 0x20 to 0x7E, ending in a zero, as
// memory nobody has written does. The game draws it in its own font (Multiplayer/people.c),
// after replacing any code that font has no glyph for.
#define MP_TEXT_END 0
// A name: up to 16 characters and the end code, padded.
#define MP_NAME_BYTES 20
// What a player may do, as the protocol's Role codes.
#define MP_ROLE_PLAYER 0
#define MP_ROLE_MODERATOR 1
#define MP_ROLE_HOST 2
// A player's byte in MpPeople holds more than the role, in its low two bits: MP_PERSON_DRESSED
// says the high four bits are the outfit they chose, a row of sPlayerColors in puppet.c. It
// is clear in a slot nobody is in and outside a session, where Mario wears the game's own.
#define MP_ROLE_MASK 0x03
#define MP_PERSON_DRESSED 0x08
#define MP_PERSON_OUTFIT_SHIFT 4

// Who the players are: the local player's name and role, and those of the player in each remote
// slot, in the slots' order. Written by the bridge, guarded by `sequence` like a player slot.
//
// `nameOrder` is the remote slots by how near their players are to the local Mario, nearest
// first, each as its number plus one: the game draws names over the first MP_NAME_TAGS of them
// it has in view. The bridge writes it apart from the rest, as players move, under the same
// sequence. It is where the sixteenth slot's name was, which no player ever had, so a bridge
// of before leaves it 0, and the game then goes by the slots' order.
//
// `ping` is the local player's round trip to the server, in milliseconds, as text the list of
// players shows beside them; empty, as from a bridge of before, it shows none. The bridge
// writes it apart from the rest too. The others' round trips are the server's alone.
//
// `settings` is how the session's host has the game play (`Packet::Settings`), as the bridge
// writes it with the rest: byte 0 has a bit set for each choice that is not the usual one (1:
// no bumping, 2: stay in the level after a star, 4: pause anywhere, 8: skip the intro, 16: no
// nametags), byte 1 is the knockback (0 normal, 1 weak, 2 strong) and byte 2 is 0, unused.
// A bridge that was sent none writes 0 in all three, the game as it plays alone.
#define MP_PING_BYTES 4
struct MpPeople {
    /*0x000*/ u8 localRole;
    /*0x001*/ u8 roles[MP_PLAYER_SLOTS];
    /*0x011*/ u8 settings[3];
    /*0x014*/ u8 localName[MP_NAME_BYTES];
    /*0x028*/ u8 names[MP_PUPPETS][MP_NAME_BYTES];
    /*0x154*/ u8 nameOrder[MP_PLAYER_SLOTS];
    /*0x164*/ u8 ping[MP_PING_BYTES];
    /*0x168*/ u32 sequence;
};

// The chat as the game shows it: the bridge cuts each line into rows short enough for the
// chat's corner of the screen and writes them into a ring like MpHitRing. `shown` is how many
// of the newest rows to draw now, which the bridge sets when a row arrives and clears a few
// seconds later: the game cannot time that, as its own rate varies with the emulator.
//
// The player types a line on the PC's keyboard, which the bridge reads, as the game has none.
// While they do, `draft` is that line as it stands, with its prompt and cursor, and `typing`
// is not 0: the game draws the chat as a box with the draft under its rows, and keeps the
// controller from Mario (mp_read_pads in Multiplayer/people.c). `typing` counts frames, as
// `bridgeLease` does: the bridge sets it to MP_TYPING_LEASE again and again and the game
// counts it down, so that a bridge that was killed does not leave the controls dead.
//
// `large`, if not 0, has the game draw the rows and the draft at twice the font's size, for a
// player who chose large chat text; names and the player list stay as they are.
#define MP_CHAT_ROWS 8
// A row: up to 51 characters and the end code. The bridge cuts rows by their width in the
// font, to MP_CHAT_ROW_PIXELS at most, which the chat's box is made as wide as; in large text,
// to MP_CHAT_ROW_PIXELS_LARGE, drawn twice as wide, which keeps the box short of the minimap
// in the lower right (Multiplayer/map.c).
#define MP_CHAT_ROW_BYTES 52
#define MP_CHAT_ROW_PIXELS 200
#define MP_CHAT_ROW_PIXELS_LARGE 115
#define MP_CHAT_SHOWN_MOST 6
// About a second of play.
#define MP_TYPING_LEASE 30

// Where the game draws text, in pixels of its 320 by 240 picture from the lower left. Given here
// for the bridge, which blanks the chat and the list out of a bot's picture, fits the player's
// own row of the list and finds the chat under the pointer by them.
//
// The font's cells (Multiplayer/font.h; scripts/make_font.py packs font.bin in them): 96, of 7
// by 12 pixels, 16 to a row of its texture; a line of text is a pixel more than a cell.
#define MP_FONT_CELLS 96
#define MP_FONT_COLUMNS 16
#define MP_CELL_WIDTH 7
#define MP_CELL_HEIGHT 12
#define MP_LINE_HEIGHT 13
typedef char MpLineHeightCheck[MP_LINE_HEIGHT == MP_CELL_HEIGHT + 1 ? 1 : -1];
// The chat is in the lower left corner, clear of the camera's mark in the lower right: the row
// being typed at MP_CHAT_DRAFT_BOTTOM, and over it the rows, the newest lowest. The strip
// behind the row being typed reaches MP_CHAT_PAD above and below the row and stops MP_CHAT_GAP
// short of the rows above; the box they are all in reaches MP_CHAT_SIDE past the text at each
// side (Multiplayer/people.c).
#define MP_CHAT_LEFT 12
#define MP_CHAT_DRAFT_BOTTOM 17
#define MP_CHAT_PAD 3
#define MP_CHAT_GAP 2
#define MP_CHAT_SIDE 5
// The list of players: two columns of eight rows, the first row's text MP_LIST_TOP up, below
// the HUD's own row at the top of the screen; its shade reaches MP_LIST_SHADE_EDGE past the
// text. In a row, the name starts MP_LIST_NAME_LEFT in, after the mark, and the local player's
// round trip ends MP_LIST_PING_RIGHT in, clear of a place as wide as "13-11".
#define MP_LIST_LEFT 20
#define MP_LIST_TOP 176
#define MP_LIST_COLUMN_ROWS 8
#define MP_LIST_NAME_LEFT 9
#define MP_LIST_PING_RIGHT 100
#define MP_LIST_SHADE_EDGE 6

struct MpChat {
    /*0x000*/ u32 count;
    /*0x004*/ u8 shown;
    /*0x005*/ u8 typing;
    /*0x006*/ u8 large;
    /*0x007*/ u8 pad;
    /*0x008*/ u8 rows[MP_CHAT_ROWS][MP_CHAT_ROW_BYTES];
    /*0x1A8*/ u8 draft[MP_CHAT_ROW_BYTES];
};

// Buttons and a stick held for the game's first controller by a program on the PC, through
// its bridge: a bot (bridge/src/bots.rs), or the bridge's own travel (bridge/src/travel.rs).
// While `frames` is not 0 the game reads them in place of the controller's own and counts it
// down once a frame (mp_read_pads in Multiplayer/people.c), so a hold lasts as many frames as
// it says; the game drops it, as it does the rest, when its bridge's lease runs out. The
// bridge writes the record whole, in one write.
struct MpPadIn {
    /*0x0*/ u16 buttons;
    /*0x2*/ s8 stickX;
    /*0x3*/ s8 stickY;
    /*0x4*/ u16 frames;
    /*0x6*/ u16 pad;
};

// The minimap in the lower right corner, which the bridge draws whole from the area's walls and
// where the players are, and the game only shows (Multiplayer/map.c): a square picture of
// MP_MAP_SIDE pixels, 4 bits each, which are colors of `palette`, and the palette, in the
// game's 16-bit colors. Neither is in the mailbox, which has no room left, but at MP_MAP_ADDR.
// The game shows it while `shown` is not 0, the bridge's lease lasts and `people` has been
// written whole (its `sequence` even and not 0), and not while the player list is held.
#define MP_MAP_SIDE 64
#define MP_MAP_COLORS 16
struct MpMap {
    // Two pixels a byte, the left one in the high four bits, row by row from the top.
    /*0x000*/ u8 pixels[MP_MAP_SIDE * MP_MAP_SIDE / 2];
    /*0x800*/ u16 palette[MP_MAP_COLORS];
    /*0x820*/ u32 shown;
    /*0x824*/ u32 pad;
};

// How many frames of the game a bridge's word that it is here lasts: about five seconds of
// play, and two in the test emulators, which run faster. The game cannot time it otherwise.
#define MP_BRIDGE_LEASE 150
// In a record about a place: no level, so the game, which is always in one, ignores the record.
#define MP_NO_LEVEL (-1)

struct MpMailbox {
    /*0x0000*/ u32 magic;
    /*0x0004*/ u32 version;
    // Frames left before the game takes its bridge for gone. The bridge sets it to
    // MP_BRIDGE_LEASE each time it draws the other players, and the game counts it down each
    // frame it reads its controllers in, paused or not; at 0 it removes what the session left for it to act on (mp_read_pads),
    // as a bridge does when it leaves, since one that was killed could not. It keeps, on purpose,
    // `sessionWorld`, which it goes on generating levels from. 0 before any bridge.
    /*0x0008*/ u32 bridgeLease;
    // Which version of B3313 this is, by its number in scripts/game_versions.py: players can
    // share a session only if their games are the same. Set at boot, with the magic.
    /*0x000C*/ u32 game;
    // The records follow one another with no room kept between them: the room there was is
    // the code segment's now, which starts where the mailbox ends. Every place below is
    // written out for the bridge by scripts/make_layout.py, so nothing else needs to know one.
    /*0x0010*/ struct MpHitRing hitsOut; // Written by the game.
    /*0x0034*/ struct MpHitRing hitsIn; // Written by the bridge.
    /*0x0058*/ struct MpPlayerSlot local;
    /*0x00D8*/ struct MpPlayerSlot players[MP_PLAYER_SLOTS];
    /*0x08D8*/ struct MpWorld localWorld;
    /*0x0A18*/ struct MpWorld sessionWorld;
    /*0x0B58*/ struct MpObjectsOwned objectsOwned; // Written by the bridge.
    /*0x0BA8*/ struct MpObjectsIn objectsIn; // Written by the bridge.
    /*0x19AC*/ struct MpInteractionRing interactionsOut; // Written by the game.
    /*0x1A70*/ struct MpNameRing childrenGoneOut; // Written by the game.
    /*0x1AB4*/ struct MpLiveChildren liveChildren; // Written by the bridge.
    /*0x1B1C*/ struct MpObjectsOut objectsOut; // Written by the game.
    /*0x4FC8*/ struct MpProgress progressOut; // Written by the game.
    /*0x5010*/ struct MpProgress progressIn; // Written by the bridge.
    /*0x5058*/ struct MpCoinRing coinsOut; // Written by the game.
    /*0x50DC*/ struct MpCoinRing coinsIn; // Written by the bridge.
    // How many entries of `coinsIn` the game has taken, which it writes each frame it runs:
    // the bridge adds no more than the ring holds beyond it, so a level's worth of coins sent
    // at once, to a game that has just come there, is not lost.
    /*0x5160*/ u32 coinsInTaken;
    // How many times the game has loaded an area, which puts every coin of it back. The
    // server tells a game which coins of an area were collected before it came; the bridge
    // passes that on only when the area was loaded since it last did, as the server tells it
    // again after a pause too, and a coin's name is not always one coin's alone.
    /*0x5164*/ u32 areaLoads;
    // How many entries of `objectsIn` the game has taken, as `coinsInTaken` is of `coinsIn`:
    // the bridge gives no more than the ring holds beyond it, so that a game held up for a
    // few frames is not written over before it has read.
    /*0x5168*/ u32 objectsInTaken;
    // Written by the bridge: `areaLoads` as it was when the bridge passed on the server's
    // word on the area's earlier coins, plus one, or 0 for never. A bridge started beside a
    // game that is already in a session reads from it that the game has had that word for
    // the area as it is loaded now, which nothing else of the game says.
    /*0x516C*/ u32 earlierCoinsTold;
    /*0x5170*/ struct MpPeople people; // Written by the bridge.
    /*0x52DC*/ struct MpChat chat; // Written by the bridge.
    /*0x54B8*/ struct MpPadIn padIn; // Written by the bridge.
};

// Compile-time size checks: a negative array size fails the build.
typedef char MpNameTagSizeCheck[sizeof(struct MpNameTag) == 0x4 ? 1 : -1];
typedef char MpTagFrameSizeCheck[sizeof(struct MpTagFrame) == 0x1C ? 1 : -1];
typedef char MpNameTagsSizeCheck[sizeof(struct MpNameTags) == 0x58 ? 1 : -1];
typedef char MpPlayerSlotSizeCheck[sizeof(struct MpPlayerSlot) == 0x80 ? 1 : -1];
typedef char MpWorldSizeCheck[sizeof(struct MpWorld) == 0x140 ? 1 : -1];
typedef char MpHitSizeCheck[sizeof(struct MpHit) == 0x4 ? 1 : -1];
typedef char MpInteractionSizeCheck[sizeof(struct MpInteraction) == 0xC ? 1 : -1];
typedef char MpCoinSizeCheck[sizeof(struct MpCoin) == 0x8 ? 1 : -1];
typedef char MpHitRingSizeCheck[sizeof(struct MpHitRing) == 0x24 ? 1 : -1];
typedef char MpObjectStateSizeCheck[sizeof(struct MpObjectState) == 0x38 ? 1 : -1];
typedef char MpInteractionRingSizeCheck[sizeof(struct MpInteractionRing) == 0xC4 ? 1 : -1];
typedef char MpObjectsOwnedSizeCheck[sizeof(struct MpObjectsOwned) == 0x50 ? 1 : -1];
typedef char MpObjectsInSizeCheck[sizeof(struct MpObjectsIn) == 0xE04 ? 1 : -1];
typedef char MpObjectsOutSizeCheck[sizeof(struct MpObjectsOut) == 0x34AC ? 1 : -1];
typedef char MpLiveChildrenSizeCheck[sizeof(struct MpLiveChildren) == 0x68 ? 1 : -1];
typedef char MpNameRingSizeCheck[sizeof(struct MpNameRing) == 0x44 ? 1 : -1];
typedef char MpProgressSizeCheck[sizeof(struct MpProgress) == 0x48 ? 1 : -1];
typedef char MpCoinRingSizeCheck[sizeof(struct MpCoinRing) == 0x84 ? 1 : -1];
typedef char MpPeopleSizeCheck[sizeof(struct MpPeople) == 0x16C ? 1 : -1];
typedef char MpChatSizeCheck[sizeof(struct MpChat) == 0x1DC ? 1 : -1];
typedef char MpPadInSizeCheck[sizeof(struct MpPadIn) == 0x8 ? 1 : -1];
typedef char MpMapSizeCheck[sizeof(struct MpMap) == 0x828 ? 1 : -1];
// The map fits between the second segment and the animation cache, which starts aligned as
// its animations are.
typedef char MpMapEndCheck[MP_MAP_ADDR == MP_CODE2_END && MP_MAP_ADDR + sizeof(struct MpMap) <= MP_MAP_END
                                   && MP_ANIM_CACHE_ADDR % 16 == 0
                               ? 1
                               : -1];
typedef char MpMailboxSizeCheck[sizeof(struct MpMailbox) == 0x54C0 ? 1 : -1];
// A place written beside a member is what the bridge reads and writes at: one that is wrong
// would have the two sides of the mailbox disagree, in silence.
#define MP_PLACE_OF(member) ((u32) & (((struct MpMailbox *) 0)->member))
typedef char MpMailboxPlacesCheck[MP_PLACE_OF(hitsIn) == 0x0034 && MP_PLACE_OF(local) == 0x0058
                                          && MP_PLACE_OF(players) == 0x00D8
                                          && MP_PLACE_OF(localWorld) == 0x08D8
                                          && MP_PLACE_OF(sessionWorld) == 0x0A18
                                          && MP_PLACE_OF(objectsOwned) == 0x0B58
                                          && MP_PLACE_OF(objectsIn) == 0x0BA8
                                          && MP_PLACE_OF(interactionsOut) == 0x19AC
                                          && MP_PLACE_OF(childrenGoneOut) == 0x1A70
                                          && MP_PLACE_OF(liveChildren) == 0x1AB4
                                          && MP_PLACE_OF(objectsOut) == 0x1B1C
                                          && MP_PLACE_OF(progressOut) == 0x4FC8
                                          && MP_PLACE_OF(progressIn) == 0x5010
                                          && MP_PLACE_OF(coinsOut) == 0x5058
                                          && MP_PLACE_OF(coinsIn) == 0x50DC
                                          && MP_PLACE_OF(coinsInTaken) == 0x5160
                                          && MP_PLACE_OF(people) == 0x5170
                                          && MP_PLACE_OF(chat) == 0x52DC
                                          && MP_PLACE_OF(padIn) == 0x54B8
                                      ? 1
                                      : -1];
// The mailbox must end before the multiplayer code, which ends before GhostPeach.asm's flag at
// 0x807D0000.
typedef char MpMailboxEndCheck[MP_MAILBOX_ADDR + sizeof(struct MpMailbox) <= MP_CODE_ADDR ? 1 : -1];
typedef char MpCodeEndCheck[MP_CODE_END <= MP_COPIES_ADDR && MP_COPIES_END <= 0x807D0000 ? 1 : -1];

#define gMpMailbox ((struct MpMailbox *) MP_MAILBOX_ADDR)
#define gMpMap ((struct MpMap *) MP_MAP_ADDR)

#endif
