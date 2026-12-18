#include "sm64.h"
#include "area.h"
#include "engine/graph_node.h"
#include "engine/math_util.h"
#include "game_init.h"
#include "game/main.h"
#include "game/memory.h"
#include "interaction.h"
#include "level_update.h"
#include "object_fields.h"
#include "object_helpers.h"
#include "object_list_processor.h"
#include "rendering_graph_node.h"
#include "sounds.h"

#include "Multiplayer/mailbox.h"
#include "Multiplayer/objects.h"
#include "Multiplayer/progress.h"
#include "Multiplayer/settings.h"

// Animations 0xD1-0xD5, which Mario/anims.asm adds after the ROM's own table.
#define EXTRA_MARIO_ANIMS 5

#define ANIM_CACHE_ENTRIES 32
#define ANIM_CACHE_SIZE (MP_ANIM_CACHE_END - MP_ANIM_CACHE_ADDR)
// The PI DMA needs 8-byte aligned RAM; 16 keeps every animation on a cache line.
#define ANIM_ALIGNMENT 16

struct PuppetRuntime {
    struct Object *object;
    struct MpPlayerSlot slot; // Last consistent copy of this puppet's mailbox slot.
};

struct AnimCacheEntry {
    s16 animID;
    u8 inUse; // Whether a puppet has played it since the frame began.
    // One more than the animation that a puppet drawn with this one is waiting for, or 0.
    u8 wanted;
    struct Animation *anim;
};

// Mario's animations load into one shared buffer, so puppets keep their own copies here, one per
// animation however many puppets play it, in the order they were loaded. When one does not fit,
// those no puppet played in the frame are dropped at the start of the next, before any puppet
// runs, and the rest are moved together to make room. A puppet whose new animation has no room
// yet is drawn with its last one meanwhile, which stays for as long as dropping it would still
// not make the room. At first the whole cache was emptied instead: fifteen puppets changing among
// 48 animations then emptied it four times a second, and one of them was hidden in 4.5% of
// frames.
struct AnimCache {
    u32 used;
    s32 count;
    s32 compactPending;
    struct DmaHandlerList list;
    struct AnimCacheEntry entries[ANIM_CACHE_ENTRIES];
};

struct MpPrivate {
    struct PuppetRuntime puppets[MP_PUPPETS];
    struct AnimCache animCache;
    // How many entries of the mailbox's `hitsIn` ring have been taken.
    u32 hitsInTaken;
    // Whether the current swing has already hit each puppet, so one swing lands once per player.
    u8 swingLanded[MP_PUPPETS];
    // Which controllers the game reads, as last seen while it read them; see
    // restore_controllers.
    u8 controllerBits;
    // The camera's field of view, in degrees, as of the last Mario drawn; Multiplayer/people.c
    // places names with it.
    f32 fov;
    // The game's frame count when another player's punch last opened a combo on the local
    // Mario, and that player's remote slot, in punchedBy; see take_hit.
    u32 punchedAt;
    // The game's frame count when take_hits last ran; see there.
    u32 hitsTakenAt;
    u8 punchedBy;
};

// In RAM the survey found zeroed, so this needs no initialization at boot.
#define sPrivate ((struct MpPrivate *) MP_PRIVATE_ADDR)
// World.c keeps its stash right after this.
typedef char MpPrivateSizeCheck[sizeof(struct MpPrivate) <= MP_WORLD_STASH_ADDR - MP_PRIVATE_ADDR
                                    ? 1
                                    : -1];

// What the game's own door action marks on a door as Mario starts through it, which the door
// opens on: pulled toward him, or pushed away (in the game's sDoorActions).
#define DOOR_PULLED 0x00010000
#define DOOR_PUSHED 0x00020000
// How far past touching a door, and above or below it, a player starting through it may be.
#define DOOR_REACH 100.0f
#define DOOR_HEIGHT 200.0f

// How far past touching a punch, kick or trip reaches.
#define HIT_REACH 60.0f
// Half the arc in front of Mario that his punches and kicks reach, as for the game's own enemies.
#define STRIKE_ARC 0x2AAA
// Trips sweep a wider arc, as in the game's own interactions.
#define TRIP_ARC 0x4000

// Health wedges a kick or trip takes; the game adds half again when Mario has no cap. A punch
// takes none, and only makes him flinch: see take_hit.
#define HIT_DAMAGE 1
// A punch's knockback, as a share of the game's own: about 24 units of slide where the
// game's is 160 (it starts at 16 a frame and keeps nine tenths of it each frame), so that
// after two punches Mario is still within the kick's reach of one who stood touching him:
// 74 units for the two radii, 48, and HIT_REACH to spare.
#define PUNCH_KNOCKBACK 0.15f
// For how many frames after a punch other players' swings land through the flinch, which is
// a knockback the game makes Mario invulnerable for: long enough for the second punch and the
// kick of a combo.
#define PUNCH_COMBO_FRAMES 45
// A puppet fades in when it appears and out when it goes, by this much opacity a frame: about
// half a second at the game's usual rate.
#define FADE_STEP 17
#define OPAQUE 255
// In Mario's model state, what says he is see-through, as under the vanish cap; the low byte is
// how opaque he still is.
#define MODEL_STATE_ALPHA 0x100
// Tools that test a running game, and the recompiled game's mods, read puppets at this stride, the
// object first and the slot at MP_PUPPET_RUNTIME_SLOT. The size leaves no room for padding, so the
// slot is there while it follows the object in struct PuppetRuntime above.
typedef char PuppetRuntimeSizeCheck[sizeof(struct PuppetRuntime) == MP_PUPPET_RUNTIME_SIZE
    && MP_PUPPET_RUNTIME_SIZE == MP_PUPPET_RUNTIME_SLOT + sizeof(struct MpPlayerSlot) ? 1 : -1];
