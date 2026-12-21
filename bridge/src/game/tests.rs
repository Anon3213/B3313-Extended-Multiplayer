use super::surfaces::SurfaceOrder;
use super::{
    AREA_INSTANT_WARPS, AREA_PLACED_OBJECTS, AREA_SCENE, AREA_SIZE, AREA_WARP_NODES, AREA_WORD,
    AREAS_POINTER, ARRIVAL_BEHAVIORS, CURRENT_AREA_POINTER, FRAME_HEIGHT, FRAME_WIDTH,
    FRAMEBUFFER_POINTERS, Floor, GamePosition, InstantWarp, LEVEL_TO_START_WORD, LEVEL_WORD,
    MARIO_OBJECT_POINTER, MARIO_STATE, OBJECT_ACTIVE_FLAGS_WORD, OBJECT_POOL, OBJECT_POS,
    OBJECT_SIZE, PLACED_BEHAVIOR, PLACED_NEXT, PLACED_PARAMETERS, PLAY_MODE_WORD,
    RENDERED_FRAMEBUFFER_WORD, SEGMENT_TABLE, STATIC_SURFACES, SURFACE_POOL_POINTER, Surface,
    ThingKind, WARP_DEST, areas, floor_under, frame, heal, mario, place, safe_floor_under,
    standing_place, start_level, static_surfaces, teleport, things, warp,
};
use crate::ram::N64Ram;
use crate::ram::testing::FakeProcess;
use std::io;

const BASE: usize = 0x1000;
/// All of RAM, as `crate::ram::RAM_SIZE` is.
const RAM_BYTES: usize = 0x0080_0000;

fn write(ram: &N64Ram<'_, FakeProcess>, address: u32, value: u32) -> io::Result<()> {
    ram.write(address, &value.to_be_bytes())
}

#[test]
fn the_place_is_read_from_the_halves_of_two_words() -> io::Result<()> {
    let process = FakeProcess::new(BASE, RAM_BYTES);
    let ram = N64Ram::new(&process, BASE);
    write(&ram, LEVEL_WORD, 0x0009_ABCD)?;
    write(&ram, AREA_WORD, 0x1234_0003)?;
    assert_eq!(place(&ram)?, (9, 3));
    Ok(())
}

#[test]
fn mario_is_read_with_the_camera_his_area_has() -> io::Result<()> {
    let process = FakeProcess::new(BASE, RAM_BYTES);
    let ram = N64Ram::new(&process, BASE);
    let area = 0x8020_0000;
    let camera = 0x8020_1000;
    ram.write(
        MARIO_STATE + 0x3C,
        &[0x44, 0x7A, 0, 0, 0, 0, 0, 0, 0xC4, 0x7A, 0, 0],
    )?;
    write(&ram, MARIO_STATE + 0x0C, 0x0C00_0227)?;
    write(&ram, MARIO_STATE + 0x2C, 0x0000_4000)?;
    write(&ram, MARIO_STATE + 0x90, area)?;
    write(&ram, MARIO_STATE + 0xAC, 0x0004_0880)?;
    write(&ram, area + 0x24, camera)?;
    write(&ram, camera, 0x0101_8000)?;
    let mario = mario(&ram)?;
    assert_eq!(mario.position, [1000.0, 0.0, -1000.0]);
    assert_eq!((mario.yaw, mario.health, mario.lives), (0x4000, 0x880, 4));
    assert_eq!(mario.camera_yaw, Some(i16::MIN));
    assert!(!mario.is_in_air());
    // An area pointer that is no address in RAM is no camera, and is not followed.
    write(&ram, MARIO_STATE + 0x90, 0x1234_5678)?;
    assert_eq!(super::mario(&ram)?.camera_yaw, None);
    Ok(())
}

