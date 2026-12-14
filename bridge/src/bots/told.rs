//! What a bot is told: the bridge's answers to its requests and the news it sends unasked,
//! each a JSON object on a line. `BOTS.md` describes them to whoever writes a bot.
//!
//! Places are the game's own units and angles are degrees, 0 toward +Z and 90 toward +X, in
//! every answer. Where something lies from Mario is told three ways at once, so that a bot
//! need work out none of them: how far (`distance`, seen from above), which way (`heading`,
//! as Mario's own `yaw` is told) and how far to his left of the way he faces (`left`, below 0
//! to his right): in the game, +X is to the left of one who looks toward +Z.

use super::{API_VERSION, BUTTONS, ObjectsAsked, PAD_FRAMES_MOST, REQUESTS};
use crate::game::{
    Area, FRAME_HEIGHT, FRAME_WIDTH, FULL_HEALTH, Mario, Thing, ThingKind, WarpNode,
};
use crate::json::Value;
use crate::layout::len;
use crate::mailbox::NameTag;
use crate::picture::{self, Format};
use crate::text::ChatSize;
use crate::travel::{self, Other, Seen, flat_distance};
use b3313_protocol::PlayerId;
use std::ops::Range;

/// The warp nodes a level's script has for what happens to Mario, which no object leaves by:
/// where he is sent after a star, after he dies, and from a floor that warps.
const NODE_AFTER_STAR: u8 = 0xF0;
const NODE_AFTER_DEATH: u8 = 0xF1;
const NODE_FROM_FLOOR: u8 = 0xF3;

/// The game's frame count and how long it still reads the controller a bot holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ticking {
    pub frames_run: u32,
    pub pad_frames_left: u16,
}

/// An angle of the game's, where a whole turn is 65536, in degrees.
fn degrees(angle: i16) -> f32 {
    f32::from(angle) * 360.0 / 65536.0
}

/// A position to the nearest unit, which is as near as a bot needs one: Mario is 160 tall.
fn whole(position: [f32; 3]) -> Value {
    position.map(f32::round).into()
}

fn place_value(place: (i16, u8), position: [f32; 3]) -> Value {
    Value::object([
        ("level", place.0.into()),
        ("area", place.1.into()),
        ("pos", position.into()),
    ])
}