// The engine's dma_read rounds a load up to 16 bytes, past the size the cache checks room for:
// it stays in the cache only while both its ends are 16-byte aligned, and Troll Engine's code
// begins where it ends.
typedef char AnimCacheAlignCheck[(MP_ANIM_CACHE_ADDR & 15) == 0 && (MP_ANIM_CACHE_END & 15) == 0
                                     ? 1
                                     : -1];

extern const BehaviorScript bhvMpPuppet[];
extern void bhv_mario_update(void);
// The game's own, which Mario's model calls as it is drawn; trollfinity.asm lacks them.
extern Gfx *geo_mirror_mario_set_alpha(s32 callContext, struct GraphNode *node, Mat4 *mtx);
extern Gfx *geo_switch_mario_cap_effect(s32 callContext, struct GraphNode *node, Mat4 *mtx);
extern Gfx *geo_switch_mario_hand_grab_pos(s32 callContext, struct GraphNode *node, Mat4 *mtx);
extern s32 mario_anim_load_patchable_table(struct DmaHandlerList *list, s32 index);
extern u32 mario_patchable_table_TWO[];
extern struct Object *try_to_spawn_object(s16 offsetY, f32 scale, struct Object *parent, s32 model,
                                          const BehaviorScript *behavior);
extern void push_mario_out_of_object(struct MarioState *m, struct Object *o, f32 padding);
// The steps of the game's own take_damage_and_knock_back, which Troll Engine does not map.
extern s32 take_damage_from_interact_object(struct MarioState *m);
extern u32 determine_knockback_action(struct MarioState *m, s32 damage);
extern s32 drop_and_set_mario_action(struct MarioState *m, u32 action, u32 actionArg);
extern void play_sound(s32 soundBits, f32 *pos);

static s32 anim_count(void) {
    return (s32) gMarioState->animList->dmaTable->count + EXTRA_MARIO_ANIMS;
}

static s32 is_slot_valid(struct MpPlayerSlot *slot) {
    return mp_is_finite(slot->pos[0]) && mp_is_finite(slot->pos[1])
        && mp_is_finite(slot->pos[2]) && slot->animID >= 0 && slot->animID < anim_count();
}

// `animID` must already be validated.
static u32 anim_size(s32 animID) {
    struct DmaTable *table = gMarioState->animList->dmaTable;

    if ((u32) animID < table->count) {
        return table->anim[animID].size;
    }
    return mario_patchable_table_TWO[(animID - table->count) * 2 + 1];
}

static u32 anim_cache_align(u32 offset) {
    return (offset + ANIM_ALIGNMENT - 1) & ~(ANIM_ALIGNMENT - 1);
}

// Moves a cached animation down to `to`, which may overlap where it is, and returns it there.
static struct Animation *anim_cache_move(struct Animation *from, struct Animation *to, u32 size) {
    u32 *source = (u32 *) from;
    u32 *destination = (u32 *) to;
    u32 moved = (u32) from - (u32) to;
    u32 i;

    // Lowest word first, so an overlapping move never reads a word it has written.
    for (i = 0; i < (size + 3) / 4; i++) {
        destination[i] = source[i];
    }
    // Its tables are in the animation itself, so their pointers move with it.
    to->values = (void *) ((u32) to->values - moved);
    to->index = (void *) ((u32) to->index - moved);
    return to;
}

// Drops the animations no puppet played in the frame just ended and moves the rest together.
// Only at the start of a frame: every puppet then takes its animation's new place before it is
// drawn.
static void anim_cache_compact(struct AnimCache *cache) {
    struct AnimCacheEntry *entry;
    struct Animation *to;
    u32 used = 0;
    u32 start;
    s32 kept = 0;
    s32 i;

    for (i = 0; i < cache->count; i++) {
        entry = &cache->entries[i];
        if (!entry->inUse) {
            continue;
        }
        start = anim_cache_align(used);
        to = (struct Animation *) (MP_ANIM_CACHE_ADDR + start);
        if (to != entry->anim) {
            entry->anim = anim_cache_move(entry->anim, to, anim_size(entry->animID));
        }
        used = start + anim_size(entry->animID);
        cache->entries[kept] = *entry;
        kept++;
    }
    cache->used = used;
    cache->count = kept;
    cache->compactPending = FALSE;
}

// Keeps each animation a puppet is drawn with only for want of another, if dropping it would
// still leave no room for the one wanted: the puppet then goes on being drawn with it.
static void anim_cache_keep_held(struct AnimCache *cache) {
    struct AnimCacheEntry *entry;
    u32 kept = 0;
    u32 wanted;
    s32 i;

    for (i = 0; i < cache->count; i++) {
        if (cache->entries[i].inUse) {
            kept += anim_cache_align(anim_size(cache->entries[i].animID));
        }
    }
    for (i = 0; i < cache->count; i++) {
        entry = &cache->entries[i];
        if (entry->inUse || entry->wanted == 0) {
            continue;
        }
        wanted = anim_cache_align(anim_size(entry->wanted - 1));
        if (kept + wanted <= ANIM_CACHE_SIZE) {
            kept += wanted;
        } else {
            entry->inUse = TRUE;
            kept += anim_cache_align(anim_size(entry->animID));
        }
    }
}

