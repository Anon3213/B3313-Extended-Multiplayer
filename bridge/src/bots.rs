//! The bot API: a program on this PC plays the game through its bridge. It connects to the
//! bridge's port on 127.0.0.1 and sends requests, one JSON object a line, and the bridge
//! answers each, one a line, and tells it of what happens: chat, players moving between areas,
//! and how what it sent Mario to do went. `BOTS.md` is the guide for whoever writes one.
//!
//! The bridge takes one bot at a time, and only when the player asked it to (`Options::bot_port`):
//! the port is opened for this PC alone, a connection is closed without a word at a line before
//! its `hello` that is no request the bridge can read, or if it has not said hello within ten
//! seconds, and every other request before the `hello` is refused, so a web page that has a
//! browser send something to the port does nothing. The player's own
//! programs can reach the game's memory as the bridge does, so the port gives them nothing they
//! could not take; another user of the same PC could not, and the port is for the player alone
//! only as far as the PC keeps its users apart.
//!
//! What a bot can do is what a player can, and a mapper's shortcuts: see their own game, its
//! objects and its picture, hold its controller (through the mailbox's `padIn`, which the
//! game reads in place of the controller), chat, and send Mario somewhere (`travel`). It sees
//! other players only as the bridge draws them. What it asks is read here; what it is told is
//! written in `told`; and `crate::mcp` gives a model the same through tools.

mod told;

use crate::game::ThingKind;
use crate::json::{self, Value};
use crate::mailbox::HeldPad;
use crate::people::ChatDrawn;
use crate::picture::Format;
use crate::travel::{self, Order, Report, Seen};
use b3313_protocol::PlayerId;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::time::{Duration, Instant};
pub use told::{
    Blanked, ChatBlank, PICTURE_BITS_MOST, PICTURE_SCALE_MOST, Ticking, chat, help, map, objects,
    picture, state, welcome,
};

/// What a player's bridge says in the chat, as that player, when a bot comes to play their
/// game: the others in the session cannot otherwise tell a bot from a person.
pub const ANNOUNCEMENT: &str = "A bot is playing my game now.";

/// The port the panel opens for a bot unless the player names another: the game's name, and a
/// zero.
pub const DEFAULT_PORT: u16 = 33130;
/// What a bot is told this API is, for one written for another to notice. Version 2 added
/// requests and members to version 1 and took none away.
pub const API_VERSION: u8 = 2;
/// The longest line a bot may send, and the most the bridge keeps for one that does not read
/// what it is sent before it gives the connection up.
const LINE_MOST: usize = 64 * 1024;
const OUTBOX_MOST: usize = 4 * 1024 * 1024;
/// The most a bot may have waiting unread before a picture it asks for is refused: one more
/// picture is several hundred KB, and the session's thread makes it.
const OUTBOX_FOR_A_PICTURE: usize = 512 * 1024;
/// The most requests taken from a bot in one poll; the rest wait in its inbox for the next.
/// Each is answered on the session's thread, which must go on with the game between them.
const LINES_PER_POLL: usize = 32;
/// The most requests kept open for their answer: a bot that sends faster than it is answered
/// is not kept track of without end.
const OPEN_MOST: usize = 1024;
/// The longest period a bot may watch the state at: a day.
const WATCH_SLOWEST: Duration = Duration::from_hours(24);
/// How long a connection has to say hello. One bot plays at a time, so a program that opened
/// the port and says nothing, or a bot that hung, would otherwise keep the real one out.
const HELLO_WITHIN: Duration = Duration::from_secs(10);
/// How often a bot may be sent the state it watches, at most: as often as the session looks
/// at the game for a bot that only watches.
pub const WATCH_FASTEST: Duration = Duration::from_millis(100);
/// The longest one press may hold the controller, in the game's frames: half a minute at the
/// game's own speed, so a bot whose bridge is gone leaves no button held for long.
pub const PAD_FRAMES_MOST: u16 = 900;

/// The controller's buttons by name, as the game's `OSContPad` has them.
pub const BUTTONS: [(&str, u16); 14] = [
    ("A", 0x8000),
    ("B", 0x4000),
    ("Z", 0x2000),
    ("START", 0x1000),
    ("D_UP", 0x0800),
    ("D_DOWN", 0x0400),
    ("D_LEFT", 0x0200),
    ("D_RIGHT", 0x0100),
    ("L", 0x0020),
    ("R", 0x0010),
    ("C_UP", 0x0008),
    ("C_DOWN", 0x0004),
    ("C_LEFT", 0x0002),
    ("C_RIGHT", 0x0001),
];

