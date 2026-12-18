; The multiplayer code; included by Multiplayer/overlay.asm. The engine's own segments are full,
; and so is the ROM, so it goes just past the ROM's end, in two segments one after the other
; there. mp_setup (Multiplayer/boot.c) loads both at boot into RAM the survey found unused: the
; first, the code, between the mailbox and GhostPeach.asm's flag at 0x807D0000; and the second,
; the font for names and chat and the display lists that draw it and the minimap, which the
; first has no room for, after the object numbers, where the puppets' animation cache began.
;
; Keep these in step with MP_CODE_ADDR, MP_CODE_END, MP_CODE2_ADDR and MP_CODE2_END in
; Multiplayer/mailbox.h.

.definelabel mpseg_start, 0x807C56C0
.definelabel mpseg_end, 0x807CC000
.definelabel mpseg2_start, 0x807D1600
.definelabel mpseg2_end, 0x807D2040

.definelabel mpseg_romstart, filesize(BASE)
.definelabel mpseg_romend, mpseg_romstart + (mpseg_end - mpseg_start)
.definelabel mpseg2_romstart, mpseg_romend
.definelabel mpseg2_romend, mpseg2_romstart + (mpseg2_end - mpseg2_start)

; The game's own, which the engine's trollfinity.asm lacks.
; Runs one object's behavior script; both of the object update loops call it.
.definelabel cur_obj_update, 0x80385C00
.definelabel bhv_mario_update, 0x8029CA58
; The two places Mario's model reads the state that makes him see-through; found by their
; addresses in the model's layouts.
.definelabel geo_mirror_mario_set_alpha, 0x802770A4
.definelabel geo_switch_mario_cap_effect, 0x802776D8
; Where the model draws what Mario holds; found the same way, at all 40 of its held-object nodes.
.definelabel geo_switch_mario_hand_grab_pos, 0x8027795C
; Checks the free object list first; verified by disassembly.
.definelabel try_to_spawn_object, 0x8029EE24
; From libultra; the address is the one the engine's Objects/blaarg/labels.asm gives.
.definelabel osInvalICache, 0x80324610
; level_update.c's, static there: the same in every version, verified by disassembly.
.definelabel pressed_pause, 0x802496B8
; interaction.c's, static there: where the game's table of interaction handlers points.
.definelabel interact_star_or_key, 0x8024DC28

.headersize mpseg_start - mpseg_romstart
.org mpseg_start
.area mpseg_end - mpseg_start, 0x00
    .importobj "Multiplayer/puppet.o"
    .importobj "Multiplayer/world.o"
    .importobj "Multiplayer/objects.o"
    .importobj "Multiplayer/progress.o"
    .importobj "Multiplayer/people.o"
    .importobj "Multiplayer/settings.o"

    .align 4
    bhvMpPuppet:
    .word 0x00080000 ; BEGIN(OBJ_LIST_DEFAULT)
    .word 0x11010080 ; OR_INT(oFlags, OBJ_FLAG_ACTIVE_FROM_AFAR)
    ; A spawned object counts as drawn. A puppet is not until mp_puppet_update shows it, or
    ; its first frame could keep the animation its object slot was last drawn with.
    .word 0x35000000 ; DISABLE_RENDERING
    .word 0x08000000 ; BEGIN_LOOP
    .word 0x0C000000, mp_puppet_update ; CALL_NATIVE
    .word 0x09000000 ; END_LOOP

    ; Where updateRTC begins by jumping (Multiplayer/hooks.asm). mp_update_rtc
    ; (Multiplayer/world.c) says whether it set the clock from the session's; if not, this runs
    ; the two instructions the jump replaced and goes on with the rest of updateRTC.
    mp_update_rtc_entry:
    ADDIU   SP, SP, -0x18
    SW      RA, 0x14 (SP)
    JAL     mp_update_rtc
    NOP
    LW      RA, 0x14 (SP)
    BEQZ    V0, @@own_clock
    ADDIU   SP, SP, 0x18
    JR      RA
    NOP
    @@own_clock:
    .word mp_update_rtc_first
    .word mp_update_rtc_second
    J       updateRTC + 8
    NOP

    ; The game calls each generation step through these, where it called the step itself
    ; (Multiplayer/hooks.asm), so that the step runs with the session's world in place of the
    ; player's (mp_world_begin and mp_world_end, Multiplayer/world.c). Each puts its step in T9
    ; and goes on to mp_world_step, which runs it with the arguments the game gave, two at most,
    ; in A0 and A1; none of the steps returns anything the game reads. One shared body, as a C
    ; function for each step took twice the room.
    mp_world_step:
    ADDIU   SP, SP, -0x20
    SW      RA, 0x1C (SP)
    SW      T9, 0x18 (SP)
    SW      A1, 0x14 (SP)
    JAL     mp_world_begin
    SW      A0, 0x10 (SP)
    LW      T9, 0x18 (SP)
    LW      A0, 0x10 (SP)
    JALR    T9
    LW      A1, 0x14 (SP)
    JAL     mp_world_end
    NOP
    LW      RA, 0x1C (SP)
    JR      RA
    ADDIU   SP, SP, 0x20

    .macro mp_world_step_of, step
        LUI     T9, hi(step)
        J       mp_world_step
        ADDIU   T9, T9, lo(step)
    .endmacro
    mp_intercept_bg_seg_load:
    mp_world_step_of interceptBgSegLoad
    mp_level_init_intercept:
    mp_world_step_of level_init_intercept
    mp_area_geo_load_intercept:
    mp_world_step_of area_geo_load_intercept
    mp_add_more_objects:
    mp_world_step_of addMoreObjects
    mp_load_stuff_in_level_pool:
    mp_world_step_of load_stuff_in_level_pool
    ; And once the area's objects are placed and personalized, they are numbered for object
    ; sync (Multiplayer/objects.c), with the player's own world back.
    mp_post_object_load_pass:
    ADDIU   SP, SP, -0x18
    SW      RA, 0x14 (SP)
    LUI     T9, hi(postObjectLoadPass)
    JAL     mp_world_step
    ADDIU   T9, T9, lo(postObjectLoadPass)
    JAL     mp_number_area_objects
    NOP
    LW      RA, 0x14 (SP)
    JR      RA
    ADDIU   SP, SP, 0x18
.endarea

; The second segment: the font names and chat are drawn in (Multiplayer/font.txt, packed into
; font.bin by scripts/make_font.py), then the display lists text is drawn between
; (Multiplayer/font.c) and the one that shows the minimap (Multiplayer/map.c). The font is
; first, so that it sits at MP_FONT_ADDR.
;
; It is full: font.bin's 2176 bytes, then 192 for gMpTextBegin, 32 for gMpTextEnd and 224 for
; gMpMapDraw, are 0xA40, the whole of it (as built on 2026-12-06). The first and the last of
; those three are 184 and 216 bytes of display list, each rounded up to 16 with zeros, so all
; there is to spare is one command more in either. Of the 15 zero bytes at the segment's end in
; a built ROM, 7 are the minimap's last command. Anything more stops the build at this area,
; and room for it is taken from the animation cache by moving MP_CODE2_END and MP_MAP_ADDR in
; Multiplayer/mailbox.h.
.headersize mpseg2_start - mpseg2_romstart
.org mpseg2_start
.area mpseg2_end - mpseg2_start, 0x00
    .incbin "Multiplayer/font.bin"
    .importobj "Multiplayer/font.o"
    .importobj "Multiplayer/map.o"
.endarea