// Starts a frame: makes room if an animation did not fit in the last one, and forgets which
// animations that frame's puppets played.
static void anim_cache_begin_frame(void) {
    struct AnimCache *cache = &sPrivate->animCache;
    s32 i;

    if (cache->compactPending) {
        anim_cache_keep_held(cache);
        anim_cache_compact(cache);
    }
    for (i = 0; i < cache->count; i++) {
        cache->entries[i].inUse = FALSE;
        cache->entries[i].wanted = 0;
    }
}

// The animation `animID` if it is cached, for a puppet to be drawn with while it waits for
// `wantedID`, which is already validated. It is not counted as played.
static struct Animation *anim_cache_hold(s32 animID, s32 wantedID) {
    struct AnimCache *cache = &sPrivate->animCache;
    s32 i;

    for (i = 0; i < cache->count; i++) {
        if (cache->entries[i].animID == animID) {
            cache->entries[i].wanted = wantedID + 1;
            return cache->entries[i].anim;
        }
    }
    return NULL;
}

// Returns NULL if the animation does not fit this frame; room is made at the start of the next.
static struct Animation *anim_cache_get(s32 animID) {
    struct AnimCache *cache = &sPrivate->animCache;
    struct Animation *anim;
    u32 size = anim_size(animID);
    u32 start = anim_cache_align(cache->used);
    s32 i;

    for (i = 0; i < cache->count; i++) {
        if (cache->entries[i].animID == animID) {
            cache->entries[i].inUse = TRUE;
            return cache->entries[i].anim;
        }
    }

    // Entries the Mario table leaves empty never load.
    if (size == 0 || size > ANIM_CACHE_SIZE) {
        return NULL;
    }
    if (cache->count >= ANIM_CACHE_ENTRIES || start + size > ANIM_CACHE_SIZE) {
        cache->compactPending = TRUE;
        return NULL;
    }

    anim = (struct Animation *) (MP_ANIM_CACHE_ADDR + start);
    cache->list.dmaTable = gMarioState->animList->dmaTable;
    cache->list.bufTarget = anim;
    cache->list.currentAddr = NULL; // Forces the DMA: this destination is always fresh.
    if (!mario_anim_load_patchable_table(&cache->list, animID)) {
        return NULL;
    }
    // A loaded animation holds offsets from its own start; the renderer expects pointers.
    anim->values = (void *) VIRTUAL_TO_PHYSICAL((u8 *) anim + (u32) anim->values);
    anim->index = (void *) VIRTUAL_TO_PHYSICAL((u8 *) anim + (u32) anim->index);

    cache->entries[cache->count].animID = animID;
    cache->entries[cache->count].inUse = TRUE;
    cache->entries[cache->count].wanted = 0;
    cache->entries[cache->count].anim = anim;
    cache->count++;
    cache->used = start + size;
    return anim;
}

// The fields the game uses, from `active` to the end of `platformOffset`, are these halfwords.
#define SLOT_FIELD_HALVES ((u32) & ((struct MpPlayerSlot *) 0)->health / sizeof(u16))

// Copies the fields the game uses, a halfword at a time. Every access is volatile, so none moves
// across the sequence reads.
static void copy_slot_fields(volatile struct MpPlayerSlot *to, volatile struct MpPlayerSlot *from) {
    volatile u16 *source = (volatile u16 *) from;
    volatile u16 *destination = (volatile u16 *) to;
    u32 i;

    for (i = 0; i < SLOT_FIELD_HALVES; i++) {
        destination[i] = source[i];
    }
}

// How `platform` is turned, tilt and all, as the game turns its model and its floors
// (obj_build_transform_from_pos_and_angle), into `turn`, whose place part is not used. Built
// here, as the platform's own transform may be scaled, or old for one far from Mario.
static void platform_turn(Mat4 turn, struct Object *platform) {
    Vec3s angle;

    angle[0] = platform->oFaceAnglePitch;
    angle[1] = platform->oFaceAngleYaw;
    angle[2] = platform->oFaceAngleRoll;
    mtxf_rotate_zxy_and_translate(turn, &platform->oPosX, angle);
}

// Where `pos` is on `platform`: from the platform's place, turned back by the way it faces and
// tilts, so it holds on a platform that turns or tips. The turn is a rotation, whose transpose
// turns back.
static void to_platform(Vec3s offset, struct Object *platform, Vec3f pos) {
    Mat4 turn;
    Vec3f away;
    s32 i;

    platform_turn(turn, platform);
    away[0] = pos[0] - platform->oPosX;
    away[1] = pos[1] - platform->oPosY;
    away[2] = pos[2] - platform->oPosZ;
    for (i = 0; i < 3; i++) {
        offset[i] = mp_saturate_s16(turn[i][0] * away[0] + turn[i][1] * away[1]
                                    + turn[i][2] * away[2]);
    }
}

// The place `offset` on this game's `platform`: the reverse of to_platform.
static void from_platform(Vec3f pos, struct Object *platform, Vec3s offset) {
    Mat4 turn;
    Vec3f on;

    platform_turn(turn, platform);
    vec3s_to_vec3f(on, offset);
    linear_mtxf_mul_vec3f(turn, pos, on);
    vec3f_add(pos, &platform->oPosX);
}