/// The most steps one `press` may have, and the most objects one `objects` lists unless the
/// bot asks for another number, which may be as many as the game has room for.
pub const PRESS_STEPS_MOST: usize = 32;
const OBJECTS_USUAL: usize = 40;
/// Every slot of the game's object pool.
#[expect(
    clippy::as_conversions,
    reason = "a u32 const widened to usize, which a const fn cannot do by From"
)]
pub(crate) const OBJECTS_MOST: usize = crate::game::OBJECT_POOL_SLOTS as usize;
/// The most lives `heal` gives: as many as the game's HUD shows.
pub(crate) const LIVES_MOST: i8 = 99;
/// The quality of a JPEG picture whose bot names none: the game's HUD and text still plain.
const PICTURE_QUALITY_USUAL: u8 = 85;

/// Every request by its name, with what it does in a line: what `help` tells a bot, and the
/// names `welcome` lists. `BOTS.md` has their values and answers.
pub const REQUESTS: [(&str, &str); 18] = [
    (
        "hello",
        "Starts the conversation: the game's version, your player, the levels a warp may name.",
    ),
    ("help", "Lists the requests."),
    (
        "look",
        "The state now: where Mario is, how he is, the floor under him, the other players.",
    ),
    (
        "watch",
        "Sends the state every `every` seconds, unasked; 0 stops it.",
    ),
    (
        "map",
        "The areas of the loaded level and each one's exits: where they lead, what they are \
         and, in Mario's area, where they are.",
    ),
    (
        "objects",
        "The objects of Mario's area, nearest first: doors, warps, stars, signs and more. \
         `kinds`, `within` and `limit` narrow it.",
    ),
    (
        "picture",
        "The game's picture as a PNG in base64, or with `format` \"jpeg\" a JPEG of `quality` \
         (1 to 100), each pixel `scale` (1 to 4) across; `chat` false blanks the chat in it, \
         and a list of names all of it but those players' lines; `names` false or a list has \
         the others' names over them drawn as numbers.",
    ),
    (
        "pad",
        "Holds `buttons` and `stick` for `frames` of the game's frames, in place of the \
         controller.",
    ),
    (
        "press",
        "Holds each of `steps` in turn, each as a pad, and says `done` after the last.",
    ),
    ("say", "Says `text` in the chat."),
    (
        "warp",
        "Takes Mario to `area` of `level`, or to where the level starts.",
    ),
    (
        "exit",
        "Takes Mario out of his area by its exit `node`, to where the game would take him.",
    ),
    (
        "teleport",
        "Puts Mario at `x`, `y`, `z` of his area, or in front of the object `object` or the \
         exit `node`.",
    ),
    (
        "goto",
        "Takes Mario to the area `player` is in, and beside them.",
    ),
    ("follow", "Has Mario follow `player` until stopped."),
    ("go", "Walks Mario to `x`, `y`, `z` of his area."),
    (
        "stop",
        "Ends what Mario was sent to do and lets go of the controller.",
    ),
    (
        "heal",
        "Fills Mario's power meter, and gives him `lives` lives if that is given.",
    ),
];

/// Which objects a bot asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectsAsked {
    /// The kinds wanted; none named means all but coins and what Mario can do nothing with,
    /// which are many.
    pub kinds: Vec<ThingKind>,
    /// No farther from Mario than this, seen from above.
    pub within: Option<f32>,
    /// No more than this many, the nearest.
    pub most: usize,
}

impl Default for ObjectsAsked {
    fn default() -> Self {
        Self {
            kinds: Vec::new(),
            within: None,
            most: OBJECTS_USUAL,
        }
    }
}

impl ObjectsAsked {
    /// Whether an object of `kind` is among those asked for.
    #[must_use]
    pub fn wants(&self, kind: ThingKind) -> bool {
        if self.kinds.is_empty() {
            !matches!(kind, ThingKind::Coin | ThingKind::Other)
        } else {
            self.kinds.contains(&kind)
        }
    }
}

/// Where in Mario's area a bot asked for him to be put.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    Point([f32; 3]),
    /// In front of the object in this slot of the pool, as `objects` numbers them.
    Object(u8),
    /// In front of what leaves by this warp node, or where Mario arrives by it.
    Exit(u8),
}

/// Whose a picture is to have, of the chat's lines or of the names over the players.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown {
    /// Everyone's, as the game draws them.
    Everyone,
    Nobody,
    /// Only these players', by their names in any case. The server's lines of the chat and
    /// the bridge's own are nobody's.
    Named(Vec<String>),
}

/// A picture as a bot asks for it: each pixel `scale` across, with `bits` bits of each color
/// kept, with the rows of the chat that `chat` leaves out blanked, and with a number in place
/// of the name of each player `names` leaves out, written as a file of `format`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shot {
    pub scale: u8,
    pub bits: u8,
    pub chat: Shown,
    pub names: Shown,
    pub format: Format,
}