/// A pointer the game left that begins in RAM but whose record would run past its end, as
/// garbage between two areas may, is nothing there: never a failed read, which would end
/// the session's turn.
#[test]
fn a_record_that_would_run_past_the_end_of_ram_is_nothing_there() -> io::Result<()> {
    let process = FakeProcess::new(BASE, RAM_BYTES);
    let ram = N64Ram::new(&process, BASE);
    let last_word = 0x807F_FFFC;
    write(&ram, MARIO_STATE + 0x90, last_word)?;
    assert_eq!(mario(&ram)?.camera_yaw, None, "an area there has no camera");
    write(&ram, AREAS_POINTER, last_word)?;
    assert!(areas(&ram)?.is_empty(), "nor is a table of areas there");

    let table = 0x8030_0000;
    write(&ram, AREAS_POINTER, table)?;
    write(&ram, table + AREA_SCENE, 0x8040_0000)?;
    write(&ram, table + AREA_WARP_NODES, 0x8031_0000)?;
    ram.write(0x8031_0000, &[0x0A, 6, 1, 0x0B])?;
    write(&ram, 0x8031_0008, last_word)?;
    write(&ram, table + AREA_PLACED_OBJECTS, last_word)?;
    write(&ram, table + AREA_INSTANT_WARPS, last_word)?;
    let found = areas(&ram)?;
    let nodes = found.first().map_or(0, |area| area.nodes.len());
    assert_eq!(nodes, 1, "the node there is the last");
    assert!(found.first().is_some_and(|area| area.instant.is_empty()));

    let index = 0;
    write(&ram, RENDERED_FRAMEBUFFER_WORD, index)?;
    write(&ram, FRAMEBUFFER_POINTERS, 0x807F_0000)?;
    assert_eq!(frame(&ram)?, None, "a picture there would run past the end");
    Ok(())
}

#[test]
fn the_areas_are_those_with_a_scene_and_only_the_loaded_one_places_its_nodes() -> io::Result<()> {
    let process = FakeProcess::new(BASE, RAM_BYTES);
    let ram = N64Ram::new(&process, BASE);
    let table = 0x8030_0000;
    write(&ram, AREAS_POINTER, table)?;
    let area = |index: u32| table + index * AREA_SIZE;
    for index in [1, 3] {
        write(&ram, area(index) + AREA_SCENE, 0x8040_0000)?;
    }
    // Area 1, loaded, has two nodes, the first with a live object; area 3 one.
    write(&ram, CURRENT_AREA_POINTER, area(1))?;
    let object = OBJECT_POOL + 5 * OBJECT_SIZE;
    write(&ram, object + OBJECT_ACTIVE_FLAGS_WORD, 0x0001_0000)?;
    ram.write(
        object + OBJECT_POS,
        &[0x42, 0xC8, 0, 0, 0, 0, 0, 0, 0x43, 0x48, 0, 0],
    )?;
    let (first, second, third) = (0x8031_0000, 0x8031_0010, 0x8031_0020);
    write(&ram, area(1) + AREA_WARP_NODES, first)?;
    ram.write(first, &[0x0A, 6, 1, 0x0B])?;
    write(&ram, first + 4, object)?;
    write(&ram, first + 8, second)?;
    ram.write(second, &[0xF0, 16, 1, 0x0A])?;
    // Area 3, not loaded, has two nodes. The level places three objects in it: a pipe for
    // the second node, a coin whose parameters happen to name the first, and a door for
    // a node the area lacks.
    let fourth = 0x8031_0030;
    write(&ram, area(3) + AREA_WARP_NODES, third)?;
    ram.write(third, &[0x0A, 9, 3, 0x0A])?;
    write(&ram, third + 4, object)?;
    write(&ram, third + 8, fourth)?;
    ram.write(fourth, &[0x03, 9, 1, 0x05])?;
    let (pipe, door, coin) = (0x1300_075C, 0x1300_0AFC, 0x1300_091C);
    write(&ram, ARRIVAL_BEHAVIORS, pipe)?;
    write(&ram, ARRIVAL_BEHAVIORS + 4, door)?;
    let objects = [
        (0x0003_0000, pipe),
        (0x000A_0000, coin),
        (0x0007_0000, door),
    ];
    let mut at = 0x8032_0000;
    write(&ram, area(3) + AREA_PLACED_OBJECTS, at)?;
    for (index, (parameters, behavior)) in objects.into_iter().enumerate() {
        write(&ram, at + PLACED_PARAMETERS, parameters)?;
        write(&ram, at + PLACED_BEHAVIOR, behavior)?;
        let next = if index + 1 < objects.len() {
            at + 0x20
        } else {
            0
        };
        write(&ram, at + PLACED_NEXT, next)?;
        at += 0x20;
    }

    let found = areas(&ram)?;
    let indexes: Vec<u8> = found.iter().map(|area| area.index).collect();
    assert_eq!(indexes, [1, 3]);
    let nodes = |index: usize| found.get(index).map_or(&[][..], |area| &area.nodes);
    let ends: Vec<(u8, u8, u8)> = nodes(0)
        .iter()
        .map(|node| (node.id, node.to_level, node.to_area))
        .collect();
    assert_eq!(ends, [(0x0A, 6, 1), (0xF0, 16, 1)]);
    let places: Vec<Option<[f32; 3]>> = nodes(0).iter().map(|node| node.position).collect();
    assert_eq!(places, [Some([100.0, 0.0, 200.0]), None]);
    // The same object, for an area not loaded, is no place of its.
    let elsewhere: Vec<Option<[f32; 3]>> = nodes(1).iter().map(|node| node.position).collect();
    assert_eq!(elsewhere, [None, None]);
    // Mario can arrive by a loaded area's node that has its object, and by another area's
    // that the level places an arrival for: not one a coin's parameters name.
    let arrives = |index| -> Vec<(u8, bool)> {
        let nodes = nodes(index).iter();
        nodes.map(|node| (node.id, node.arrives)).collect()
    };
    assert_eq!(arrives(0), [(0x0A, true), (0xF0, false)]);
    assert_eq!(arrives(1), [(0x0A, false), (0x03, true)]);
    Ok(())
}