/// Where `to` lies from Mario: how far, seen from above, which way, how far to the left of
/// the way he faces, and how far above him.
fn bearing(mario: &Mario, to: [f32; 3]) -> [(&'static str, Value); 4] {
    let heading = (to[0] - mario.position[0])
        .atan2(to[2] - mario.position[2])
        .to_degrees();
    let turn = (heading - degrees(mario.yaw)).rem_euclid(360.0);
    let left = if turn > 180.0 { turn - 360.0 } else { turn };
    [
        ("distance", flat_distance(mario.position, to).round().into()),
        ("heading", heading.round().into()),
        ("left", left.round().into()),
        ("above", (to[1] - mario.position[1]).round().into()),
    ]
}

/// What a bot is told when it says hello.
#[must_use]
pub fn welcome(game: u8, player: PlayerId, name: Option<&str>) -> Value {
    let buttons: Vec<Value> = BUTTONS.iter().map(|(name, _)| (*name).into()).collect();
    let requests: Vec<Value> = REQUESTS.iter().map(|(name, _)| (*name).into()).collect();
    Value::object([
        ("type", "welcome".into()),
        ("api", API_VERSION.into()),
        ("game", b3313_protocol::game::name(game).into()),
        ("player", player.get().into()),
        ("name", name.into()),
        ("buttons", Value::Array(buttons)),
        ("pad_frames_most", PAD_FRAMES_MOST.into()),
        ("levels", travel::warp_levels(game).into()),
        ("requests", Value::Array(requests)),
    ])
}

/// Every request, with what it does in a line: for a bot that was given no guide.
#[must_use]
pub fn help() -> Value {
    let requests: Vec<Value> = REQUESTS
        .iter()
        .map(|(name, does)| Value::object([("type", (*name).into()), ("does", (*does).into())]))
        .collect();
    Value::object([
        ("type", "help".into()),
        ("api", API_VERSION.into()),
        ("requests", Value::Array(requests)),
        (
            "guide",
            "BOTS.md, beside the program, has each request's values and answers.".into(),
        ),
    ])
}

/// Why Mario is not running, for a bot that would wait or press its way on; None if he is.
fn not_playing(seen: &Seen<'_>) -> Option<&'static str> {
    if seen.playing {
        None
    } else if !seen.in_level {
        Some("at a menu")
    } else if seen.paused {
        Some("paused")
    } else {
        Some("between areas, or at a text box or an act selector")
    }
}

/// The game's state as a bot is told it.
#[must_use]
pub fn state(seen: &Seen<'_>, doing: Option<String>, ticking: Ticking) -> Value {
    let mario: &Mario = &seen.mario;
    let players: Vec<Value> = seen
        .others
        .iter()
        .map(|other| player(seen, other))
        .collect();
    let floor = mario.floor.map(|floor| {
        Value::object([
            ("kind", floor.kind().into()),
            ("height", floor.height.round().into()),
            ("surface", floor.surface.into()),
        ])
    });
    Value::object([
        ("type", "state".into()),
        ("playing", seen.playing.into()),
        ("not_playing", not_playing(seen).into()),
        ("level", seen.place.0.into()),
        ("area", seen.place.1.into()),
        (
            "mario",
            Value::object([
                ("pos", mario.position.into()),
                ("vel", mario.velocity.into()),
                ("speed", mario.forward_speed.into()),
                ("yaw", degrees(mario.yaw).into()),
                ("action", format!("{:#010x}", mario.action).into()),
                ("group", mario.group().into()),
                ("in_air", mario.is_in_air().into()),
                ("swimming", mario.is_swimming().into()),
                ("floor", floor.into()),
                ("health", (mario.health >> 8).into()),
                ("health_most", (FULL_HEALTH >> 8).into()),
                ("coins", mario.coins.into()),
                ("stars", mario.stars.into()),
                ("lives", mario.lives.into()),
            ]),
        ),
        ("camera_yaw", mario.camera_yaw.map(degrees).into()),
        ("players", Value::Array(players)),
        ("doing", doing.into()),
        ("pad_frames_left", ticking.pad_frames_left.into()),
        ("frame", ticking.frames_run.into()),
    ])
}

/// Another player, as the state tells of them: where they are, and for one in Mario's own
/// area, where that lies from him.
fn player(seen: &Seen<'_>, other: &Other) -> Value {
    let mut told = Value::object([
        ("name", other.name.as_str().into()),
        ("player", other.player.get().into()),
        ("level", other.place.0.into()),
        ("area", other.place.1.into()),
        ("pos", other.position.into()),
    ]);
    if other.place == seen.place {
        for (key, value) in bearing(&seen.mario, other.position) {
            told.insert(key, value);
        }
    } else {
        told.insert("distance", Value::Null);
    }
    told
}

/// What an exit is, as far as the game can be asked: a door or a warp for one that an object
/// of the loaded area leaves by, which `leaves_by` is; else what the level's script has the
/// node for, a place Mario only arrives at, or a node that nothing in the area leaves by or
/// arrives at, which the level names all the same. None for a node of another area that is
/// none of the script's own, whose objects are not there to ask.
fn exit_kind(node: &WarpNode, leaves_by: Option<&Thing>, is_loaded: bool) -> Option<&'static str> {
    match (leaves_by.map(Thing::kind), node.id) {
        (Some(ThingKind::Door), _) => Some("door"),
        (Some(_), _) => Some("warp"),
        (None, NODE_AFTER_STAR) => Some("after a star"),
        (None, NODE_AFTER_DEATH) => Some("after death"),
        (None, NODE_FROM_FLOOR) => Some("from a floor that warps"),
        (None, _) if is_loaded && node.arrives => Some("arrival"),
        (None, _) if is_loaded => Some("unused"),
        (None, _) => None,
    }
}

/// One of an area's exits: its warp node, where it leads, what it is, and for one of the
/// area Mario is in, where it is and where that lies from him.
fn exit(node: &WarpNode, things: &[Thing], here: Option<&Mario>) -> Value {
    let leaves_by = here.and_then(|_| {
        things
            .iter()
            .find(|thing| thing.exit_node() == Some(node.id))
    });
    // Where Mario goes to leave by it, which for a painting is not where he arrives.
    let position = leaves_by.map(|thing| thing.position).or(node.position);
    let mut told = Value::object([
        ("node", node.id.into()),
        (
            "to",
            Value::object([
                ("level", node.to_level.into()),
                ("area", node.to_area.into()),
                ("node", node.to_node.into()),
            ]),
        ),
        ("kind", exit_kind(node, leaves_by, here.is_some()).into()),
        ("pos", position.into()),
        ("arrives", node.arrives.into()),
    ]);
    if let (Some(mario), Some(position)) = (here, position) {
        for (key, value) in bearing(mario, position) {
            told.insert(key, value);
        }
    }
    told
}

/// The level's areas and their ways out, as a bot is told them. `things` are the objects of
/// the area loaded now, the one Mario is in, which say what its exits are and where.
#[must_use]
pub fn map(seen: &Seen<'_>, areas: &[Area], things: &[Thing]) -> Value {
    let place = seen.place;
    let areas: Vec<Value> = areas
        .iter()
        .map(|area| {
            let here = (area.index == place.1).then_some(&seen.mario);
            let exits: Vec<Value> = area
                .nodes
                .iter()
                .map(|node| exit(node, things, here))
                .collect();
            let instant: Vec<Value> = area
                .instant
                .iter()
                .map(|warp| {
                    Value::object([
                        ("to_area", warp.to_area.into()),
                        ("shift", warp.shift.into()),
                        ("pos", warp.position.into()),
                    ])
                })
                .collect();
            Value::object([
                ("area", area.index.into()),
                ("exits", Value::Array(exits)),
                ("instant", Value::Array(instant)),
            ])
        })
        .collect();
    Value::object([
        ("type", "map".into()),
        ("level", place.0.into()),
        ("area", place.1.into()),
        ("areas", Value::Array(areas)),
    ])
}

/// The objects of the area Mario is in, as a bot asked for them: the nearest first, with what
/// each is, where it lies from him and, for a door or a warp, where it leads.
#[must_use]
pub fn objects(seen: &Seen<'_>, areas: &[Area], things: &[Thing], asked: &ObjectsAsked) -> Value {
    let exits = areas
        .iter()
        .find(|area| area.index == seen.place.1)
        .map_or(&[][..], |area| &area.nodes);
    let counts: Vec<(String, Value)> = ThingKind::ALL
        .iter()
        .filter_map(|kind| {
            let count = things.iter().filter(|thing| thing.kind() == *kind).count();
            let count = u32::try_from(count).unwrap_or(u32::MAX);
            (count > 0).then(|| (kind.name().to_owned(), count.into()))
        })
        .collect();
    let mut listed: Vec<(f32, &Thing)> = things
        .iter()
        .filter(|thing| asked.wants(thing.kind()))
        .map(|thing| (flat_distance(seen.mario.position, thing.position), thing))
        .filter(|(distance, _)| asked.within.is_none_or(|within| *distance <= within))
        .collect();
    listed.sort_by(|one, other| one.0.total_cmp(&other.0));
    let more = u32::try_from(listed.len().saturating_sub(asked.most)).unwrap_or(u32::MAX);
    listed.truncate(asked.most);
    let objects: Vec<Value> = listed
        .iter()
        .map(|(_, thing)| object(seen, exits, thing))
        .collect();
    Value::object([
        ("type", "objects".into()),
        ("level", seen.place.0.into()),
        ("area", seen.place.1.into()),
        ("counts", Value::Object(counts)),
        ("objects", Value::Array(objects)),
        ("more", more.into()),
    ])
}

fn object(seen: &Seen<'_>, exits: &[WarpNode], thing: &Thing) -> Value {
    let mut told = Value::object([
        ("id", thing.slot.into()),
        ("kind", thing.kind().name().into()),
        ("behavior", format!("{:#010x}", thing.behavior).into()),
        ("pos", whole(thing.position)),
    ]);
    for (key, value) in bearing(&seen.mario, thing.position) {
        told.insert(key, value);
    }
    let leads = thing
        .exit_node()
        .and_then(|id| exits.iter().find(|node| node.id == id));
    if let Some(node) = leads {
        told.insert(
            "exit",
            Value::object([
                ("node", node.id.into()),
                ("level", node.to_level.into()),
                ("area", node.to_area.into()),
            ]),
        );
    }
    told
}

/// The most times its size a picture is made for a bot, and the bits of each color the game's
/// own picture has, which is the most one made from it can keep.
pub const PICTURE_SCALE_MOST: u8 = 4;
pub const PICTURE_BITS_MOST: u8 = 5;

/// Where the game draws the chat, as `Multiplayer/mailbox.h` has it for `people.c`, in the
/// picture's pixels from its lower left corner: the box begins `CHAT_BOX_LEFT` in and
/// `CHAT_BOX_BOTTOM` up, its rows begin at `CHAT_LEFT`, the row being typed is
/// `CHAT_ROW_BOTTOM` up with the `CHAT_ROW_GAP` between it and the rows, a row is `CHAT_LINE`
/// high and the box reaches `CHAT_SIDE` past the text. Large text is twice all of a row's own
/// measures.
const CHAT_BOX_LEFT: usize = len::CHAT_LEFT - len::CHAT_SIDE;
const CHAT_BOX_BOTTOM: usize = len::CHAT_DRAFT_BOTTOM - len::CHAT_PAD;
const CHAT_LEFT: usize = len::CHAT_LEFT;
const CHAT_SIDE: usize = len::CHAT_SIDE;
const CHAT_ROW_BOTTOM: usize = len::CHAT_DRAFT_BOTTOM;
const CHAT_CELL: usize = len::CELL_HEIGHT;
const CHAT_ROW_GAP: usize = len::CHAT_PAD + len::CHAT_GAP;
const CHAT_LINE: usize = len::LINE_HEIGHT;
/// How far past the box the picture is blanked, for a line drawn a pixel out of it.
const CHAT_MARGIN: usize = 2;

/// Where the game draws its list of players, as `Multiplayer/people.c` has it: in from the
/// left `LIST_LEFT`, with its shade `LIST_EDGE` past the text all round; its rows of `CHAT_LINE`
/// downward from the top one, which is `LIST_TOP` up, `LIST_ROWS` of them at most in a column.
/// The shade's right edge is as far in from the right.
const LIST_LEFT: usize = len::LIST_LEFT;
const LIST_EDGE: usize = len::LIST_SHADE_EDGE;
const LIST_TOP: usize = len::LIST_TOP;
const LIST_ROWS: usize = len::LIST_COLUMN_ROWS;
/// How far past a name's box the picture is blanked: its outline is inside the box, so this is
/// for a Mario who moved a little between the frames the game said and the picture.
const NAME_MARGIN: usize = 2;

/// What of the chat a picture is to have blanked: the chat drawn at `size`, whether the row
/// being typed is, and whether each row drawn is, from the lowest up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatBlank {
    pub size: ChatSize,
    pub typing: bool,
    pub rows: Vec<bool>,
}