impl Shown {
    /// Whether what is the player's of this `name` is shown.
    pub(crate) fn shows(&self, name: &str) -> bool {
        match self {
            Self::Everyone => true,
            Self::Nobody => false,
            Self::Named(names) => {
                let name = name.to_lowercase();
                names.iter().any(|one| one.to_lowercase() == name)
            }
        }
    }

    /// What of the chat as `drawn` a picture has blanked for it; none if nothing.
    pub(crate) fn blanks(&self, drawn: &ChatDrawn) -> Option<ChatBlank> {
        if *self == Self::Everyone {
            return None;
        }
        let is_blanked = |by: Option<&String>| !by.is_some_and(|by| self.shows(by));
        Some(ChatBlank {
            size: drawn.size,
            typing: is_blanked(drawn.typing.as_ref()),
            rows: drawn
                .rows
                .iter()
                .map(|by| is_blanked(by.as_ref()))
                .collect(),
        })
    }
}

/// What a bot asked for that the session must answer.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Who and where it is: the first request.
    Hello,
    /// The requests there are.
    Help,
    /// The state of the game now.
    Look,
    /// The areas of the level and their warps.
    Map,
    /// The objects of the area Mario is in.
    Objects(ObjectsAsked),
    /// The game's picture.
    Picture(Shot),
    /// The controller held so, for `frames` of the game's frames.
    Pad(HeldPad),
    /// The controller held through these steps, one after another.
    Press(Vec<HeldPad>),
    /// A line said in the chat.
    Say(String),
    /// Mario sent somewhere, or stopped.
    Travel(Order),
    /// Mario put somewhere in his area.
    Teleport(Target),
    /// Mario's power meter filled, and his lives set if a number is given.
    Heal(Option<i8>),
}

impl Request {
    /// Whether it takes the controller, moves Mario or changes him. Asked by a bot in its
    /// last lines as it went, such a request is for nobody, and is not carried out: it would
    /// replace what the player sent Mario to do, which the bot's leaving does not put back.
    #[must_use]
    pub const fn acts_on_the_game(&self) -> bool {
        matches!(
            self,
            Self::Pad(_) | Self::Press(_) | Self::Travel(_) | Self::Teleport(_) | Self::Heal(_)
        )
    }
}

/// A request, with the ticket its answers are sent under.
#[derive(Clone, Debug, PartialEq)]
pub struct Asked {
    pub request: Request,
    pub ticket: u32,
}

fn number(request: &Value, key: &str) -> Result<Option<f64>, String> {
    match request.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_f64()
            .map(Some)
            .ok_or_else(|| format!("{key} is not a number")),
    }
}

fn whole<T: TryFrom<i64>>(request: &Value, key: &str) -> Result<Option<T>, String> {
    let Some(value) = number(request, key)? else {
        return Ok(None);
    };
    let wrong = || format!("{key} is not a whole number in range");
    if value.fract() != 0.0 || value.abs() > 1e9 {
        return Err(wrong());
    }
    // A float has no checked conversion to an integer; the shortest decimal of a whole one,
    // which is its digits, does.
    format!("{value}")
        .parse::<i64>()
        .ok()
        .and_then(|value| T::try_from(value).ok())
        .map(Some)
        .ok_or_else(wrong)
}

fn text<'a>(request: &'a Value, key: &str) -> Result<&'a str, String> {
    request
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{key} is missing, or not text"))
}

/// The player a request is after, by name. An empty one is refused, as the chat refuses
/// `/follow` with none: every name begins with nothing, so it would go after whoever is alone
/// in a level.
fn player(request: &Value) -> Result<String, String> {
    let name = text(request, "player")?;
    if name.trim().is_empty() {
        return Err("player is empty: give a player's name".to_owned());
    }
    Ok(name.to_owned())
}

fn buttons(request: &Value) -> Result<u16, String> {
    let Some(given) = request.get("buttons") else {
        return Ok(0);
    };
    let names = given
        .as_array()
        .ok_or("buttons is not a list of names, as [\"A\", \"Z\"]")?;
    names.iter().try_fold(0, |held, name| {
        let name = name.as_str().ok_or("a button is not a name")?;
        let wanted = name.trim().to_ascii_uppercase();
        BUTTONS
            .iter()
            .find(|(known, _)| *known == wanted)
            .map(|(_, bit)| held | bit)
            .ok_or_else(|| format!("there is no button {name}"))
    })
}

fn stick(request: &Value) -> Result<[i8; 2], String> {
    let Some(given) = request.get("stick") else {
        return Ok([0, 0]);
    };
    match given.as_array() {
        Some([Value::Number(x), Value::Number(y)]) if x.abs() <= 1.0 && y.abs() <= 1.0 => Ok([
            travel::stick_value(single(*x)),
            travel::stick_value(single(*y)),
        ]),
        _ => Err("stick is not [x, y], each from -1 to 1".to_owned()),
    }
}