/// A surface record in `order`, whole: RAM is written in whole words.
fn surface_record(order: SurfaceOrder, corners: [[i16; 3]; 3], normal: [f32; 3]) -> Vec<u8> {
    let mut record = vec![0; 0x30];
    let mut put = |at: usize, bytes: &[u8]| {
        if let Some(field) = record.get_mut(at..at + bytes.len()) {
            field.copy_from_slice(bytes);
        }
    };
    for (index, [x, y, z]) in corners.into_iter().enumerate() {
        match order {
            SurfaceOrder::Vanilla => {
                let first = 0x0A + 6 * index;
                put(first, &x.to_be_bytes());
                put(first + 2, &y.to_be_bytes());
                put(first + 4, &z.to_be_bytes());
            }
            SurfaceOrder::Regrouped => {
                put(0x20 + 2 * index, &x.to_be_bytes());
                put(0x06 + 2 * index, &y.to_be_bytes());
                put(0x26 + 2 * index, &z.to_be_bytes());
            }
        }
    }
    for (axis, value) in normal.into_iter().enumerate() {
        put(order.normal_at() + 4 * axis, &value.to_be_bytes());
    }
    record
}

#[test]
fn the_static_surfaces_are_read_in_either_order_and_a_pool_in_neither_is_none() -> io::Result<()> {
    let process = FakeProcess::new(BASE, RAM_BYTES);
    let ram = N64Ram::new(&process, BASE);
    let pool = 0x8066_0000;
    write(&ram, SURFACE_POOL_POINTER, pool)?;
    write(&ram, STATIC_SURFACES, 2)?;
    // A wall, and a floor at height -79, as one under Mario in 6-1 was.
    let wall = [[0, 0, 0], [500, 0, 0], [500, 400, 0]];
    let floor = [[-951, -79, 677], [-1023, -79, 595], [-1023, -79, 761]];
    for order in [SurfaceOrder::Vanilla, SurfaceOrder::Regrouped] {
        let mut records = surface_record(order, wall, [0.0, 0.0, 1.0]);
        let mut death_plane = surface_record(order, floor, [0.0, 1.0, 0.0]);
        // Its type, which a surface begins with in either order.
        death_plane.splice(..2, [0x00, 0x0A]);
        records.extend(death_plane);
        ram.write(pool, &records)?;
        let surfaces = static_surfaces(&ram)?.unwrap_or_default();
        assert_eq!(surfaces.len(), 2, "{order:?}");
        assert_eq!(
            surfaces.get(1).copied(),
            Some(Surface {
                corners: [
                    [-951.0, -79.0, 677.0],
                    [-1023.0, -79.0, 595.0],
                    [-1023.0, -79.0, 761.0]
                ],
                normal_y: 1.0,
                kind: 0x0A,
            }),
            "{order:?}"
        );
    }
    // A normal of no length in either order is no surface the game made.
    ram.write(pool, &[0; 0x30])?;
    assert_eq!(static_surfaces(&ram)?, None);
    write(&ram, STATIC_SURFACES, 1_000_000)?;
    assert_eq!(static_surfaces(&ram)?, None);
    // A pool whose surfaces would run past the end of RAM is none either.
    write(&ram, STATIC_SURFACES, 2)?;
    write(&ram, SURFACE_POOL_POINTER, 0x807F_FFF0)?;
    assert_eq!(static_surfaces(&ram)?, None);
    Ok(())
}