// Returns FALSE, leaving `copy` unchanged, if the bridge was writing the slot.
static s32 read_remote_slot(struct MpPlayerSlot *copy, volatile struct MpPlayerSlot *slot) {
    struct MpPlayerSlot fresh;
    u32 sequence = slot->sequence;

    if (sequence & 1) {
        return FALSE;
    }
    copy_slot_fields(&fresh, slot);
    if (slot->sequence != sequence) {
        return FALSE;
    }
    *copy = fresh;
    return TRUE;
}

// One frame of a puppet whose player is no longer here to draw, or has nothing to be drawn with:
// it fades where it last stood, in its last pose, and is then hidden, and removed if its player
// has left the session.
static void fade_out(struct Object *puppet, s32 hasLeft) {
    struct GraphNodeObject *gfx = &puppet->header.gfx;
    struct Animation *anim = NULL;

    if ((gfx->node.flags & GRAPH_RENDER_ACTIVE) && puppet->oOpacity > FADE_STEP) {
        // Its last animation must stay cached for as long as it is drawn with it.
        anim = anim_cache_get(gfx->animInfo.animID);
    }
    if (anim == NULL) {
        gfx->node.flags &= ~GRAPH_RENDER_ACTIVE;
        puppet->oOpacity = 0;
        if (hasLeft) {
            obj_mark_for_deletion(puppet);
        }
        return;
    }
    gfx->animInfo.curAnim = anim;
    puppet->oOpacity -= FADE_STEP;
}

// A door opens in the game of the player going through it, which marks it so as Mario starts
// through; nothing tells any other game. So when a puppet starts going through a door, as its
// animation shows, this marks the nearest closed door it can be at, and the door opens here too.
// Mario stands to go through a star door, in the animation he looks about in first person with,
// and walks into any other: each animation opens only its own kind of door. A player looking
// about beside a star door opens it so in the others' games, which nothing tells apart.
static void open_door_for(struct Object *puppet, s32 animID) {
    struct ObjectNode *list;
    struct ObjectNode *node;
    struct Object *door;
    struct Object *nearest = NULL;
    f32 dx, dz, distance, reach;
    f32 best = 0.0f;
    s32 i;

    for (i = 0; i < NUM_OBJ_LISTS; i++) {
        list = &gObjectLists[i];
        for (node = list->next; node != list; node = node->next) {
            door = (struct Object *) node;
            if (!(door->oInteractType & (INTERACT_DOOR | INTERACT_WARP_DOOR))
                || (animID == MARIO_ANIM_FIRST_PERSON)
                       != ((door->oInteractionSubtype & INT_SUBTYPE_STAR_DOOR) != 0)
                || door->oAction != 0 || (door->activeFlags & ACTIVE_FLAG_FAR_AWAY)
                || door->oPosY - puppet->oPosY > DOOR_HEIGHT
                || puppet->oPosY - door->oPosY > DOOR_HEIGHT) {
                continue;
            }
            dx = door->oPosX - puppet->oPosX;
            dz = door->oPosZ - puppet->oPosZ;
            distance = dx * dx + dz * dz;
            reach = door->hitboxRadius + puppet->hitboxRadius + DOOR_REACH;
            if (distance < reach * reach && (nearest == NULL || distance < best)) {
                nearest = door;
                best = distance;
            }
        }
    }
    if (nearest != NULL) {
        nearest->oInteractStatus |=
            animID == MARIO_ANIM_PULL_DOOR_WALK_IN ? DOOR_PULLED : DOOR_PUSHED;
    }
}

void mp_puppet_update(void) {
    struct Object *puppet = gCurrentObject;
    s32 index = puppet->oBehParams2ndByte;
    struct MpPlayerSlot *slot = &sPrivate->puppets[index].slot;
    struct GraphNodeObject *gfx = &puppet->header.gfx;
    struct Animation *anim = NULL;
    struct Object *platform;
    s32 wasDrawn = gfx->node.flags & GRAPH_RENDER_ACTIVE;
    s32 isNewAnim = TRUE;

    // On a torn read, showing the last consistent state for one more frame is harmless.
    read_remote_slot(slot, &gMpMailbox->players[index]);

    if (slot->active && slot->levelNum == gCurrLevelNum && slot->areaIndex == gCurrAreaIndex
        && is_slot_valid(slot)) {
        anim = anim_cache_get(slot->animID);
        if (anim == NULL && wasDrawn) {
            // No room for the new animation yet: the puppet keeps the one it was drawn with, if
            // that is still cached, rather than vanish. That one is not counted as played, so it
            // is dropped if that makes the room.
            anim = anim_cache_hold(gfx->animInfo.animID, slot->animID);
            isNewAnim = FALSE;
        }
    }
    if (anim == NULL) {
        fade_out(puppet, !slot->active);
        return;
    }
    // Fades in from nothing when it appears, rather than popping.
    if (!wasDrawn) {
        puppet->oOpacity = 0;
    }
    puppet->oOpacity = puppet->oOpacity + FADE_STEP > OPAQUE ? OPAQUE : puppet->oOpacity + FADE_STEP;

    gfx->sharedChild = gMarioObject->header.gfx.sharedChild;
    gfx->node.flags |= GRAPH_RENDER_ACTIVE;
    // The frame comes from the mailbox, so the renderer must not advance it as well.
    gfx->node.flags &= ~GRAPH_RENDER_HAS_ANIMATION;

    // On this game's copy of what the player stands on, if it has one; else where they are.
    platform = mp_numbered_object(slot->platform);
    if (platform != NULL) {
        from_platform(slot->pos, platform, slot->platformOffset);
    }
    vec3f_copy(gfx->pos, slot->pos);
    vec3s_copy(gfx->angle, slot->angle);
    vec3f_copy(gfx->scale, gMarioObject->header.gfx.scale);
    vec3f_copy(&puppet->oPosX, slot->pos);
    // An object this game runs may see this player as Mario; see mp_cur_obj_update.
    puppet->oFaceAnglePitch = slot->angle[0];
    puppet->oFaceAngleYaw = slot->angle[1];
    puppet->oFaceAngleRoll = slot->angle[2];
    // Another player is as big as the local one; push_out_of_puppets reads these.
    puppet->hitboxRadius = gMarioObject->hitboxRadius;
    puppet->hitboxHeight = gMarioObject->hitboxHeight;

    gfx->animInfo.curAnim = anim;
    gfx->animInfo.animAccel = 0;
    gfx->animInfo.animYTrans = gMarioObject->header.gfx.animInfo.animYTrans;
    if (isNewAnim) {
        if (slot->animID != gfx->animInfo.animID
            && (slot->animID == MARIO_ANIM_PULL_DOOR_WALK_IN
                || slot->animID == MARIO_ANIM_PUSH_DOOR_WALK_IN
                || slot->animID == MARIO_ANIM_FIRST_PERSON)) {
            open_door_for(puppet, slot->animID);
        }
        gfx->animInfo.animID = slot->animID;
        // A negative frame would index before the animation's data.
        gfx->animInfo.animFrame = slot->animFrame < 0 ? 0 : slot->animFrame;
    }
}

