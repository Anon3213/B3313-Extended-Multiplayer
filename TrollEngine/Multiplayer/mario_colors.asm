; Lets each player's Mario have colors of their own; included by Multiplayer/overlay.asm.
;
; B3313's Mario models (three, in the file loaded as segment 4 from ROM 0x11A35B8: one with a
; red cap and shirt, two with green) color each part by loading a light just before drawing it:
; a pair of commands, 03860010 <light> then 03880010 <ambient>, naming a `Lights1` in segment 4.
; Every Mario drawn shares that memory, so all would be one color. These change the pairs for
; the overalls, cap and shirt to name segment 0x0D instead, which no display list in the ROM
; uses and which with_player_colors (Multiplayer/puppet.c) points at a small table of lights
; before each Mario is drawn: overalls at 0x00, a red model's cap and shirt at 0x18, a green
; model's at 0x30. The other parts (skin, hair, gloves, shoes) keep the model's own.
;
; The pairs were found by scanning the ROM for those commands and reading each light's color.

; Points the pair of light commands at ROM offset `pair` at `light` and `ambient`, after checking,
; as every hook does (Multiplayer/hooks.asm), that the ROM holds such a pair there, naming lights
; in segment 4: the light's address is at +4, the ambient's at +12.
.macro mp_light_pair, pair, light, ambient
    .orga pair
    .if MP_WORD_HERE != 0x03860010
        .error "No light command at " + tohex(pair) + ": Mario's model is not where mario_colors.asm expects"
    .endif
    .orga pair + 8
    .if MP_WORD_HERE != 0x03880010
        .error "No ambient light command at " + tohex(pair + 8) + ": Mario's model is not where mario_colors.asm expects"
    .endif
    .orga pair + 4
    .if (MP_WORD_HERE >> 24) != 0x04
        .error "The light at " + tohex(pair) + " is not in segment 4"
    .endif
    .word light
    .orga pair + 12
    .if (MP_WORD_HERE >> 24) != 0x04
        .error "The ambient light at " + tohex(pair) + " is not in segment 4"
    .endif
    .word ambient
.endmacro

; Overalls: 0000FF in the ROM.
mp_light_pair 0x11B6FF0, 0x0D000008, 0x0D000000
mp_light_pair 0x11B7090, 0x0D000008, 0x0D000000
mp_light_pair 0x11EC420, 0x0D000008, 0x0D000000
mp_light_pair 0x11EC4C0, 0x0D000008, 0x0D000000
mp_light_pair 0x11F7870, 0x0D000008, 0x0D000000
; Cap and shirt of the red model: FF0000.
mp_light_pair 0x11B70F0, 0x0D000020, 0x0D000018
mp_light_pair 0x11B7128, 0x0D000020, 0x0D000018
; Cap and shirt of the green models: 00FF00.
mp_light_pair 0x11EC518, 0x0D000038, 0x0D000030
mp_light_pair 0x11EC5C0, 0x0D000038, 0x0D000030
mp_light_pair 0x11F79F8, 0x0D000038, 0x0D000030