#[test]
fn a_warp_and_a_level_started_afresh_leave_the_words_they_share_as_they_were() -> io::Result<()> {
    let process = FakeProcess::new(BASE, RAM_BYTES);
    let ram = N64Ram::new(&process, BASE);
    write(&ram, PLAY_MODE_WORD, 0x0000_7777)?;
    write(&ram, LEVEL_TO_START_WORD, 0x0000_0005)?;
    process.written.take();
    warp(&ram, 9, 2, 0x0A)?;
    assert_eq!(ram.read_u32(WARP_DEST)?, 0x0109_020A);
    assert_eq!(ram.read_u32(PLAY_MODE_WORD)?, 0x0004_7777);
    // The mode before the warp, never the other way round: see `warp`.
    let words = process
        .written
        .take()
        .into_iter()
        .map(|offset| u32::try_from(offset & !3).map(|word| 0x8000_0000 | word))
        .collect::<Result<Vec<_>, _>>()
        .map_err(io::Error::other)?;
    assert_eq!(words, [PLAY_MODE_WORD, WARP_DEST]);

    start_level(&ram, 13)?;
    assert_eq!(ram.read_u32(WARP_DEST)?, 0);
    assert_eq!(ram.read_u32(LEVEL_TO_START_WORD)?, 0x000D_0005);

    let to = GamePosition::new([1.0, 2.0, 3.0]);
    teleport(&ram, to.unwrap_or_else(|| unreachable!("near")))?;
    assert_eq!(super::mario(&ram)?.position, [1.0, 2.0, 3.0]);
    Ok(())
}

#[test]
fn mario_is_told_the_floor_he_is_over_and_healing_fills_his_meter() -> io::Result<()> {
    let process = FakeProcess::new(BASE, RAM_BYTES);
    let ram = N64Ram::new(&process, BASE);
    assert_eq!(mario(&ram)?.floor, None, "no floor found yet");
    let lava = 0x8066_0030;
    write(&ram, lava, 0x0001_0000)?;
    write(&ram, MARIO_STATE + 0x68, lava)?;
    ram.write(MARIO_STATE + 0x70, &(-31.5_f32).to_be_bytes())?;
    let floor = mario(&ram)?.floor;
    assert_eq!(
        floor,
        Some(Floor {
            height: -31.5,
            surface: 1
        })
    );
    assert_eq!(floor.map(|floor| floor.kind()), Some("lava"));

    // Two keys, three lives and a wedge and a half of health.
    write(&ram, MARIO_STATE + 0xAC, 0x0203_0180)?;
    heal(&ram, None)?;
    assert_eq!(ram.read_u32(MARIO_STATE + 0xAC)?, 0x0203_0880);
    heal(&ram, Some(9))?;
    assert_eq!(ram.read_u32(MARIO_STATE + 0xAC)?, 0x0209_0880);
    Ok(())
}

#[test]
fn things_are_the_objects_in_use_but_the_players() -> io::Result<()> {
    let process = FakeProcess::new(BASE, RAM_BYTES);
    let ram = N64Ram::new(&process, BASE);
    // The behaviors' segment is loaded at 0x80400000.
    write(&ram, SEGMENT_TABLE + 4 * 0x13, 0x0040_0000)?;
    let object = |slot: u32| OBJECT_POOL + slot * OBJECT_SIZE;
    let place = |slot: u32, behavior: u32, interaction: u32, parameters: u32| {
        write(&ram, object(slot) + OBJECT_ACTIVE_FLAGS_WORD, 0x0001_0000)?;
        write(&ram, object(slot) + 0x20C, behavior)?;
        write(&ram, object(slot) + 0x130, interaction)?;
        write(&ram, object(slot) + 0x188, parameters)
    };
    // A door that warps, by node 0x11, facing +X, and where it is.
    place(3, 0x8040_0AFC, 1 << 11, 0x0011_0000)?;
    write(&ram, object(3) + 0xD4, 0x0000_4000)?;
    ram.write(
        object(3) + OBJECT_POS,
        &[0x42, 0xC8, 0, 0, 0, 0, 0, 0, 0x43, 0x48, 0, 0],
    )?;
    // One no longer in use, though all else of it is still there.
    place(4, 0x8040_0AFC, 1 << 11, 0x0012_0000)?;
    write(&ram, object(4) + OBJECT_ACTIVE_FLAGS_WORD, 0)?;
    // The local Mario, and another player's, whose behavior is the multiplayer code's.
    place(5, 0x8040_2EC0, 0, 0)?;
    write(&ram, MARIO_OBJECT_POINTER, object(5))?;
    place(6, crate::layout::CODE_ADDR + 0x100, 0, 0)?;
    // A painting of B3313's own, whose behavior is outside the segment: a warp by node
    // 0x19. And a coin whose parameters happen to name a node.
    place(7, 0x8056_F800, 1 << 13, 0x4219_0100)?;
    place(8, 0x8040_091C, 1 << 4, 0x0011_0000)?;

    let found = things(&ram)?;
    let slots: Vec<u8> = found.iter().map(|thing| thing.slot).collect();
    assert_eq!(slots, [3, 7, 8]);
    let told: Vec<(u32, ThingKind, Option<u8>)> = found
        .iter()
        .map(|thing| (thing.behavior, thing.kind(), thing.exit_node()))
        .collect();
    assert_eq!(
        told,
        [
            (0x1300_0AFC, ThingKind::Door, Some(0x11)),
            (0x8056_F800, ThingKind::Warp, Some(0x19)),
            (0x1300_091C, ThingKind::Coin, None),
        ]
    );
    let door = found.first().map(|thing| (thing.position, thing.yaw));
    assert_eq!(door, Some(([100.0, 0.0, 200.0], 0x4000)));
    Ok(())
}