static void publish_local_player(void) {
    volatile struct MpPlayerSlot *local = &gMpMailbox->local;
    struct GraphNodeObject *gfx = &gMarioObject->header.gfx;
    struct MpPlayerSlot fresh;

    fresh.active = TRUE;
    fresh.areaIndex = gCurrAreaIndex;
    fresh.levelNum = gCurrLevelNum;
    vec3f_copy(fresh.pos, gfx->pos);
    vec3s_copy(fresh.angle, gfx->angle);
    fresh.animID = gfx->animInfo.animID;
    fresh.animFrame = gfx->animInfo.animFrame;
    fresh.platform = gMarioObject->platform != NULL ? mp_object_id(gMarioObject->platform) : 0;
    fresh.platformOffset[0] = fresh.platformOffset[1] = fresh.platformOffset[2] = 0;
    if (fresh.platform != 0) {
        to_platform(fresh.platformOffset, gMarioObject->platform, fresh.pos);
    }

    local->sequence = local->sequence | 1;
    copy_slot_fields(local, &fresh);
    local->sequence = local->sequence + 1;
}

// Forgets a puppet whose object is gone, and returns the puppet's object if it still has one.
static struct Object *live_puppet(struct PuppetRuntime *runtime) {
    // Pool slots are reused, and area changes unload objects, so an old pointer proves nothing.
    // Nor does its being a puppet: after a level loads, another player's new puppet may be in
    // the slot this one's was in, and the two players would be one Mario here. A puppet says
    // whose it is in its parameters.
    if (runtime->object != NULL
        && (runtime->object->activeFlags == ACTIVE_FLAG_DEACTIVATED
            || runtime->object->behavior != bhvMpPuppet
            || runtime->object->oBehParams2ndByte != runtime - sPrivate->puppets)) {
        runtime->object = NULL;
    }
    return runtime->object;
}

// The puppet in remote slot `slot` if it is drawn here. Hidden puppets are in another area or hold
// invalid data, so they have nowhere to be.
struct Object *mp_visible_puppet(s32 slot) {
    struct Object *puppet = live_puppet(&sPrivate->puppets[slot]);

    if (puppet == NULL || !(puppet->header.gfx.node.flags & GRAPH_RENDER_ACTIVE)) {
        return NULL;
    }
    return puppet;
}

f32 mp_camera_fov(void) {
    return sPrivate->fov;
}

typedef Gfx *(*GeoFunction)(s32 callContext, struct GraphNode *node, Mat4 *mtx);

// Whether the object being drawn is a puppet. Only objects in the pool have a behavior to ask:
// the mirror's Mario, for one, is not one.
static s32 is_drawing_puppet(void) {
    struct Object *drawn = (struct Object *) gCurGraphNodeObject;

    return drawn >= gObjectPool && drawn < gObjectPool + OBJECT_POOL_CAPACITY
        && drawn->behavior == bhvMpPuppet;
}

// Mario's model takes its opacity, and whether he is metal, from one state that every Mario
// drawn shares: the local Mario's. While a puppet is drawn, that state is the puppet's own: if
// it is fading, see-through, and by how much, as the vanish cap does; and if not, as he is with
// no cap, or every other player would turn see-through or metal when the local one put on such
// a cap. It is put back at once, so the local Mario is drawn as he is.
static Gfx *with_puppet_opacity(GeoFunction function, s32 callContext, struct GraphNode *node,
                                Mat4 *mtx) {
    struct MarioBodyState *body = gMarioState->marioBodyState;
    struct Object *drawn = (struct Object *) gCurGraphNodeObject;
    s16 own;
    Gfx *gfx;

    // The model also calls these as it is built, at boot, before Mario has a state.
    if (callContext != GEO_CONTEXT_RENDER || body == NULL || !is_drawing_puppet()) {
        return function(callContext, node, mtx);
    }
    own = body->modelState;
    body->modelState = drawn->oOpacity >= OPAQUE ? 0 : MODEL_STATE_ALPHA | drawn->oOpacity;
    gfx = function(callContext, node, mtx);
    body->modelState = own;
    return gfx;
}