/// Blanks the chat's rows in the game's picture `rgb` that `blank` says to, each all of
/// where it is drawn, whatever is there. For a bot that is not to read in a picture either
/// what those it does not hear say.
fn blank_chat(rgb: &mut [u8], blank: &ChatBlank) {
    let twice = usize::from(blank.size == ChatSize::Large);
    let width = match blank.size {
        ChatSize::Normal => len::CHAT_ROW_PIXELS,
        ChatSize::Large => 2 * len::CHAT_ROW_PIXELS_LARGE,
    };
    let columns =
        CHAT_BOX_LEFT.saturating_sub(CHAT_MARGIN)..CHAT_LEFT + width + CHAT_SIDE + CHAT_MARGIN;
    // How far up from the picture's bottom the lowest row begins, and how high a row is.
    let first = CHAT_ROW_BOTTOM + (CHAT_CELL << twice) + CHAT_ROW_GAP;
    let high = CHAT_LINE << twice;
    let rows = blank.rows.iter().take(len::CHAT_SHOWN_MOST);
    let top = rows.len().saturating_sub(1);
    // Each stretch to blank, as how far up it begins and ends: under the rows, where the row
    // being typed is, and each row, the top one with the box's edge over it.
    let typed = blank
        .typing
        .then_some((CHAT_BOX_BOTTOM.saturating_sub(CHAT_MARGIN), first));
    let stretches = rows.enumerate().filter(|&(_, &blanked)| blanked);
    let stretches = stretches.map(|(row, _)| {
        let edge = if row == top {
            CHAT_SIDE + CHAT_MARGIN
        } else {
            0
        };
        (first + row * high, first + (row + 1) * high + edge)
    });
    for (from, to) in typed.into_iter().chain(stretches) {
        blank_box(rgb, columns.clone(), from, to);
    }
}