/// A number of JSON's as the game keeps its own: a float has no checked conversion to a
/// narrower one, and the shortest decimal of the wide one read as the narrow one is it.
fn single(value: f64) -> f32 {
    format!("{value}").parse().unwrap_or(f32::NAN)
}

/// The point a request names with `x`, `y` and `z`.
fn point(request: &Value) -> Result<[f32; 3], String> {
    let along = |key| number(request, key)?.ok_or(format!("{key} is missing"));
    Ok([along("x")?, along("y")?, along("z")?].map(single))
}

/// One hold of the controller: a `pad` request, or a step of a `press`.
fn held_pad(request: &Value) -> Result<HeldPad, String> {
    let frames = whole::<u16>(request, "frames")?.unwrap_or(1);
    if frames > PAD_FRAMES_MOST {
        return Err(format!("frames is at most {PAD_FRAMES_MOST}"));
    }
    Ok(HeldPad {
        buttons: buttons(request)?,
        stick: stick(request)?,
        frames,
    })
}

/// The holds of a `press`, which together last no longer than one `pad` may.
fn press_steps(request: &Value) -> Result<Vec<HeldPad>, String> {
    let steps = request.get("steps").and_then(Value::as_array).ok_or(
        "steps is missing, or not a list of holds, as [{\"buttons\":[\"A\"],\"frames\":10}]",
    )?;
    if steps.is_empty() || steps.len() > PRESS_STEPS_MOST {
        return Err(format!("steps has from 1 to {PRESS_STEPS_MOST} holds"));
    }
    let holds = steps.iter().map(held_pad).collect::<Result<Vec<_>, _>>()?;
    if holds.iter().any(|hold| hold.frames == 0) {
        return Err("each of steps lasts at least 1 frame".to_owned());
    }
    let frames: u32 = holds.iter().map(|hold| u32::from(hold.frames)).sum();
    if frames > u32::from(PAD_FRAMES_MOST) {
        return Err(format!(
            "the frames of steps are at most {PAD_FRAMES_MOST} together"
        ));
    }
    Ok(holds)
}

/// Which objects an `objects` request asks for.
fn objects_asked(request: &Value) -> Result<ObjectsAsked, String> {
    let kind = |name: &Value| {
        let name = name.as_str().ok_or("a kind is not a name")?;
        let wanted = name.trim().to_ascii_lowercase();
        ThingKind::ALL
            .into_iter()
            .find(|kind| kind.name() == wanted)
            .ok_or_else(|| {
                let kinds: Vec<&str> = ThingKind::ALL.iter().map(|kind| kind.name()).collect();
                format!(
                    "there is no kind {name}: the kinds are {}",
                    kinds.join(", ")
                )
            })
    };
    let kinds = match request.get("kinds") {
        None | Some(Value::Null) => Vec::new(),
        Some(given) => given
            .as_array()
            .ok_or("kinds is not a list of names, as [\"door\", \"warp\"]")?
            .iter()
            .map(kind)
            .collect::<Result<_, String>>()?,
    };
    let within = number(request, "within")?.map(single);
    if within.is_some_and(|within| within.is_nan() || within <= 0.0) {
        return Err("within is a distance above 0".to_owned());
    }
    let most = whole::<usize>(request, "limit")?.unwrap_or(OBJECTS_USUAL);
    if !(1..=OBJECTS_MOST).contains(&most) {
        return Err(format!("limit is from 1 to {OBJECTS_MOST}"));
    }
    Ok(ObjectsAsked {
        kinds,
        within,
        most,
    })
}

/// Where a `teleport` request puts Mario: a point, an object or an exit, and only one.
fn target(request: &Value) -> Result<Target, String> {
    let has_point = ["x", "y", "z"].iter().any(|key| request.get(key).is_some());
    match (
        has_point,
        whole::<u8>(request, "object")?,
        whole::<u8>(request, "node")?,
    ) {
        (true, None, None) => Ok(Target::Point(point(request)?)),
        (false, Some(object), None) => Ok(Target::Object(object)),
        (false, None, Some(node)) => Ok(Target::Exit(node)),
        _ => Err(
            "give one of: x, y and z, a point; object, an id from objects; or node, an exit \
             from map"
                .to_owned(),
        ),
    }
}

/// Whose a picture is to have, as the request says under `key`: everyone's if it says
/// nothing or true, nobody's if false, or those of the players it lists by name.
fn shown(request: &Value, key: &str) -> Result<Shown, String> {
    let names = match request.get(key) {
        None | Some(Value::Null | Value::Bool(true)) => return Ok(Shown::Everyone),
        Some(Value::Bool(false)) => return Ok(Shown::Nobody),
        Some(names) => names,
    };
    let wrong = || format!("{key} is true, false, or a list of players' names");
    let names = names.as_array().ok_or_else(wrong)?;
    let names = names.iter().map(|name| name.as_str().map(str::to_owned));
    let names = names.collect::<Option<_>>().ok_or_else(wrong)?;
    Ok(Shown::Named(names))
}