// The outfits a player chooses from: the color of the cap and shirt, then of the overalls.
// The first is the game's own red and blue. The bridge and the panel have the same colors
// under names, `OUTFITS` in protocol/src/chat.rs, where a test keeps the two in step.
static const u8 sPlayerColors[MP_PLAYER_SLOTS][6] = {
    { 0xFF, 0x00, 0x00, 0x00, 0x00, 0xFF }, { 0x00, 0xC0, 0x20, 0x20, 0x20, 0xA0 },
    { 0xFF, 0xD0, 0x00, 0x70, 0x00, 0xA0 }, { 0x80, 0x00, 0xC0, 0x20, 0x20, 0x20 },
    { 0xFF, 0x70, 0x00, 0x00, 0x60, 0x60 }, { 0x00, 0xC0, 0xE0, 0xC0, 0x30, 0x00 },
    { 0xFF, 0x60, 0xB0, 0x60, 0x20, 0x80 }, { 0xF0, 0xF0, 0xF0, 0xC0, 0x00, 0x00 },
    { 0x30, 0x30, 0x30, 0xD0, 0xD0, 0xD0 }, { 0x80, 0x48, 0x10, 0x00, 0x70, 0x20 },
    { 0xA0, 0xFF, 0x00, 0x00, 0x40, 0x90 }, { 0x00, 0x30, 0xC0, 0xE0, 0xC0, 0x00 },
    { 0xE0, 0x00, 0xA0, 0x00, 0x90, 0x90 }, { 0x00, 0x90, 0x80, 0x70, 0x30, 0x00 },
    { 0xC0, 0x98, 0x00, 0x50, 0x50, 0x50 }, { 0x80, 0x80, 0x90, 0x90, 0x00, 0x40 },
};

// Multiplayer/mario_colors.asm points the model's colored parts at this segment: overalls at its
// start, then the cap and shirt of the model with red ones, then of the one with green.
#define COLOR_SEGMENT 0x0D
#define LIGHT_BYTES 0x18
#define COLOR_LIGHTS 3

// Writes the game's `Lights1` for a part of `color`: its shade, the color, and where the
// light comes from, the same for every model. That is the first two models' own direction; the
// third's own is 0x41, 0x59, 0x3D, so its colored parts are lit from another side than the rest.
static void put_light(u8 *light, const u8 *color) {
    s32 i;

    for (i = 0; i < 3; i++) {
        light[i] = light[4 + i] = color[i] >> 2;
        light[8 + i] = light[12 + i] = color[i];
        light[16 + i] = 0x28;
    }
}

// Mario's model takes its colors from memory every Mario drawn shares. Its cap, shirt and
// overalls read them through a segment instead, which this sets before each Mario is drawn:
// to the outfit that Mario's player chose, as the bridge tells it, or to the model's own
// colors outside a session.
static Gfx *with_player_colors(Gfx *gfx) {
    static const u8 own[] = { 0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0xFF, 0x00 };
    struct Object *drawn = (struct Object *) gCurGraphNodeObject;
    const u8 *overalls = &own[0], *red = &own[3], *green = &own[6];
    // The local Mario's, and the mirror's, unless this is a puppet.
    s32 who = gMpMailbox->people.localRole;
    Gfx *list;
    u8 *lights;

    if (gfx == NULL) {
        return NULL;
    }
    list = alloc_display_list(2 * sizeof(Gfx) + COLOR_LIGHTS * LIGHT_BYTES);
    if (list == NULL) {
        return gfx;
    }
    // A puppet knows its own slot, which it is spawned with; the slots' object pointers may
    // still name an object since freed and taken by another puppet, or by the local Mario.
    if (is_drawing_puppet()) {
        who = gMpMailbox->people.roles[drawn->oBehParams2ndByte];
    }
    if (who & MP_PERSON_DRESSED) {
        red = green = sPlayerColors[who >> MP_PERSON_OUTFIT_SHIFT];
        overalls = red + 3;
    }
    lights = (u8 *) &list[2];
    bzero(lights, COLOR_LIGHTS * LIGHT_BYTES);
    put_light(lights, overalls);
    put_light(lights + LIGHT_BYTES, red);
    put_light(lights + 2 * LIGHT_BYTES, green);
    gSPSegment(&list[0], COLOR_SEGMENT, VIRTUAL_TO_PHYSICAL(lights));
    gSPBranchList(&list[1], gfx);
    return list;
}

// These two stand in for the game's own in Mario's model, where it reads that state: once for
// how see-through to draw him, and once for which of his bodies to draw. See hooks.asm.
Gfx *mp_mario_set_alpha(s32 callContext, struct GraphNode *node, Mat4 *mtx) {
    if (gCurGraphNodeCamFrustum != NULL) {
        sPrivate->fov = gCurGraphNodeCamFrustum->fov;
    }
    return with_player_colors(
        with_puppet_opacity(geo_mirror_mario_set_alpha, callContext, node, mtx));
}

Gfx *mp_mario_cap_effect(s32 callContext, struct GraphNode *node, Mat4 *mtx) {
    return with_puppet_opacity(geo_switch_mario_cap_effect, callContext, node, mtx);
}