#[test]
fn the_picture_is_the_framebuffer_the_game_last_finished() -> io::Result<()> {
    let process = FakeProcess::new(BASE, RAM_BYTES);
    let ram = N64Ram::new(&process, BASE);
    let buffers = [0x0038_F800, 0x003B_5000, 0x003D_A800];
    for (address, buffer) in (FRAMEBUFFER_POINTERS..).step_by(4).zip(buffers) {
        write(&ram, address, buffer)?;
    }
    // Nothing drawn anywhere: an emulator that keeps no picture in the game's memory.
    assert_eq!(frame(&ram)?, None);
    // The second was finished last: red, green, blue and a middle gray, five bits each.
    write(&ram, RENDERED_FRAMEBUFFER_WORD, 0x0001_0000)?;
    ram.write(
        0x803B_5000,
        &[0xF8, 0x01, 0x07, 0xC1, 0x00, 0x3F, 0x84, 0x21],
    )?;
    // And another picture in the first, which is not the one to show.
    ram.write(0x8038_F800, &[0xFF; 8])?;
    let pixels = frame(&ram)?.unwrap_or_default();
    assert_eq!(pixels.len(), FRAME_WIDTH * FRAME_HEIGHT * 3);
    assert_eq!(
        pixels.get(..12),
        Some(&[255, 0, 0, 0, 255, 0, 0, 0, 255, 132, 132, 132][..])
    );
    // A number that is none of the three is no framebuffer.
    write(&ram, RENDERED_FRAMEBUFFER_WORD, 0x0003_0000)?;
    assert_eq!(frame(&ram)?, None);
    Ok(())
}

#[test]
fn the_floor_under_a_point_is_the_highest_not_above_it() {
    let flat = |y: f32, kind: i16, reach: f32| Surface {
        corners: [[0.0, y, 0.0], [reach, y, 0.0], [0.0, y, reach]],
        normal_y: 1.0,
        kind,
    };
    let slope = Surface {
        corners: [
            [-100.0, 0.0, 0.0],
            [-200.0, 100.0, 0.0],
            [-100.0, 0.0, -100.0],
        ],
        normal_y: 0.7,
        kind: 0x13,
    };
    let wall = Surface {
        corners: [[0.0, 0.0, 0.0], [500.0, 0.0, 0.0], [500.0, 400.0, 0.0]],
        normal_y: 0.0,
        kind: 0,
    };
    // A room's floor with a storey above it, and a death plane far under a wider place.
    let surfaces = [
        flat(0.0, 0, 100.0),
        flat(500.0, 0, 100.0),
        flat(-1000.0, 0x0A, 5000.0),
        slope,
        wall,
    ];
    let under = |point| floor_under(&surfaces, point).map(|floor| floor.height);
    assert_eq!(under([10.0, 100.0, 10.0]), Some(0.0));
    // A floor a little above the point is still the one under it, as in the game.
    assert_eq!(under([10.0, 450.0, 10.0]), Some(500.0));
    assert_eq!(under([10.0, -50.0, 10.0]), Some(0.0));
    // Halfway up the slope, it is half as high.
    assert_eq!(under([-150.0, 300.0, -1.0]), Some(50.0));
    // Beside the room there is only the death plane, and beyond that nothing.
    let outside = floor_under(&surfaces, [1000.0, 0.0, 1000.0]);
    assert!(outside.is_some_and(|floor| floor.is_deadly()));
    assert_eq!(under([9000.0, 0.0, 9000.0]), None);
    assert_eq!(under([10.0, -2000.0, 10.0]), None, "under every floor");
}