/// What a picture is to have blanked: what of the chat, if anything; the names the game drew
/// over the Marios of players it is not to have; and, if `list`, the whole list of players.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Blanked {
    pub chat: Option<ChatBlank>,
    pub names: Vec<NameTag>,
    pub list: bool,
}

impl Blanked {
    fn is_empty(&self) -> bool {
        self.chat.is_none() && self.names.is_empty() && !self.list
    }
}

/// Blanks, in the game's picture `rgb`, the columns `columns` of the lines from `from` up from
/// the bottom to `to`.
fn blank_box(rgb: &mut [u8], columns: Range<usize>, from: usize, to: usize) {
    let columns = columns.start..columns.end.min(FRAME_WIDTH);
    for line in FRAME_HEIGHT.saturating_sub(to)..FRAME_HEIGHT.saturating_sub(from) {
        let start = line * FRAME_WIDTH * 3;
        if let Some(part) = rgb.get_mut(start + columns.start * 3..start + columns.end * 3) {
            part.fill(0);
        }
    }
}

/// Blanks, in the game's picture `rgb`, each name's box in `names`, and the list of players'
/// whole panel if `list`: for a bot that is not to read in a picture the names of players it
/// was not given. The list's rows are not told apart: all of it goes.
fn blank_names(rgb: &mut [u8], names: &[NameTag], list: bool) {
    for name in names {
        let left = usize::from(name.left).saturating_sub(NAME_MARGIN);
        // A pixel more at the right, for the one the halved left may be short of.
        let right = usize::from(name.left) + usize::from(name.width) + 1 + NAME_MARGIN;
        let bottom = usize::from(name.bottom).saturating_sub(NAME_MARGIN);
        let top = usize::from(name.bottom) + CHAT_CELL + NAME_MARGIN;
        blank_box(rgb, left..right, bottom, top);
    }
    if list {
        let columns =
            LIST_LEFT - LIST_EDGE - NAME_MARGIN..FRAME_WIDTH - LIST_LEFT + LIST_EDGE + NAME_MARGIN;
        let lowest = LIST_TOP - (LIST_ROWS - 1) * CHAT_LINE - LIST_EDGE - NAME_MARGIN;
        let top = LIST_TOP + CHAT_CELL + LIST_EDGE + NAME_MARGIN;
        blank_box(rgb, columns, lowest, top);
    }
}

/// The game's picture, from its pixels `rgb` as `game::frame` reads them, each `scale` pixels
/// across and with `bits` bits of each color kept: a file of `format` in base64. A JPEG, or
/// fewer bits in a PNG, make a smaller file of a busy picture, for a bot whose client takes
/// only so much. `blanked` is what is blanked in it, before it is written in either format.
#[must_use]
pub fn picture(rgb: &[u8], scale: u8, bits: u8, format: Format, blanked: &Blanked) -> Value {
    let blanked = (!blanked.is_empty()).then(|| {
        let mut rgb = rgb.to_vec();
        if let Some(chat) = &blanked.chat {
            blank_chat(&mut rgb, chat);
        }
        blank_names(&mut rgb, &blanked.names, blanked.list);
        rgb
    });
    let rgb = blanked.as_deref().unwrap_or(rgb);
    let scale = scale.clamp(1, PICTURE_SCALE_MOST);
    let side = |pixels: usize| {
        u32::try_from(pixels)
            .unwrap_or_default()
            .saturating_mul(u32::from(scale))
    };
    let (width, height) = (side(FRAME_WIDTH), side(FRAME_HEIGHT));
    let coarser = (bits < PICTURE_BITS_MOST).then(|| picture::coarser(rgb, bits));
    let rgb = coarser.as_deref().unwrap_or(rgb);
    // At the game's own size, the picture as it is: no copy of it.
    let larger = if scale == 1 {
        std::borrow::Cow::Borrowed(rgb)
    } else {
        std::borrow::Cow::Owned(picture::enlarged(FRAME_WIDTH, rgb, usize::from(scale)))
    };
    Value::object([
        ("type", "picture".into()),
        ("format", format.name().into()),
        ("width", width.into()),
        ("height", height.into()),
        (
            "data",
            picture::base64(&format.file(width, height, &larger)).into(),
        ),
    ])
}