/// The file a `picture` request asks for: a PNG unless its `format` names a JPEG, which may
/// give its `quality`. A PNG has no quality, and one asked for is refused rather than left
/// unheeded.
fn picture_format(request: &Value) -> Result<Format, String> {
    let quality = whole::<u8>(request, "quality")?;
    let named = match request.get("format") {
        None | Some(Value::Null) => "png".to_owned(),
        Some(given) => given
            .as_str()
            .ok_or("format is \"png\" or \"jpeg\"")?
            .trim()
            .to_ascii_lowercase(),
    };
    match (named.as_str(), quality) {
        ("png", None) => Ok(Format::Png),
        ("png", Some(_)) => {
            Err("quality is for a jpeg: a png keeps every pixel as it was".to_owned())
        }
        ("jpeg" | "jpg", quality) => {
            let quality = quality.unwrap_or(PICTURE_QUALITY_USUAL);
            if !(1..=100).contains(&quality) {
                return Err("quality is from 1 to 100".to_owned());
            }
            Ok(Format::Jpeg(quality))
        }
        (other, _) => Err(format!(
            "there is no format {other}: the formats are png and jpeg"
        )),
    }
}

/// What a line from a bot asks; the words that say what is wrong with it if it asks nothing.
///
/// # Errors
/// What is wrong with the request, in words.
pub fn read_request(request: &Value) -> Result<Request, String> {
    let kind = text(request, "type")?;
    Ok(match kind {
        "hello" => Request::Hello,
        "help" => Request::Help,
        "look" => Request::Look,
        "map" => Request::Map,
        "objects" => Request::Objects(objects_asked(request)?),
        "picture" => {
            let scale = whole::<u8>(request, "scale")?.unwrap_or(2);
            if !(1..=PICTURE_SCALE_MOST).contains(&scale) {
                return Err(format!("scale is from 1 to {PICTURE_SCALE_MOST}"));
            }
            let bits = whole::<u8>(request, "bits")?.unwrap_or(PICTURE_BITS_MOST);
            if !(1..=PICTURE_BITS_MOST).contains(&bits) {
                return Err(format!("bits is from 1 to {PICTURE_BITS_MOST}"));
            }
            Request::Picture(Shot {
                scale,
                bits,
                chat: shown(request, "chat")?,
                names: shown(request, "names")?,
                format: picture_format(request)?,
            })
        }
        "pad" => Request::Pad(held_pad(request)?),
        "press" => Request::Press(press_steps(request)?),
        "say" => Request::Say(text(request, "text")?.to_owned()),
        "warp" => Request::Travel(Order::Warp {
            level: whole(request, "level")?.ok_or("level is missing")?,
            area: whole(request, "area")?,
        }),
        "exit" => Request::Travel(Order::Exit(
            whole(request, "node")?.ok_or("node is missing: an exit's node, from map")?,
        )),
        "teleport" => Request::Teleport(target(request)?),
        "goto" => Request::Travel(Order::Goto(player(request)?)),
        "follow" => Request::Travel(Order::Follow(player(request)?)),
        "go" => Request::Travel(Order::Go(point(request)?)),
        "stop" => Request::Travel(Order::Stop),
        "heal" => {
            let lives = whole::<i8>(request, "lives")?;
            if lives.is_some_and(|lives| !(1..=LIVES_MOST).contains(&lives)) {
                return Err(format!("lives is from 1 to {LIVES_MOST}"));
            }
            Request::Heal(lives)
        }
        other => {
            let known: Vec<&str> = REQUESTS.iter().map(|(name, _)| *name).collect();
            return Err(format!(
                "there is no request {other}: the requests are {}",
                known.join(", ")
            ));
        }
    })
}

/// Adds what `stream` has for reading now to `inbox`; whether the connection has closed.
fn read_into(stream: &mut TcpStream, inbox: &mut Vec<u8>) -> bool {
    let mut buffer = [0; 4096];
    // Nothing more is read while this much waits: requests are taken a few at each call, and a
    // bot that sends them faster would otherwise fill the inbox without end. What it sends
    // meanwhile waits in its own connection.
    while inbox.len() <= LINE_MOST * 2 {
        match stream.read(&mut buffer) {
            Ok(0) => return true,
            Ok(read) => inbox.extend(buffer.get(..read).unwrap_or_default()),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return false,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return true,
        }
    }
    false
}

/// A connected bot.
#[derive(Debug)]
struct Client {
    stream: TcpStream,
    inbox: Vec<u8>,
    outbox: Vec<u8>,
    greeted: bool,
    /// When it was taken, which `HELLO_WITHIN` counts from.
    connected: Instant,
    /// How often it is sent the state, and when next.
    watch: Option<(Duration, Instant)>,
}