#[test]
fn beside_a_thing_is_in_front_of_it_or_else_behind_it_where_mario_can_live() {
    // A floor that narrows toward +Z and ends at 2000, and a death plane far under a
    // much wider place.
    let floor = Surface {
        corners: [[-2000.0, 0.0, 0.0], [2000.0, 0.0, 0.0], [0.0, 0.0, 2000.0]],
        normal_y: 1.0,
        kind: 0,
    };
    let pit = Surface {
        corners: [
            [-9000.0, -3000.0, -9000.0],
            [9000.0, -3000.0, -9000.0],
            [0.0, -3000.0, 9000.0],
        ],
        normal_y: 1.0,
        kind: 0x0A,
    };
    let surfaces = [floor, pit];
    let beside = |at, facing| standing_place(&surfaces, at, facing);
    // A painting 120 up a wall, facing +Z: in front of it, down on the floor.
    assert_eq!(
        beside([0.0, 120.0, 1000.0], Some(0)),
        Some([0.0, 0.0, 1200.0])
    );
    // One whose front is over the pit: behind it.
    assert_eq!(
        beside([0.0, 50.0, 1900.0], Some(0)),
        Some([0.0, 0.0, 1700.0])
    );
    // What faces no way has only its own spot.
    assert_eq!(
        beside([100.0, 30.0, 500.0], None),
        Some([100.0, 0.0, 500.0])
    );
    // Over the pit on every side, there is nowhere; nor is a point there safe.
    assert_eq!(beside([0.0, 0.0, 5000.0], Some(0)), None);
    assert_eq!(safe_floor_under(&surfaces, [0.0, 0.0, 5000.0]), None);
    assert!(safe_floor_under(&surfaces, [0.0, 0.0, 500.0]).is_some());
}

#[test]
fn an_areas_instant_warps_are_those_set_and_the_loaded_areas_are_placed() -> io::Result<()> {
    let process = FakeProcess::new(BASE, RAM_BYTES);
    let ram = N64Ram::new(&process, BASE);
    let table = 0x8030_0000;
    write(&ram, AREAS_POINTER, table)?;
    let area = |index: u32| table + index * AREA_SIZE;
    // Areas 3 and 4 each have the second of the four warps set, to the other, and the
    // fourth is not set though it names an area.
    for (index, warps, to) in [(3, 0x8031_0000, 4), (4, 0x8031_0100, 3)] {
        write(&ram, area(index) + AREA_SCENE, 0x8040_0000)?;
        write(&ram, area(index) + AREA_INSTANT_WARPS, warps)?;
        ram.write(warps + 8, &[1, to, 0, 0, 0xFF, 0x38, 0, 0])?;
        ram.write(warps + 24, &[0, 9, 0, 0, 0, 0, 0, 0])?;
    }
    write(&ram, CURRENT_AREA_POINTER, area(3))?;
    // The loaded area's floors: one of the second warp's type, and plain ground.
    let pool = 0x8066_0000;
    write(&ram, SURFACE_POOL_POINTER, pool)?;
    write(&ram, STATIC_SURFACES, 2)?;
    let strip = [[300, 0, 0], [600, 0, 0], [300, 0, 300]];
    let mut records = surface_record(SurfaceOrder::Vanilla, strip, [0.0, 1.0, 0.0]);
    records.splice(..2, [0x00, 0x1C]);
    let ground = [[0, 0, 0], [100, 0, 0], [0, 0, 100]];
    records.extend(surface_record(
        SurfaceOrder::Vanilla,
        ground,
        [0.0, 1.0, 0.0],
    ));
    ram.write(pool, &records)?;

    let found = areas(&ram)?;
    let instant: Vec<Vec<InstantWarp>> = found.iter().map(|area| area.instant.clone()).collect();
    assert_eq!(
        instant,
        [
            vec![InstantWarp {
                to_area: 4,
                shift: [0, -200, 0],
                position: Some([400.0, 0.0, 100.0]),
            }],
            // Not loaded: its floors are not there to place it by.
            vec![InstantWarp {
                to_area: 3,
                shift: [0, -200, 0],
                position: None,
            }],
        ]
    );
    Ok(())
}
