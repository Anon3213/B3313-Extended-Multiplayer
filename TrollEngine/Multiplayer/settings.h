#ifndef MULTIPLAYER_SETTINGS_H
#define MULTIPLAYER_SETTINGS_H

#include <PR/ultratypes.h>

// The session's settings (Multiplayer/settings.c): byte `at` of `MpPeople.settings`, or 0 while
// no bridge has said who is here.
#define MP_SETTING_FLAGS 0
#define MP_SETTING_KNOCKBACK 1
#define MP_NO_BUMPING 1
#define MP_STAY_ON_STAR 2
#define MP_PAUSE_ANYWHERE 4
#define MP_NO_NAMETAGS 16
u32 mp_setting(s32 at);

#endif