// Stands in for the game's own where Mario's model draws what he holds in his hand: the local
// Mario's held object, as every Mario drawn reads the local Mario's state. A puppet holds
// nothing of this game's, so it draws nothing there; else every other player held a second of
// whatever the local one did, and set where the local one throws it from. See hooks.asm.
Gfx *mp_mario_hand_grab_pos(s32 callContext, struct GraphNode *node, Mat4 *mtx) {
    Gfx *gfx = geo_switch_mario_hand_grab_pos(callContext, node, mtx);

    if (callContext == GEO_CONTEXT_RENDER && is_drawing_puppet()) {
        ((struct GraphNodeHeldObject *) node)->objNode = NULL;
    }
    return gfx;
}

// Whether Mario's and a puppet's cylinders overlap in height, as in the game's own collisions.
static s32 overlaps_in_height(struct MarioState *m, struct Object *puppet) {
    f32 height = puppet->oPosY - m->pos[1];

    return height < m->marioObj->hitboxHeight && -height < puppet->hitboxHeight;
}

// Bumping: moves the local Mario out of any other player he overlaps. Each game moves only its own
// Mario, so a bump needs no message, adds no delay, and the network never moves anyone's Mario.
// Both games see the overlap, so both players are pushed apart, each by their own game.
static void push_out_of_puppets(void) {
    struct MarioState *m = gMarioState;
    struct Object *puppet;
    s32 i;

    // Nor with bumping turned off for the session (Multiplayer/settings.c).
    if ((m->action & ACT_FLAG_INTANGIBLE) || (mp_setting(MP_SETTING_FLAGS) & MP_NO_BUMPING)) {
        return;
    }
    for (i = 0; i < MP_PUPPETS; i++) {
        puppet = mp_visible_puppet(i);
        if (puppet != NULL && overlaps_in_height(m, puppet)) {
            // Moves Mario sideways to the edge of the puppet, unless a wall or the lack of a
            // floor forbids it.
            push_mario_out_of_object(m, puppet, 0.0f);
        }
    }
}

// Tells the bridge that the local player hit the player in remote slot `slot`.
static void post_hit(s32 slot, s32 kind) {
    volatile struct MpHitRing *out = &gMpMailbox->hitsOut;
    u32 count = out->count;

    out->entries[count % MP_HIT_ENTRIES].slot = slot;
    out->entries[count % MP_HIT_ENTRIES].kind = kind;
    // Last, so the bridge never reads a half-written entry.
    out->count = count + 1;
}

// Hits by the local Mario: during the frames his punch, kick or trip is out, each other player in
// reach and in front of him is hit once. The victim's game decides what the hit does.
static void land_hits(void) {
    struct MarioState *m = gMarioState;
    u32 attack = m->flags & (MARIO_PUNCHING | MARIO_KICKING | MARIO_TRIPPING);
    s32 kind = MP_HIT_PUNCH;
    s16 arc = STRIKE_ARC;
    struct Object *puppet;
    f32 dx;
    f32 dz;
    f32 reach;
    s16 offAngle;
    s32 i;

    if (m->flags & MARIO_KICKING) {
        kind = MP_HIT_KICK;
    }
    if (m->flags & MARIO_TRIPPING) {
        kind = MP_HIT_TRIP;
        arc = TRIP_ARC;
    }
    for (i = 0; i < MP_PUPPETS; i++) {
        if (!attack) {
            // The swing is over, so the next one may land again.
            sPrivate->swingLanded[i] = FALSE;
            continue;
        }
        puppet = mp_visible_puppet(i);
        if (puppet == NULL || sPrivate->swingLanded[i] || !overlaps_in_height(m, puppet)) {
            continue;
        }
        dx = puppet->oPosX - m->pos[0];
        dz = puppet->oPosZ - m->pos[2];
        reach = m->marioObj->hitboxRadius + puppet->hitboxRadius + HIT_REACH;
        // The game's own angle from Mario to an object, against the way he faces.
        offAngle = (s16) (atan2s(dz, dx) - m->faceAngle[1]);
        if (dx * dx + dz * dz <= reach * reach && offAngle >= -arc && offAngle <= arc) {
            post_hit(i, kind);
            sPrivate->swingLanded[i] = TRUE;
        }
    }
}

// Knocks the local Mario back from the player in remote slot `slot`, as the game's own
// take_damage_and_knock_back does for an enemy, unless he cannot be hurt right now. A kick or a
// trip does all of that. A punch, which the first and second swings of the game's
// punch-punch-kick are, takes no health and knocks him back a short way, still within the
// next swing's reach; and for PUNCH_COMBO_FRAMES after it, the same player's swings land
// through the invulnerability the game gives a knockback, so the combo's next punch and its
// kick land too. So a whole combo costs the one wedge its kick takes, as a single punch did
// when each one knocked him out of reach. Only the punch that opened the combo starts that
// time: one that landed through it does not, or a string of punches would never let him go,
// and nobody else's swings land through it.
// How much farther than the game's own a hit throws Mario, by the session's knockback (0 normal,
// 1 weak, 2 strong), as sm64coopdx's 25, 10 and 60.
static const f32 sKnockbackScale[3] = { 1.0f, 0.4f, 2.4f };