/// What a bot is told while the session has bots turned off (`b3313_protocol::Rule::Bots`):
/// as the answer to its hello, or as it is let go.
pub const BOTS_TURNED_OFF: &str = "Bots are turned off in this session: no bot may play a game \
                                   in it until they are allowed again.";

/// An error the bridge sends just before it closes the connection: `closing` tells it from a
/// refusal (`Bots::refuse`), which leaves the connection open.
fn parting(why: &str) -> Value {
    Value::object([
        ("type", "error".into()),
        ("error", why.into()),
        ("closing", true.into()),
    ])
}

/// A request still to be answered.
#[derive(Debug)]
struct Open {
    ticket: u32,
    /// The `id` the bot gave it, if any, which its answers carry as `re`.
    id: Option<Value>,
    /// Whether it was said to be under way, as a warp or a press, and waits for its `done`.
    under_way: bool,
}

/// The bot API's port, and the bot connected to it, if one is.
#[derive(Debug)]
pub struct Bots {
    listener: TcpListener,
    client: Option<Client>,
    next_ticket: u32,
    open: Vec<Open>,
    /// Why no bot may play now, while none may: the port stays open, so that a bot is told
    /// why, and not only that nothing listens.
    off: Option<&'static str>,
}

impl Bots {
    /// Opens the port on 127.0.0.1, for programs on this PC alone.
    ///
    /// # Errors
    /// Fails if the port cannot be opened, as when another program has it.
    pub fn open(port: u16) -> io::Result<Self> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            client: None,
            next_ticket: 1,
            open: Vec::new(),
            off: None,
        })
    }

    /// Whether a bot may play now.
    #[must_use]
    pub const fn is_on(&self) -> bool {
        self.off.is_none()
    }

    /// Lets bots play again, or with `why` none: a hello is then refused with it, and a bot
    /// playing is told it and let go at the next `poll`.
    pub const fn turn_off(&mut self, why: Option<&'static str>) {
        self.off = why;
    }

    /// Where bots connect.
    ///
    /// # Errors
    /// Fails if the system cannot say, which it always can for an open port.
    pub fn address(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Whether a bot is connected and has said hello.
    #[must_use]
    pub fn has_bot(&self) -> bool {
        self.client.as_ref().is_some_and(|client| client.greeted)
    }

    /// Takes a new connection, and what the bot sent since the last call: the requests the
    /// session must answer, `LINES_PER_POLL` at most, the rest kept for the next call. The bot
    /// is let go if it closed the connection, or sent a line that is not JSON before its
    /// hello; the returned flag says one was, so that what it held is let go too. A bot that
    /// closed the connection is not waited for: what it sent past those is dropped.
    pub fn poll(&mut self, now: Instant) -> (Vec<Asked>, bool) {
        if let Some(why) = self.off
            && self.has_bot()
        {
            // Told unasked, with no `re`: an error that answers nothing it sent.
            self.send(&parting(why));
            self.close();
            return (Vec::new(), true);
        }
        self.accept(now);
        let Some(client) = &mut self.client else {
            return (Vec::new(), false);
        };
        let mut closed = read_into(&mut client.stream, &mut client.inbox);
        let mut lines = Vec::new();
        let mut taken = 0;
        while lines.len() < LINES_PER_POLL {
            let rest = client.inbox.get(taken..).unwrap_or_default();
            let Some(end) = rest.iter().position(|&byte| byte == b'\n') else {
                break;
            };
            let line = String::from_utf8_lossy(rest.get(..end).unwrap_or_default());
            let line = line.trim();
            if !line.is_empty() {
                lines.push(line.to_owned());
            }
            taken += end + 1;
        }
        client.inbox.drain(..taken);
        // A line this long without its end is no request.
        closed |= client.inbox.len() > LINE_MOST && !client.inbox.contains(&b'\n');
        let mut asked = Vec::new();
        for line in &lines {
            match self.take_line(line, now) {
                Ok(Some(one)) => asked.push(one),
                Ok(None) => {}
                Err(()) => {
                    closed = true;
                    break;
                }
            }
        }
        closed |= self.client.as_ref().is_some_and(|client| {
            !client.greeted && now.saturating_duration_since(client.connected) >= HELLO_WITHIN
        });
        if closed {
            let had_greeted = self.has_bot();
            self.close();
            return (asked, had_greeted);
        }
        (asked, false)
    }

    /// Lets the bot go, once what it was last told is written, as far as the connection takes
    /// it now: a refusal of its hello, or why it is let go.
    fn close(&mut self) {
        if let Some(client) = &mut self.client {
            let _ = client.stream.write_all(&client.outbox);
        }
        self.client = None;
        self.open.clear();
    }

    /// Accepts a connection; while a bot is connected, says so to another and closes it.
    fn accept(&mut self, now: Instant) {
        while let Ok((mut stream, _)) = self.listener.accept() {
            if self.client.is_some() {
                let busy = parting(
                    "another bot is playing this game: one bot plays a game at a time, so close \
                     the other, or use another bot game's port",
                );
                let _ = writeln!(stream, "{busy}");
                continue;
            }
            if stream.set_nonblocking(true).is_err() || stream.set_nodelay(true).is_err() {
                continue;
            }
            self.client = Some(Client {
                stream,
                inbox: Vec::new(),
                outbox: Vec::new(),
                greeted: false,
                connected: now,
                watch: None,
            });
        }
    }

    /// One line from the bot: a request for the session, one answered here, or, before the
    /// bot has said hello, anything else, which ends the connection.
    fn take_line(&mut self, line: &str, now: Instant) -> Result<Option<Asked>, ()> {
        let greeted = self.has_bot();
        let parsed = json::parse(line);
        let id = parsed
            .as_ref()
            .ok()
            .and_then(|value| value.get("id"))
            .cloned();
        let request = parsed.and_then(|value| {
            if value.get("type").and_then(Value::as_str) == Some("watch") {
                return Ok(Err(number(&value, "every")?));
            }
            read_request(&value).map(Ok)
        });
        let ticket = self.ticket(id);
        match request {
            Err(_) if !greeted => Err(()),
            // Answered with why, and the connection closed with it.
            Ok(Ok(Request::Hello)) if let Some(why) = self.off => {
                self.answer(ticket, parting(why), true);
                Err(())
            }
            Ok(Ok(Request::Hello)) => {
                if let Some(client) = &mut self.client {
                    client.greeted = true;
                }
                Ok(Some(Asked {
                    request: Request::Hello,
                    ticket,
                }))
            }
            _ if !greeted => {
                self.refuse(ticket, "say hello first: {\"type\":\"hello\"}");
                Ok(None)
            }
            Err(why) => {
                self.refuse(ticket, &why);
                Ok(None)
            }
            Ok(Err(every)) => {
                let period = every.filter(|&seconds| seconds > 0.0).map(|seconds| {
                    Duration::try_from_secs_f64(seconds)
                        .unwrap_or(WATCH_SLOWEST)
                        .clamp(WATCH_FASTEST, WATCH_SLOWEST)
                });
                if let Some(client) = &mut self.client {
                    client.watch = period.map(|period| (period, now));
                }
                self.reply(ticket, Value::object([("type", "ok".into())]));
                Ok(None)
            }
            Ok(Ok(request)) => Ok(Some(Asked { request, ticket })),
        }
    }

    fn ticket(&mut self, id: Option<Value>) -> u32 {
        let ticket = self.next_ticket;
        self.next_ticket = self.next_ticket.wrapping_add(1).max(1);
        self.open.push(Open {
            ticket,
            id,
            under_way: false,
        });
        if self.open.len() > OPEN_MOST {
            // The oldest still to be answered at all goes first: one under way, as a follow
            // that may last the whole session, is still to be told its `done` under its id.
            let oldest = self.open.iter().position(|open| !open.under_way);
            self.open.remove(oldest.unwrap_or(0));
        }
        ticket
    }

    /// Answers request `ticket` with `answer`, carrying the `id` the bot gave the request as
    /// `re`. A ticket of a request that is still under way, as a warp, stays open for its
    /// `done`; `close` says this is the last answer.
    fn answer(&mut self, ticket: u32, mut answer: Value, close: bool) {
        let index = self.open.iter().position(|open| open.ticket == ticket);
        let id = index.and_then(|index| {
            if close {
                return Some(self.open.remove(index).id);
            }
            let open = self.open.get_mut(index)?;
            open.under_way = true;
            Some(open.id.clone())
        });
        let id = id.flatten();
        if let Some(id) = id {
            answer.insert("re", id);
        }
        self.send(&answer);
    }

    /// The answer to request `ticket`.
    pub fn reply(&mut self, ticket: u32, answer: Value) {
        self.answer(ticket, answer, true);
    }

    /// An answer to request `ticket` that it has more to come: Mario is on his way.
    pub fn started(&mut self, ticket: u32, words: &str) {
        let answer = Value::object([("type", "ok".into()), ("doing", words.into())]);
        self.answer(ticket, answer, false);
    }

    /// Request `ticket` cannot be done, for the reason given. The connection stays open, as
    /// `closing` says: a bot tells it from an error the bridge sends as it closes, though
    /// neither has a `re` when the request had no `id`.
    pub fn refuse(&mut self, ticket: u32, why: &str) {
        let answer = Value::object([
            ("type", "error".into()),
            ("error", why.into()),
            ("closing", false.into()),
        ]);
        self.answer(ticket, answer, true);
    }

    /// How an order a bot gave went.
    pub fn report(&mut self, ticket: u32, report: &Report) {
        let answer = Value::object([
            ("type", "done".into()),
            ("ok", report.done.into()),
            ("words", report.words.as_str().into()),
        ]);
        self.answer(ticket, answer, true);
    }

    /// Tells the bot of something that happened, once it has said hello.
    pub fn tell(&mut self, news: &Value) {
        if self.has_bot() {
            self.send(news);
        }
    }

    /// Whether the bot watches the state and is due to be sent it.
    pub fn is_watch_due(&mut self, now: Instant) -> bool {
        let Some(client) = self.client.as_mut().filter(|client| client.greeted) else {
            return false;
        };
        match &mut client.watch {
            Some((period, next)) if now >= *next => {
                // A period is a day at most, which no clock is near the end of; but past its
                // end the bot is sent the state no more, rather than the bridge stopping.
                match now.checked_add(*period) {
                    Some(then) => *next = then,
                    None => client.watch = None,
                }
                true
            }
            _ => false,
        }
    }

    /// Whether the bot has so much it has not read waiting that it is not to be sent a
    /// picture more.
    #[must_use]
    pub fn is_backed_up(&self) -> bool {
        self.client
            .as_ref()
            .is_some_and(|client| client.outbox.len() > OUTBOX_FOR_A_PICTURE)
    }

    fn send(&mut self, message: &Value) {
        if let Some(client) = &mut self.client {
            let _ = writeln!(client.outbox, "{message}");
        }
    }

    /// Writes what the bot has yet to be sent, as much as it takes now. A bot that has not
    /// read for so long that too much waits is let go; the returned flag says so.
    pub fn flush(&mut self) -> bool {
        let Some(client) = &mut self.client else {
            return false;
        };
        while !client.outbox.is_empty() {
            match client.stream.write(&client.outbox) {
                Ok(0) => break,
                Ok(written) => {
                    client.outbox.drain(..written);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => {
                    client.outbox.clear();
                    break;
                }
            }
        }
        if client.outbox.len() > OUTBOX_MOST {
            let had_greeted = client.greeted;
            self.client = None;
            self.open.clear();
            return had_greeted;
        }
        false
    }
}

/// How long a player must have been in an area they came to before they are said to have
/// moved: in the first moments the game may tell of their place before their position.
const ARRIVED_AFTER: Duration = Duration::from_millis(500);

/// A place and a position in it.
type Spot = ((i16, u8), [f32; 3]);

/// Where one player is known to be, and where they are arriving, since when.
#[derive(Debug, Default)]
struct Track {
    settled: Option<Spot>,
    arriving: Option<((i16, u8), Instant)>,
}

impl Track {
    /// Notes where the player is now; where they came from and to, once they have arrived
    /// somewhere new.
    fn observe(&mut self, now: Spot, at: Instant) -> Option<(Spot, Spot)> {
        let Some(settled) = self.settled else {
            self.settled = Some(now);
            return None;
        };
        if now.0 == settled.0 {
            self.arriving = None;
            self.settled = Some(now);
            return None;
        }
        match self.arriving {
            Some((place, since)) if place == now.0 => {
                if at.saturating_duration_since(since) < ARRIVED_AFTER {
                    return None;
                }
                self.arriving = None;
                self.settled = Some(now);
                Some((settled, now))
            }
            _ => {
                self.arriving = Some((now.0, at));
                None
            }
        }
    }
}

/// Who went from one area to another, by watching where everyone is from turn to turn.
#[derive(Debug, Default)]
pub struct Arrivals {
    mine: Track,
    theirs: Vec<(PlayerId, Track)>,
}

impl Arrivals {
    /// What has moved since the last turn, as news for a bot: `{"type":"moved", ...}` for each
    /// player who has arrived in another area than they were last in, with where they left
    /// from, which is where a painting, a door or a pipe took them, and where they came to.
    pub fn moved(&mut self, seen: &Seen<'_>, my_name: Option<&str>) -> Vec<Value> {
        let mut news = Vec::new();
        if seen.playing
            && let Some((from, to)) = self
                .mine
                .observe((seen.place, seen.mario.position), seen.now)
        {
            news.push(told::moved(my_name, true, from, to));
        }
        let mut theirs = Vec::with_capacity(seen.others.len());
        for other in seen.others {
            let known = self
                .theirs
                .iter()
                .position(|(player, _)| *player == other.player);
            let mut track = match known {
                Some(index) => self.theirs.swap_remove(index).1,
                None => Track::default(),
            };
            if let Some((from, to)) = track.observe((other.place, other.position), seen.now) {
                news.push(told::moved(Some(&other.name), false, from, to));
            }
            theirs.push((other.player, track));
        }
        self.theirs = theirs;
        news
    }
}

#[cfg(test)]
mod tests;
