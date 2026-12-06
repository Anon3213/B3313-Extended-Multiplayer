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
const OBJECTS_MOST: usize = 240;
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
            if lives.is_some_and(|lives| !(1..=99).contains(&lives)) {
                return Err("lives is from 1 to 99".to_owned());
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
mod tests {
    use super::{
        Arrivals, Asked, Bots, ObjectsAsked, REQUESTS, Request, Shot, Shown, Target, read_request,
        welcome,
    };
    use crate::game::{Mario, ThingKind};
    use crate::json::{self, Value};
    use crate::mailbox::HeldPad;
    use crate::picture::Format;
    use crate::travel::{Order, Other, Seen};
    use b3313_protocol::PlayerId;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpStream;
    use std::time::{Duration, Instant};

    fn request(line: &str) -> Result<Request, String> {
        read_request(&json::parse(line)?)
    }

    #[test]
    fn requests_are_read_with_their_values_checked() {
        assert_eq!(
            request(r#"{"type":"pad","buttons":["a","Z"],"stick":[0,1],"frames":30}"#),
            Ok(Request::Pad(HeldPad {
                buttons: 0xA000,
                stick: [0, 80],
                frames: 30
            }))
        );
        assert_eq!(
            request(r#"{"type":"pad"}"#),
            Ok(Request::Pad(HeldPad {
                buttons: 0,
                stick: [0, 0],
                frames: 1
            }))
        );
        assert_eq!(
            request(r#"{"type":"warp","level":9,"area":2}"#),
            Ok(Request::Travel(Order::Warp {
                level: 9,
                area: Some(2)
            }))
        );
        assert_eq!(
            request(r#"{"type":"go","x":1.5,"y":0,"z":-3}"#),
            Ok(Request::Travel(Order::Go([1.5, 0.0, -3.0])))
        );
        assert_eq!(
            request(r#"{"type":"follow","player":"Luigi"}"#),
            Ok(Request::Travel(Order::Follow("Luigi".into())))
        );
        for wrong in [
            r#"{"type":"pad","buttons":["X"]}"#,
            r#"{"type":"pad","stick":[2,0]}"#,
            r#"{"type":"pad","frames":901}"#,
            r#"{"type":"pad","frames":1.5}"#,
            r#"{"type":"warp","level":9.5}"#,
            r#"{"type":"warp"}"#,
            r#"{"type":"say"}"#,
            // No name: it would go after whoever is alone in a level.
            r#"{"type":"follow","player":""}"#,
            r#"{"type":"goto","player":"  "}"#,
            r#"{"type":"fly"}"#,
            r#"{"kind":"look"}"#,
        ] {
            assert!(request(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_picture_keeps_of_the_chat_only_the_rows_of_the_players_named() -> Result<(), String> {
        use crate::people::ChatDrawn;
        use crate::text::ChatSize;
        let asked = r#"{"type":"picture","chat":["LUIGI","Peach"],"names":["Peach"]}"#;
        let Request::Picture(Shot { chat, names, .. }) = read_request(&json::parse(asked)?)? else {
            return Err("not a picture".to_owned());
        };
        assert_eq!(
            chat,
            Shown::Named(vec!["LUIGI".to_owned(), "Peach".to_owned()])
        );
        // The names over the players are asked for apart, and in any case too.
        assert!(names.shows("peach") && !names.shows("Luigi"));
        // Luigi's row stays, in whatever case he was named; Wario's, the server's and the row
        // the game's own player types go.
        let by = |name: &str| Some(name.to_owned());
        let drawn = ChatDrawn {
            size: ChatSize::Normal,
            rows: vec![by("Luigi"), by("Wario"), None],
            typing: by("Mario"),
        };
        let blank = chat.blanks(&drawn).ok_or("nothing blanked")?;
        assert_eq!(blank.rows, [false, true, true]);
        assert!(blank.typing);
        // With no chat at all, every row; with all of it, nothing.
        let none = Shown::Nobody.blanks(&drawn).ok_or("nothing blanked")?;
        assert_eq!(none.rows, [true, true, true]);
        assert_eq!(Shown::Everyone.blanks(&drawn), None);
        Ok(())
    }

    #[test]
    fn the_requests_a_mapper_needs_are_read_with_their_values_checked() {
        assert_eq!(
            request(r#"{"type":"exit","node":25}"#),
            Ok(Request::Travel(Order::Exit(25)))
        );
        assert_eq!(
            request(r#"{"type":"teleport","x":1,"y":2.5,"z":-3}"#),
            Ok(Request::Teleport(Target::Point([1.0, 2.5, -3.0])))
        );
        assert_eq!(
            request(r#"{"type":"teleport","object":17}"#),
            Ok(Request::Teleport(Target::Object(17)))
        );
        assert_eq!(
            request(r#"{"type":"teleport","node":25}"#),
            Ok(Request::Teleport(Target::Exit(25)))
        );
        assert_eq!(
            request(r#"{"type":"objects"}"#),
            Ok(Request::Objects(ObjectsAsked::default()))
        );
        assert_eq!(
            request(r#"{"type":"objects","kinds":["Door","warp"],"within":2000,"limit":5}"#),
            Ok(Request::Objects(ObjectsAsked {
                kinds: vec![ThingKind::Door, ThingKind::Warp],
                within: Some(2000.0),
                most: 5,
            }))
        );
        // A picture is a PNG unless asked for as a JPEG, as it was before JPEG was offered.
        assert_eq!(
            request(r#"{"type":"picture"}"#),
            Ok(Request::Picture(Shot {
                scale: 2,
                bits: 5,
                chat: Shown::Everyone,
                names: Shown::Everyone,
                format: Format::Png,
            }))
        );
        assert_eq!(
            request(r#"{"type":"picture","scale":4,"bits":3,"chat":false,"names":false}"#),
            Ok(Request::Picture(Shot {
                scale: 4,
                bits: 3,
                chat: Shown::Nobody,
                names: Shown::Nobody,
                format: Format::Png,
            }))
        );
        assert_eq!(request(r#"{"type":"heal"}"#), Ok(Request::Heal(None)));
        assert_eq!(
            request(r#"{"type":"heal","lives":9}"#),
            Ok(Request::Heal(Some(9)))
        );
        let steps = r#"{"type":"press","steps":[{"stick":[0,1],"frames":20},{"buttons":["A"]}]}"#;
        assert_eq!(
            request(steps),
            Ok(Request::Press(vec![
                HeldPad {
                    buttons: 0,
                    stick: [0, 80],
                    frames: 20
                },
                HeldPad {
                    buttons: 0x8000,
                    stick: [0, 0],
                    frames: 1
                },
            ]))
        );
        for wrong in [
            r#"{"type":"exit"}"#,
            r#"{"type":"exit","node":256}"#,
            // A point and an object at once: which is meant is not for the bridge to pick.
            r#"{"type":"teleport","x":1,"y":2,"z":3,"object":17}"#,
            r#"{"type":"teleport","object":17,"node":25}"#,
            r#"{"type":"teleport"}"#,
            r#"{"type":"teleport","x":1}"#,
            r#"{"type":"objects","kinds":["dragon"]}"#,
            r#"{"type":"objects","within":0}"#,
            r#"{"type":"objects","limit":0}"#,
            r#"{"type":"objects","limit":241}"#,
            r#"{"type":"picture","scale":0}"#,
            r#"{"type":"picture","scale":5}"#,
            r#"{"type":"picture","bits":0}"#,
            r#"{"type":"picture","bits":6}"#,
            r#"{"type":"picture","chat":"no"}"#,
            r#"{"type":"picture","chat":["Luigi",7]}"#,
            r#"{"type":"picture","names":"no"}"#,
            r#"{"type":"heal","lives":0}"#,
            r#"{"type":"press"}"#,
            r#"{"type":"press","steps":[]}"#,
            r#"{"type":"press","steps":[{"frames":0}]}"#,
            // Longer together than one hold may last.
            r#"{"type":"press","steps":[{"frames":900},{"frames":1}]}"#,
            r#"{"type":"press","steps":[{"buttons":["X"]}]}"#,
        ] {
            assert!(request(wrong).is_err(), "{wrong}");
        }
        // A kind there is none of is answered with those there are, for a bot to ask again.
        let unknown = request(r#"{"type":"objects","kinds":["dragon"]}"#);
        assert!(unknown.is_err_and(|why| why.contains("door, warp, star")));
    }

    #[test]
    fn a_picture_is_a_png_unless_asked_for_as_a_jpeg() {
        let format = |line: &str| match request(line) {
            Ok(Request::Picture(shot)) => Ok(shot.format),
            other => Err(format!("{other:?}")),
        };
        assert_eq!(format(r#"{"type":"picture"}"#), Ok(Format::Png));
        assert_eq!(
            format(r#"{"type":"picture","format":"png"}"#),
            Ok(Format::Png)
        );
        assert_eq!(
            format(r#"{"type":"picture","format":"JPEG","quality":40}"#),
            Ok(Format::Jpeg(40))
        );
        assert_eq!(
            format(r#"{"type":"picture","format":"jpg"}"#),
            Ok(Format::Jpeg(85))
        );
        for wrong in [
            r#"{"type":"picture","format":"gif"}"#,
            r#"{"type":"picture","format":7}"#,
            r#"{"type":"picture","format":"jpeg","quality":0}"#,
            r#"{"type":"picture","format":"jpeg","quality":101}"#,
            r#"{"type":"picture","format":"jpeg","quality":50.5}"#,
            // A PNG has no quality, and is not to be taken for one that heeded it.
            r#"{"type":"picture","quality":50}"#,
        ] {
            assert!(format(wrong).is_err(), "{wrong}");
        }
    }

    /// `help` and `welcome` tell a bot of the requests in `REQUESTS`: each must be one the
    /// bridge reads, and a request it reads that is not listed would be one no bot is told of.
    #[test]
    fn the_requests_listed_are_the_requests_read() {
        for (name, _) in REQUESTS {
            if name == "watch" {
                // Read where the bot's connection is, which keeps what it watches.
                continue;
            }
            let read = request(&format!(r#"{{"type":"{name}"}}"#));
            assert!(
                !read.is_err_and(|why| why.starts_with("there is no request")),
                "{name}"
            );
        }
        let unknown = request(r#"{"type":"fly"}"#).err().unwrap_or_default();
        for (name, _) in REQUESTS {
            assert!(unknown.contains(name), "{name} is not in: {unknown}");
        }
    }

    #[test]
    fn a_player_who_changes_area_is_news_with_where_they_left() {
        fn seen(others: &[Other], place: (i16, u8), mario: Mario, now: Instant) -> Seen<'_> {
            Seen {
                now,
                playing: true,
                in_level: true,
                paused: false,
                place,
                area_loads: 0,
                mario,
                others,
                game: 1,
            }
        }
        let player = PlayerId::new(3).unwrap_or_else(|| unreachable!());
        let at = |place: (i16, u8), x: f32| Other {
            player,
            name: "Luigi".into(),
            place,
            position: [x, 0.0, 0.0],
            yaw: 0,
        };
        let mario = Mario {
            position: [0.0; 3],
            velocity: [0.0; 3],
            forward_speed: 0.0,
            yaw: 0,
            action: 0,
            health: 0,
            coins: 0,
            stars: 0,
            lives: 0,
            camera_yaw: None,
            floor: None,
        };
        let start = Instant::now();
        let mut arrivals = Arrivals::default();
        let first = [at((9, 1), 10.0)];
        assert_eq!(
            arrivals.moved(&seen(&first, (9, 1), mario, start), Some("Bot")),
            []
        );
        let second = [at((9, 1), 20.0)];
        assert_eq!(
            arrivals.moved(&seen(&second, (9, 1), mario, start), Some("Bot")),
            []
        );
        // Elsewhere, but only just: not yet news, as the place may be told before the
        // position.
        let just = [at((6, 1), 0.0)];
        assert_eq!(
            arrivals.moved(&seen(&just, (9, 2), mario, start), Some("Bot")),
            []
        );
        let settled = [at((6, 1), 99.0)];
        let later = start + Duration::from_secs(1);
        let news = arrivals.moved(&seen(&settled, (9, 2), mario, later), Some("Bot"));
        let text: Vec<String> = news.iter().map(Value::to_string).collect();
        assert_eq!(
            text,
            [
                r#"{"type":"moved","name":"Bot","you":true,"from":{"level":9,"area":1,"pos":[0,0,0]},"to":{"level":9,"area":2,"pos":[0,0,0]}}"#,
                r#"{"type":"moved","name":"Luigi","you":false,"from":{"level":9,"area":1,"pos":[20,0,0]},"to":{"level":6,"area":1,"pos":[99,0,0]}}"#,
            ]
        );
        // And news once only.
        assert_eq!(
            arrivals.moved(&seen(&settled, (9, 2), mario, later), Some("Bot")),
            []
        );
    }

    /// Reads the next line the bridge sent, as JSON.
    fn next(reader: &mut BufReader<TcpStream>) -> Result<Value, String> {
        let mut line = String::new();
        reader
            .read_line(&mut line)
            .map_err(|error| error.to_string())?;
        json::parse(line.trim())
    }

    /// Polls until what the bridge has taken in all, or its loss of the bot, is enough, or a
    /// while has passed.
    fn poll_until(bots: &mut Bots, done: impl Fn(&[Asked], bool) -> bool) -> (Vec<Asked>, bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut all = Vec::new();
        loop {
            let (asked, lost) = bots.poll(Instant::now());
            all.extend(asked);
            bots.flush();
            if done(&all, lost) || Instant::now() > deadline {
                return (all, lost);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_bot_says_hello_asks_and_is_answered_under_its_id() -> Result<(), Box<dyn std::error::Error>>
    {
        let mut bots = Bots::open(0)?;
        let mut bot = TcpStream::connect(bots.address()?)?;
        bot.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut reader = BufReader::new(bot.try_clone()?);
        writeln!(bot, r#"{{"type":"look","id":1}}"#)?;
        writeln!(bot, r#"{{"type":"hello","id":"h"}}"#)?;
        writeln!(bot, r#"{{"type":"say","text":"hi","id":2}}"#)?;
        let (asked, _) = poll_until(&mut bots, |asked, _| asked.len() >= 2);
        let requests: Vec<&Request> = asked.iter().map(|one| &one.request).collect();
        assert_eq!(requests, [&Request::Hello, &Request::Say("hi".into())]);
        assert!(bots.has_bot());
        // Asked before hello: refused, under its id, and the bot stays.
        let refused = next(&mut reader)?;
        assert_eq!(refused.get("re"), Some(&Value::Number(1.0)));
        assert_eq!(refused.get("type").and_then(Value::as_str), Some("error"));

        let hello = asked.first().map_or_default(|one| one.ticket);
        let player = PlayerId::new(1).unwrap_or_else(|| unreachable!());
        bots.reply(hello, welcome(1, player, Some("Bot")));
        bots.flush();
        let welcomed = next(&mut reader)?;
        assert_eq!(welcomed.get("re").and_then(Value::as_str), Some("h"));
        assert_eq!(welcomed.get("player").and_then(Value::as_f64), Some(1.0));

        // Not JSON, after hello: refused, and the bot stays.
        writeln!(bot, "nonsense")?;
        let until = Instant::now() + Duration::from_millis(200);
        poll_until(&mut bots, |_, _| Instant::now() > until);
        let wrong = next(&mut reader)?;
        assert_eq!(wrong.get("type").and_then(Value::as_str), Some("error"));
        assert_eq!(wrong.get("re"), None);
        assert_eq!(
            wrong.get("closing"),
            Some(&Value::Bool(false)),
            "the connection stays"
        );
        assert!(bots.has_bot());

        // A second bot is told this game has one, and the first goes on.
        let second = TcpStream::connect(bots.address()?)?;
        second.set_read_timeout(Some(Duration::from_secs(5)))?;
        // Polled for a moment, not once: on Linux a connection made may not yet be waiting to
        // be accepted as `connect` returns.
        let until = Instant::now() + Duration::from_millis(200);
        poll_until(&mut bots, |_, _| Instant::now() > until);
        let mut second = BufReader::new(second);
        let busy = next(&mut second)?;
        assert_eq!(busy.get("type").and_then(Value::as_str), Some("error"));
        assert_eq!(busy.get("closing"), Some(&Value::Bool(true)));
        assert!(bots.has_bot());

        // Gone, it is let go, and what it held must be too.
        drop(reader);
        drop(bot);
        let (_, lost) = poll_until(&mut bots, |_, lost| lost);
        assert!(lost);
        assert!(!bots.has_bot());
        Ok(())
    }

    #[test]
    fn a_connection_that_does_not_begin_with_hello_is_closed()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut bots = Bots::open(0)?;
        let mut browser = TcpStream::connect(bots.address()?)?;
        browser.set_read_timeout(Some(Duration::from_millis(20)))?;
        write!(
            browser,
            "POST / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n{{\"type\":\"say\",\"text\":\"spam\"}}\n"
        )?;
        let mut reader = BufReader::new(browser);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut taken = Vec::new();
        // Closed without a word: the read ends, and nothing was taken from it.
        let closed = loop {
            taken.extend(bots.poll(Instant::now()).0);
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) => break true,
                _ if Instant::now() > deadline => break false,
                _ => {}
            }
        };
        assert!(closed);
        assert_eq!(taken, []);
        Ok(())
    }

    #[test]
    fn a_connection_that_never_says_hello_is_closed_for_the_bot_after_it()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut bots = Bots::open(0)?;
        let silent = TcpStream::connect(bots.address()?)?;
        silent.set_read_timeout(Some(Duration::from_secs(5)))?;
        let connected = Instant::now();
        // Taken, and given its while to say hello.
        let deadline = connected + Duration::from_secs(5);
        while bots.client.is_none() && Instant::now() < deadline {
            bots.poll(Instant::now());
        }
        assert!(bots.client.is_some());
        bots.poll(connected + super::HELLO_WITHIN / 2);
        assert!(bots.client.is_some(), "not yet");

        bots.poll(connected + super::HELLO_WITHIN + Duration::from_secs(1));
        assert!(bots.client.is_none(), "so another bot can connect");
        let mut reader = BufReader::new(silent);
        assert_eq!(reader.read_line(&mut String::new())?, 0, "closed");
        Ok(())
    }

    /// The words a bot is told, read from the bridge, and whether it then closed the link.
    fn told_and_closed(reader: &mut BufReader<TcpStream>) -> Result<(String, bool), String> {
        let told = next(reader)?;
        let words = told
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert_eq!(told.get("closing"), Some(&Value::Bool(true)), "{words}");
        let mut rest = String::new();
        let closed = reader.read_line(&mut rest).is_ok_and(|read| read == 0);
        Ok((words.to_owned(), closed))
    }

    /// A bot that sends a flood of requests has them taken a few at a time, so the session
    /// goes on with the game between them, and none is lost.
    #[test]
    fn a_flood_of_requests_is_taken_a_few_at_a_time() -> Result<(), Box<dyn std::error::Error>> {
        let mut bots = Bots::open(0)?;
        let mut bot = TcpStream::connect(bots.address()?)?;
        let says =
            (0..100).map(|id| format!("{{\"type\":\"say\",\"text\":\"hi\",\"id\":{id}}}\n\n"));
        let flood: String = std::iter::once("{\"type\":\"hello\"}\n".to_owned())
            .chain(says)
            .collect();
        bot.write_all(flood.as_bytes())?;
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut all = 0;
        while all < 101 && Instant::now() < deadline {
            let (asked, lost) = bots.poll(Instant::now());
            assert!(!lost);
            assert!(asked.len() <= super::LINES_PER_POLL, "{}", asked.len());
            all += asked.len();
        }
        assert_eq!(all, 101);
        Ok(())
    }

    /// A bot that has much it has not read waiting is backed up, and is sent no picture more
    /// until it reads.
    #[test]
    fn a_bot_that_does_not_read_is_backed_up() -> Result<(), Box<dyn std::error::Error>> {
        let mut bots = Bots::open(0)?;
        let mut bot = TcpStream::connect(bots.address()?)?;
        writeln!(bot, r#"{{"type":"hello"}}"#)?;
        poll_until(&mut bots, |asked, _| !asked.is_empty());
        assert!(!bots.is_backed_up());
        let news = Value::object([("type", "chat".into()), ("text", "x".repeat(1000).into())]);
        // Not yet written: what waits in the outbox, as for a bot whose connection is full.
        for _ in 0..=super::OUTBOX_FOR_A_PICTURE / 1000 {
            bots.tell(&news);
        }
        assert!(bots.is_backed_up());
        Ok(())
    }

    /// A bot may ask to watch at any period, however long, and is sent the state at most once
    /// a day, rather than the bridge stopping at a time past the clock's end.
    #[test]
    fn a_watch_of_any_period_is_kept_to_a_day() -> Result<(), Box<dyn std::error::Error>> {
        let mut bots = Bots::open(0)?;
        let mut bot = TcpStream::connect(bots.address()?)?;
        writeln!(bot, r#"{{"type":"hello"}}"#)?;
        writeln!(bot, r#"{{"type":"watch","every":1.8e19}}"#)?;
        poll_until(&mut bots, |asked, _| !asked.is_empty());
        let until = Instant::now() + Duration::from_millis(100);
        poll_until(&mut bots, |_, _| Instant::now() > until);
        let now = Instant::now();
        assert!(bots.is_watch_due(now), "the first at once");
        assert!(!bots.is_watch_due(now + Duration::from_secs(3600)));
        assert!(bots.is_watch_due(now + super::WATCH_SLOWEST));
        Ok(())
    }

    /// Requests that are never answered make room for more, but a request under way, which
    /// may be a follow that lasts the session, keeps its id for its `done`.
    #[test]
    fn a_request_under_way_is_not_forgotten_for_newer_ones() -> Result<(), std::io::Error> {
        let mut bots = Bots::open(0)?;
        let following = bots.ticket(Some(Value::Number(7.0)));
        bots.started(following, "Following.");
        for _ in 0..super::OPEN_MOST + 100 {
            bots.ticket(None);
        }
        assert_eq!(bots.open.len(), super::OPEN_MOST);
        let kept = bots.open.iter().find(|open| open.ticket == following);
        assert_eq!(
            kept.and_then(|open| open.id.clone()),
            Some(Value::Number(7.0))
        );
        Ok(())
    }

    /// While a session has bots turned off, a bot playing is told why and let go, which lets
    /// go what it held; a bot that says hello is told why and closed; and once bots are
    /// allowed again, one is welcome.
    #[test]
    fn while_bots_are_turned_off_none_plays_and_each_is_told_why()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut bots = Bots::open(0)?;
        let connect = |bots: &Bots| -> std::io::Result<(TcpStream, BufReader<TcpStream>)> {
            let bot = TcpStream::connect(bots.address()?)?;
            bot.set_read_timeout(Some(Duration::from_secs(5)))?;
            let reader = BufReader::new(bot.try_clone()?);
            Ok((bot, reader))
        };
        let (mut playing, mut reader) = connect(&bots)?;
        writeln!(playing, r#"{{"type":"hello"}}"#)?;
        poll_until(&mut bots, |asked, _| !asked.is_empty());
        assert!(bots.has_bot());

        bots.turn_off(Some(super::BOTS_TURNED_OFF));
        let (_, let_go) = bots.poll(Instant::now());
        assert!(let_go, "what it held is to be let go");
        assert!(!bots.has_bot());
        let (words, closed) = told_and_closed(&mut reader)?;
        assert!(words.contains("Bots are turned off"), "{words}");
        assert!(closed);

        let (mut refused, mut reader) = connect(&bots)?;
        writeln!(refused, r#"{{"type":"hello","id":5}}"#)?;
        let until = Instant::now() + Duration::from_millis(300);
        let (asked, _) = poll_until(&mut bots, |_, _| Instant::now() > until);
        assert_eq!(asked, [], "the session is asked nothing");
        let (words, closed) = told_and_closed(&mut reader)?;
        assert!(words.contains("Bots are turned off"), "{words}");
        assert!(closed);

        bots.turn_off(None);
        assert!(bots.is_on());
        let (mut welcome, _reader) = connect(&bots)?;
        writeln!(welcome, r#"{{"type":"hello"}}"#)?;
        let (asked, _) = poll_until(&mut bots, |asked, _| !asked.is_empty());
        let requests: Vec<&Request> = asked.iter().map(|one| &one.request).collect();
        assert_eq!(requests, [&Request::Hello]);
        Ok(())
    }
}