/// A line of chat, as a bot is told it: from a player, by name, or from the server.
#[must_use]
pub fn chat(from: Option<&str>, words: &str) -> Value {
    Value::object([
        ("type", "chat".into()),
        ("from", from.into()),
        ("text", words.into()),
    ])
}

/// News that a player went from one area to another: where they left, and where they came out.
pub(super) fn moved(
    name: Option<&str>,
    me: bool,
    from: ((i16, u8), [f32; 3]),
    to: ((i16, u8), [f32; 3]),
) -> Value {
    Value::object([
        ("type", "moved".into()),
        ("name", name.into()),
        ("you", me.into()),
        ("from", place_value(from.0, from.1)),
        ("to", place_value(to.0, to.1)),
    ])
}

#[cfg(test)]
mod tests {
    use super::{Blanked, Ticking, map, objects, picture, state};
    use crate::bots::ObjectsAsked;
    use crate::game::{Area, Floor, InstantWarp, Mario, Thing, ThingKind, WarpNode};
    use crate::json::{self, Value};
    use crate::picture::Format;
    use crate::travel::{Other, Seen};
    use b3313_protocol::PlayerId;
    use std::time::Instant;

    fn mario() -> Mario {
        Mario {
            position: [0.0; 3],
            velocity: [0.0; 3],
            forward_speed: 0.0,
            yaw: 0x4000,
            action: 0x0C40_0201,
            health: 0x880,
            coins: 3,
            stars: 1,
            lives: 4,
            camera_yaw: Some(-0x8000),
            floor: Some(Floor {
                height: -31.4,
                surface: 1,
            }),
        }
    }

