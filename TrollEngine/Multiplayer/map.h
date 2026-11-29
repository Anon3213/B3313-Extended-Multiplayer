#ifndef MULTIPLAYER_MAP_H
#define MULTIPLAYER_MAP_H

#include <PR/ultratypes.h>
#include <PR/gbi.h>

#include "config.h"

#include "Multiplayer/mailbox.h"

// Where the minimap's left edge is on the screen, which the chat keeps clear of.
#define MP_MAP_LEFT (SCREEN_WIDTH - 8 - MP_MAP_SIDE)

// Multiplayer/map.c: shows the minimap the bridge drew (struct MpMap).
extern const Gfx gMpMapDraw[];

#endif