static void take_hit(u32 slot, u32 kind) {
    struct MarioState *m = gMarioState;
    struct Object *attacker;
    s32 punched = kind == MP_HIT_PUNCH;
    s32 damage;
    u32 action;
    u32 knockback;

    // Both come from the network through the bridge.
    if (slot >= MP_PUPPETS || kind < MP_HIT_PUNCH || kind > MP_HIT_TRIP) {
        return;
    }
    attacker = mp_visible_puppet(slot);
    if (attacker == NULL || (m->action & ACT_FLAG_INTANGIBLE) || (m->flags & MARIO_VANISH_CAP)) {
        return;
    }
    if (m->invincTimer != 0 || (m->action & ACT_FLAG_INVULNERABLE)) {
        if (attacker->oBehParams2ndByte != sPrivate->punchedBy
            || gGlobalTimer - sPrivate->punchedAt > PUNCH_COMBO_FRAMES) {
            return;
        }
    } else if (punched) {
        // It opens a combo.
        sPrivate->punchedAt = gGlobalTimer;
        sPrivate->punchedBy = attacker->oBehParams2ndByte;
    }
    // The knockback reads the damage and the direction from the object that hit Mario.
    attacker->oDamageOrCoinValue = punched ? 0 : HIT_DAMAGE;
    attacker->oInteractionSubtype = 0;
    m->interactObj = attacker;
    damage = take_damage_from_interact_object(m);
    play_sound(SOUND_MARIO_ATTACKED, m->marioObj->header.gfx.cameraToObject);
    // It sets how fast he is knocked back, which a punch then slows.
    action = determine_knockback_action(m, attacker->oDamageOrCoinValue);
    if (punched) {
        m->forwardVel *= PUNCH_KNOCKBACK;
    }
    // From the network through the bridge: a value no knockback's is taken as normal.
    knockback = mp_setting(MP_SETTING_KNOCKBACK);
    if (knockback < 3) {
        m->forwardVel *= sKnockbackScale[knockback];
    }
    drop_and_set_mario_action(m, action, damage);
}

// Takes the hits the bridge added to `hitsIn` since the last frame. Only those of the frame
// just gone: Mario's update, which this runs in, stops while the game is paused or a dialog
// holds him, and the bridge goes on adding hits meanwhile, which would then all land in one
// frame, the kicks of a whole string through the first punch's combo time. So when a frame
// or more went by without it, what was added is let go, as is all of it when older entries
// were overwritten, or the count went backwards. The frame count is the game's own, which goes
// on through a pause; Mario's update may run up to three times in one of its frames, as B3313
// catches up a slow frame (AI/frameskip_engine.c).
static void take_hits(void) {
    volatile struct MpHitRing *in = &gMpMailbox->hitsIn;
    u32 count = in->count;
    u32 index;

    if (count - sPrivate->hitsInTaken > MP_HIT_ENTRIES
        || gGlobalTimer - sPrivate->hitsTakenAt > 1) {
        sPrivate->hitsInTaken = count;
    }
    sPrivate->hitsTakenAt = gGlobalTimer;
    while (sPrivate->hitsInTaken != count) {
        index = sPrivate->hitsInTaken % MP_HIT_ENTRIES;
        sPrivate->hitsInTaken++;
        take_hit(in->entries[index].slot, in->entries[index].kind);
    }
}

// B3313's Toad jumpscare stops the game reading its controllers, by clearing gControllerBits in
// each frame it runs, and nothing in the game ever sets them again. It then crashes on purpose;
// should the game go on, as one in a session did, after a death took the player elsewhere, the
// controllers are never read again, and Mario does forever what the last reading said. So the
// bits are put back here, in every frame, as Mario's update runs, and the jumpscare clears them
// again for as long as it is there.
//
// The read the game started before the bits were cleared was never taken, and its message
// would wait in the queue the save routines wait on too: the next save then ran out of step
// with the controller's interface, and the game stopped at the next warp, with or without
// this. Each time the bits are put back, that message is taken.
static void restore_controllers(void) {
    if (gControllerBits != 0) {
        sPrivate->controllerBits = gControllerBits;
    } else if (sPrivate->controllerBits != 0) {
        osRecvMesg(&gSIEventMesgQueue, NULL, OS_MESG_NOBLOCK);
        gControllerBits = sPrivate->controllerBits;
    }
}

// Runs as Mario's behavior, so it only runs when objects do: never while paused or between areas.
// Mario's object list updates before the puppets' and most others, so this runs early in every
// frame, though not first: in vanilla's order the lists of spawners, surfaces and poles update
// before Mario's, and B3313's order has not been checked.
void mp_mario_update(void) {
    s32 i;

    restore_controllers();
    // Before Mario's own update, so his step starts from a knockback or where a bump left him,
    // among objects where their owners have them.
    take_hits();
    mp_take_object_states();
    mp_take_progress();
    push_out_of_puppets();

    bhv_mario_update();

    // After it: his attack flags show what his action did this frame, and the objects he touched
    // hold what he did to them.
    land_hits();
    mp_claim_touched_objects();
    mp_report_coins();

    publish_local_player();
    mp_publish_objects();
    mp_publish_progress();

    anim_cache_begin_frame();

    for (i = 0; i < MP_PUPPETS; i++) {
        struct PuppetRuntime *runtime = &sPrivate->puppets[i];

        if (gMpMailbox->players[i].active && live_puppet(runtime) == NULL) {
            // Unlike spawn_object, this returns NULL instead of hanging when the pool is full.
            runtime->object = try_to_spawn_object(0, 1.0f, gMarioObject, MODEL_NONE, bhvMpPuppet);
            if (runtime->object != NULL) {
                runtime->object->oBehParams2ndByte = i;
                // Another player must not freeze because the local player opened a text box.
                runtime->object->activeFlags |= ACTIVE_FLAG_INITIATED_TIME_STOP;
            }
        }
    }
}