    fn seen(others: &[Other]) -> Seen<'_> {
        Seen {
            now: Instant::now(),
            playing: true,
            in_level: true,
            paused: false,
            place: (9, 1),
            area_loads: 3,
            mario: mario(),
            others,
            game: 1,
        }
    }

    /// The member at `path` of what a bot is told, read back from the line it is sent.
    fn told<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
        path.iter().try_fold(value, |value, key| value.get(key))
    }

    fn number(value: &Value, path: &[&str]) -> Option<f64> {
        told(value, path).and_then(Value::as_f64)
    }

    fn text<'a>(value: &'a Value, path: &[&str]) -> Option<&'a str> {
        told(value, path).and_then(Value::as_str)
    }

    #[test]
    fn the_state_says_where_everyone_is_in_the_bots_own_words() -> Result<(), String> {
        let player = |number| PlayerId::new(number).ok_or("no such player");
        let others = [
            Other {
                player: player(2)?,
                name: "Luigi".into(),
                place: (9, 1),
                position: [300.0, 50.0, 400.0],
                yaw: 0,
            },
            Other {
                player: player(3)?,
                name: "Wario".into(),
                place: (6, 1),
                position: [0.0; 3],
                yaw: 0,
            },
        ];
        let ticking = Ticking {
            frames_run: 900,
            pad_frames_left: 12,
        };
        let line = state(&seen(&others), Some("following Luigi".into()), ticking).to_string();
        let told = json::parse(&line)?;
        assert_eq!(number(&told, &["mario", "yaw"]), Some(90.0));
        assert_eq!(number(&told, &["mario", "health"]), Some(8.0));
        assert_eq!(text(&told, &["mario", "action"]), Some("0x0c400201"));
        assert_eq!(text(&told, &["mario", "group"]), Some("stationary"));
        assert_eq!(text(&told, &["mario", "floor", "kind"]), Some("lava"));
        assert_eq!(number(&told, &["camera_yaw"]), Some(-180.0));
        assert_eq!(number(&told, &["pad_frames_left"]), Some(12.0));
        assert_eq!(told.get("not_playing"), Some(&Value::Null));
        let players = told.get("players").and_then(Value::as_array);
        let [luigi, wario] = players.ok_or("no players")? else {
            return Err("not two players".to_owned());
        };
        // Mario faces +X, and Luigi is 500 away at 37 degrees from +Z: 53 to Mario's right.
        assert_eq!(number(luigi, &["distance"]), Some(500.0));
        assert_eq!(number(luigi, &["heading"]), Some(37.0));
        assert_eq!(number(luigi, &["left"]), Some(-53.0));
        assert_eq!(number(luigi, &["above"]), Some(50.0));
        // In another area, whose places are not this one's, nothing says where from Mario.
        assert_eq!(wario.get("distance"), Some(&Value::Null));
        assert_eq!(wario.get("heading"), None);
        assert_eq!(text(&told, &["doing"]), Some("following Luigi"));
        Ok(())
    }

    #[test]
    fn a_game_not_playing_says_why() {
        let waiting = |change: fn(&mut Seen<'_>)| {
            let mut seen = seen(&[]);
            seen.playing = false;
            change(&mut seen);
            let told = state(&seen, None, Ticking::default());
            text(&told, &["not_playing"]).map(str::to_owned)
        };
        assert_eq!(
            waiting(|seen| seen.in_level = false).as_deref(),
            Some("at a menu")
        );
        assert_eq!(
            waiting(|seen| seen.paused = true).as_deref(),
            Some("paused")
        );
        assert!(waiting(|_| {}).is_some_and(|why| why.contains("act selector")));
    }

    fn thing(slot: u8, interaction: u32, position: [f32; 3], node: u8) -> Thing {
        Thing {
            slot,
            behavior: 0x1300_0AFC,
            interaction,
            position,
            yaw: 0,
            parameters: u32::from(node) << 16,
        }
    }

    fn node(id: u8, to_area: u8, position: Option<[f32; 3]>) -> WarpNode {
        WarpNode {
            id,
            to_level: 6,
            to_area,
            to_node: 0x0A,
            position,
            arrives: position.is_some(),
        }
    }

    /// Area 1, loaded: a door with node 3, a painting with node 25 that Mario cannot arrive
    /// by, the node paintings bring him in by, the script's exit after death, and a node with
    /// nothing to it. Area 2: one node, and an instant warp.
    fn level() -> ([Area; 2], [Thing; 4]) {
        const WARP_DOOR: u32 = 1 << 11;
        const WARP: u32 = 1 << 13;
        const COIN: u32 = 1 << 4;
        const SIGN: u32 = 1 << 23;
        let here = Area {
            index: 1,
            nodes: vec![
                node(3, 2, Some([100.0, 0.0, 0.0])),
                node(25, 4, None),
                node(0x0A, 1, Some([0.0, 0.0, -50.0])),
                node(0xF1, 1, None),
                node(30, 5, None),
            ],
            instant: Vec::new(),
        };
        let there = Area {
            index: 2,
            nodes: vec![node(7, 1, None)],
            instant: vec![InstantWarp {
                to_area: 1,
                shift: [0, -200, 0],
                position: None,
            }],
        };
        let things = [
            thing(4, WARP_DOOR, [100.0, 0.0, 0.0], 3),
            thing(9, WARP, [0.0, 300.0, 1000.0], 25),
            // A coin whose parameters happen to name a node leaves by none.
            thing(11, COIN, [10.0, 0.0, 10.0], 3),
            thing(12, SIGN, [-2000.0, 0.0, 0.0], 0),
        ];
        ([here, there], things)
    }

    #[test]
    fn the_map_says_what_each_exit_of_the_loaded_area_is_and_where() -> Result<(), String> {
        let (areas, things) = level();
        let told = json::parse(&map(&seen(&[]), &areas, &things).to_string())?;
        let areas = told.get("areas").and_then(Value::as_array);
        let [here, there] = areas.ok_or("no areas")? else {
            return Err("not two areas".to_owned());
        };
        let exits = here.get("exits").and_then(Value::as_array).ok_or("none")?;
        let kinds: Vec<Option<&str>> = exits.iter().map(|exit| text(exit, &["kind"])).collect();
        // The last is a node the level names that nothing in the area leaves by or arrives at.
        assert_eq!(
            kinds,
            [
                Some("door"),
                Some("warp"),
                Some("arrival"),
                Some("after death"),
                Some("unused"),
            ]
        );
        // The painting is where its object is, though no node object says so: Mario cannot
        // arrive by it.
        let painting = exits.get(1).ok_or("no painting")?;
        assert_eq!(
            painting.get("pos").map(Value::to_string).as_deref(),
            Some("[0,300,1000]")
        );
        assert_eq!(painting.get("arrives"), Some(&Value::Bool(false)));
        assert_eq!(number(painting, &["to", "area"]), Some(4.0));
        // And where that lies from Mario, who faces +X: 1000 away to his right, above him.
        assert_eq!(number(painting, &["distance"]), Some(1000.0));
        assert_eq!(number(painting, &["left"]), Some(-90.0));
        assert_eq!(number(painting, &["above"]), Some(300.0));
        // An exit with no place in the area has none from him either.
        let after_death = exits.get(3).ok_or("no exit after death")?;
        assert_eq!(after_death.get("distance"), None);
        // Another area's objects are not there to ask: its node is not said to be anything.
        let far = there.get("exits").and_then(Value::as_array);
        let far = far.and_then(<[Value]>::first).ok_or("no exit")?;
        assert_eq!(far.get("kind"), Some(&Value::Null));
        assert_eq!(far.get("pos"), Some(&Value::Null));
        let instant = there.get("instant").and_then(Value::as_array);
        let instant = instant.and_then(<[Value]>::first).ok_or("no instant")?;
        assert_eq!(number(instant, &["to_area"]), Some(1.0));
        assert_eq!(
            instant.get("shift").map(Value::to_string).as_deref(),
            Some("[0,-200,0]")
        );
        Ok(())
    }

    #[test]
    fn objects_are_listed_nearest_first_with_where_they_lead() -> Result<(), String> {
        let (areas, things) = level();
        let seen = seen(&[]);
        let all = ObjectsAsked::default();
        let told = json::parse(&objects(&seen, &areas, &things, &all).to_string())?;
        // Every kind is counted; coins are left out of the list unless asked for.
        assert_eq!(number(&told, &["counts", "coin"]), Some(1.0));
        assert_eq!(number(&told, &["counts", "door"]), Some(1.0));
        let listed = told.get("objects").and_then(Value::as_array).ok_or("no")?;
        let ids: Vec<Option<f64>> = listed.iter().map(|one| number(one, &["id"])).collect();
        assert_eq!(ids, [Some(4.0), Some(9.0), Some(12.0)]);
        let door = listed.first().ok_or("no door")?;
        assert_eq!(text(door, &["kind"]), Some("door"));
        assert_eq!(text(door, &["behavior"]), Some("0x13000afc"));
        assert_eq!(number(door, &["exit", "node"]), Some(3.0));
        assert_eq!(number(door, &["exit", "area"]), Some(2.0));
        // Mario faces +X: the door, toward +X, is ahead, and the painting, toward +Z, is to
        // his right, and above him.
        assert_eq!(number(door, &["left"]), Some(0.0));
        let painting = listed.get(1).ok_or("no painting")?;
        assert_eq!(number(painting, &["heading"]), Some(0.0));
        assert_eq!(number(painting, &["left"]), Some(-90.0));
        assert_eq!(number(painting, &["above"]), Some(300.0));
        assert_eq!(told.get("more"), Some(&Value::Number(0.0)));

        // Asked for by kind, within a distance, and no more than so many.
        let near_coins = ObjectsAsked {
            kinds: vec![ThingKind::Coin, ThingKind::Sign],
            within: Some(500.0),
            most: 5,
        };
        let told = objects(&seen, &areas, &things, &near_coins);
        let listed = told.get("objects").and_then(Value::as_array).ok_or("no")?;
        let kinds: Vec<Option<&str>> = listed.iter().map(|one| text(one, &["kind"])).collect();
        assert_eq!(kinds, [Some("coin")]);
        let one = ObjectsAsked {
            most: 1,
            ..ObjectsAsked::default()
        };
        let told = objects(&seen, &areas, &things, &one);
        assert_eq!(told.get("more"), Some(&Value::Number(2.0)));
        Ok(())
    }

    #[test]
    fn a_picture_is_a_png_of_the_size_asked_for() {
        let pixels = crate::game::FRAME_WIDTH * crate::game::FRAME_HEIGHT;
        let flat = vec![40; pixels * 3];
        let none = Blanked::default();
        let told = picture(&flat, 2, 5, Format::Png, &none);
        assert_eq!(number(&told, &["width"]), Some(640.0));
        assert_eq!(number(&told, &["height"]), Some(480.0));
        // A PNG file's first bytes, in base64, and the answer says it is one.
        assert_eq!(text(&told, &["format"]), Some("png"));
        assert!(text(&told, &["data"]).is_some_and(|data| data.starts_with("iVBORw0KGgo")));
        // No larger than four times, whatever is asked.
        assert_eq!(
            number(&picture(&flat, 9, 5, Format::Png, &none), &["width"]),
            Some(1280.0)
        );
        // A JPEG's first bytes, its start of image and the next marker, in base64.
        let told = picture(&flat, 3, 5, Format::Jpeg(80), &none);
        assert_eq!(text(&told, &["format"]), Some("jpeg"));
        assert_eq!(number(&told, &["width"]), Some(960.0));
        assert!(text(&told, &["data"]).is_some_and(|data| data.starts_with("/9j/")));

        // Of a busy picture, one with no two pixels alike, fewer bits of each color make a
        // smaller file.
        let mut state = 1_u32;
        let busy: Vec<u8> = std::iter::repeat_with(|| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let [top, ..] = state.to_be_bytes();
            top & 0xF8
        })
        .take(pixels * 3)
        .collect();
        let size = |bits, format| {
            text(&picture(&busy, 1, bits, format, &none), &["data"]).map_or(0, str::len)
        };
        let png = size(5, Format::Png);
        assert!(
            size(3, Format::Png) < png * 3 / 4,
            "{} and {png}",
            size(3, Format::Png)
        );
        // And a JPEG of all of them is smaller still.
        let jpeg = size(5, Format::Jpeg(85));
        assert!(jpeg < png / 2, "{jpeg} and {png}");
    }

    /// A name drawn over the Mario of the player in the first remote slot, 30 pixels wide,
    /// 100 in from the left and 150 up.
    fn a_name_tag() -> Result<crate::mailbox::NameTag, &'static str> {
        Ok(crate::mailbox::NameTag {
            slot: crate::mailbox::RemoteSlot::new(0).ok_or("no slot")?,
            left: 100,
            bottom: 150,
            width: 30,
        })
    }

    #[test]
    fn the_chat_and_names_are_blanked_in_a_jpeg_as_in_a_png() -> Result<(), &'static str> {
        use super::{ChatBlank, blank_chat, blank_names};
        use crate::game::{FRAME_HEIGHT, FRAME_WIDTH};
        use crate::text::ChatSize;
        let lit = vec![200; FRAME_WIDTH * FRAME_HEIGHT * 3];
        let blank = ChatBlank {
            size: ChatSize::Normal,
            typing: true,
            rows: vec![true; 3],
        };
        let names = vec![a_name_tag()?];
        let mut blanked = lit.clone();
        blank_chat(&mut blanked, &blank);
        blank_names(&mut blanked, &names, true);
        let all = Blanked {
            chat: Some(blank),
            names,
            list: true,
        };
        for format in [Format::Png, Format::Jpeg(85)] {
            let told = picture(&lit, 1, 5, format, &all);
            let expected = crate::picture::base64(&format.file(320, 240, &blanked));
            assert_eq!(
                text(&told, &["data"]),
                Some(expected.as_str()),
                "{format:?}"
            );
            let whole = picture(&lit, 1, 5, format, &Blanked::default());
            assert_ne!(
                text(&whole, &["data"]),
                Some(expected.as_str()),
                "{format:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_names_box_and_the_list_are_blanked_where_the_game_drew_them() -> Result<(), &'static str> {
        use super::blank_names;
        use crate::game::{FRAME_HEIGHT, FRAME_WIDTH};
        let lit_of = |list: bool| -> Result<_, &'static str> {
            let mut rgb = vec![200; FRAME_WIDTH * FRAME_HEIGHT * 3];
            blank_names(&mut rgb, &[a_name_tag()?], list);
            // Whether the pixel so far from the left and up from the bottom is still lit.
            Ok(move |x: usize, up: usize| {
                rgb.get(((FRAME_HEIGHT - 1 - up) * FRAME_WIDTH + x) * 3) == Some(&200)
            })
        };
        // The name's text is 12 lines from 150 up, 30 pixels from 100 in, a pixel more at the
        // right: blanked with two pixels about it, and nothing more.
        let name = lit_of(false)?;
        assert!(!name(98, 148) && !name(132, 163) && !name(115, 155));
        assert!(name(97, 155) && name(133, 155) && name(115, 147) && name(115, 164));
        // Without the list, where it is drawn is as it was.
        assert!(name(20, 176) && name(300, 85));
        // The list: its top row's first letter and its eighth row's right edge, to the edge of
        // its shade; and nothing past it.
        let list = lit_of(true)?;
        assert!(!list(20, 187) && !list(300, 85) && !list(12, 77) && !list(307, 195));
        assert!(list(11, 100) && list(308, 100) && list(20, 196) && list(20, 76));
        Ok(())
    }

    #[test]
    fn the_chats_box_is_blanked_where_its_rows_are_drawn_and_nowhere_else() {
        use super::{ChatBlank, blank_chat};
        use crate::game::{FRAME_HEIGHT, FRAME_WIDTH};
        use crate::text::ChatSize;
        let lit_of = |blank: &ChatBlank| {
            let mut rgb = vec![200; FRAME_WIDTH * FRAME_HEIGHT * 3];
            blank_chat(&mut rgb, blank);
            // Whether the pixel so far from the left and up from the bottom is still lit.
            move |x: usize, up: usize| {
                rgb.get(((FRAME_HEIGHT - 1 - up) * FRAME_WIDTH + x) * 3) == Some(&200)
            }
        };
        // Of three rows the middle one alone is blanked: the rows about it and the row being
        // typed are as they were, to their last pixels.
        let middle = lit_of(&ChatBlank {
            size: ChatSize::Normal,
            typing: false,
            rows: vec![false, true, false],
        });
        assert!(middle(12, 17) && middle(12, 34 + 12) && middle(12, 34 + 26));
        assert!(!middle(12, 34 + 13) && !middle(211, 34 + 25));
        let lit = |size, rows| {
            let mut rgb = vec![200; FRAME_WIDTH * FRAME_HEIGHT * 3];
            let all = ChatBlank {
                size,
                typing: true,
                rows: vec![true; rows],
            };
            blank_chat(&mut rgb, &all);
            // Whether the pixel so far from the left and up from the bottom is still lit.
            move |x: usize, up: usize| {
                rgb.get(((FRAME_HEIGHT - 1 - up) * FRAME_WIDTH + x) * 3) == Some(&200)
            }
        };
        // One row shown: it and the row being typed are blanked, and not the rows above.
        let one = lit(ChatSize::Normal, 1);
        assert!(!one(12, 17) && !one(12, 34 + 11) && one(12, 34 + 13 + 11));
        let normal = lit(ChatSize::Normal, 6);
        // The row being typed, the newest row's first letter, and the sixth row's last.
        assert!(!normal(12, 17) && !normal(12, 34) && !normal(211, 34 + 5 * 13 + 11));
        // Above the sixth row, right of the box, and the HUD at the top: as they were.
        assert!(normal(12, 125) && normal(225, 60) && normal(40, 220));
        // Large rows are twice as high and wider, and stop short of the minimap.
        let large = lit(ChatSize::Large, 6);
        assert!(!large(12, 46 + 5 * 26 + 23) && !large(241, 60));
        assert!(large(252, 60) && large(12, 215));
    }
}
