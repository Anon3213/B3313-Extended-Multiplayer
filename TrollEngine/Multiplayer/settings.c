#include <PR/os_cont.h>

#include "sm64.h"
#include "game_init.h"
#include "ingame_menu.h"
#include "interaction.h"
#include "object_fields.h"

#include "Multiplayer/mailbox.h"
#include "Multiplayer/settings.h"

// How the session's host has the game play, as sm64coopdx's host settings (`Packet::Settings`,
// which the bridge writes into `MpPeople.settings`). Read only while a bridge holds its lease and
// has said who is here: alone, or once it has gone, the game plays as it always did. Bumping,
// knockback and names are decided in puppet.c and people.c; the star and the pause here, by
// two hooks (Multiplayer/hooks.asm).

// The level_update.c state pressed_pause reads, at the same place in every version.
#define DELAYED_WARP_OP (*(volatile s16 *) 0x8033B252)

s32 pressed_pause(void);
u32 interact_star_or_key(struct MarioState *m, u32 interactType, struct Object *o);

u32 mp_setting(s32 at) {
    if (gMpMailbox->bridgeLease == 0 || gMpMailbox->people.sequence == 0) {
        return 0;
    }
    return gMpMailbox->people.settings[at];
}

// The game's star and key interaction (its table of handlers names this in its place): with
// staying in the level set, the star is taken as one the game marks to leave no level, which it
// plays its own way for, the dance with no exit after. A grand star is left to end the game.
u32 mp_interact_star_or_key(struct MarioState *m, u32 interactType, struct Object *o) {
    if ((mp_setting(MP_SETTING_FLAGS) & MP_STAY_ON_STAR)
        && !(o->oInteractionSubtype & INT_SUBTYPE_GRAND_STAR)) {
        o->oInteractionSubtype |= INT_SUBTYPE_NO_EXIT;
    }
    return interact_star_or_key(m, interactType, o);
}

// play_mode_normal's question whether Start pauses the game (it calls this where it called
// pressed_pause): with pausing anywhere set, also while Mario cannot be touched or a warp's
// fade plays, as sm64coopdx's does; never in a dialog or with a warp about to begin.
s32 mp_pressed_pause(void) {
    if (pressed_pause()) {
        return TRUE;
    }
    return (mp_setting(MP_SETTING_FLAGS) & MP_PAUSE_ANYWHERE) && get_dialog_id() < 0
           && DELAYED_WARP_OP == 0 && (gPlayer1Controller->buttonPressed & START_BUTTON);
}
