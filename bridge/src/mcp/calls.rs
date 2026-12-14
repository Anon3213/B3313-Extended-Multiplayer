//! Carrying out a tool a model called: the bridge is asked what the tool needs, waited on
//! until Mario has settled, and its answers put in words (`words`). A model takes turns, and
//! cannot hold a socket open for an answer that comes later, so a tool that sends Mario
//! somewhere waits here for the bridge's `done`, and every result ends with where Mario is
//! now and what was said or happened since the model's last call.

use super::game::{Game, Stopped, with_names_put};
use super::words;
use crate::json::Value;
use std::fmt::Write as _;
use std::time::Duration;

/// How long the bridge has to answer a request. It answers on its next turn while the game
/// runs, and holds requests while the game is reset.
const ANSWER_WITHIN: Duration = Duration::from_secs(10);
/// How long a tool waits for Mario to get where he was sent: under the two minutes after
/// which a client may take a call for a background task, and over the bridge's own limits on
/// a warp and a walk that gets no nearer.
const ARRIVE_WITHIN: Duration = Duration::from_secs(60);
/// The objects listed unless the model asks for another number, and the seconds waited for
/// news.
const OBJECTS_USUAL: u8 = 25;
const WAIT_USUAL: f64 = 30.0;
pub(super) const WAIT_MOST: f64 = 60.0;
/// The most pieces of news told at the end of one result.
const NEWS_TOLD_MOST: usize = 20;
/// How many times the game's own size a screenshot is unless the model asks, and the most a
/// picture may be in base64 before a smaller one is asked for.
const PICTURE_SCALE_USUAL: f64 = 2.0;
const PICTURE_MOST: usize = 64 * 1024;

/// A file a picture may be asked for as: a PNG with so many bits of each color, or a JPEG of
/// a quality.
#[derive(Clone, Copy)]
enum Shot {
    Png(u8),
    Jpeg(u8),
}

/// The pictures asked for in turn until one is small enough, each at the size the model asked
/// for or at the game's own (`true`). First every pixel as it was, which a plain picture is
/// small enough for; then a JPEG, which keeps all of a busy picture's colors in a far smaller
/// file, lower in quality before smaller; and last PNGs of fewer colors, which only a bridge
/// from before JPEG, which answers every picture as a PNG, is asked for.
const PICTURE_TRIES: [(bool, Shot); 8] = [
    (false, Shot::Png(5)),
    (false, Shot::Jpeg(85)),
    (false, Shot::Jpeg(70)),
    (false, Shot::Jpeg(55)),
    (true, Shot::Jpeg(85)),
    (false, Shot::Png(4)),
    (false, Shot::Png(3)),
    (true, Shot::Png(3)),
];

/// A picture for the model: its file in base64, and what kind of file it is.
struct Image {
    data: String,
    mime_type: &'static str,
}

/// What a tool call came to.
pub(super) enum Called {
    /// The tool's result: what it holds, and whether the tool failed.
    Result(Vec<Value>, bool),
    /// The client withdrew the call: nothing is answered.
    Cancelled,
    /// There is no such tool.
    Unknown,
}

/// Why a tool has no result of its own.
enum Failed {
    /// For this reason, which the model is told.
    Because(String),
    Cancelled,
}

impl From<Stopped> for Failed {
    fn from(stopped: Stopped) -> Self {
        match stopped {
            Stopped::Cancelled => Self::Cancelled,
            Stopped::Lost(why) => Self::Because(why),
            Stopped::TimedOut => Self::Because(format!(
                "The game's bridge did not answer in {} seconds: the game may be paused in \
                 the emulator, or reset. Call again once it runs.",
                ANSWER_WITHIN.as_secs()
            )),
        }
    }
}

/// What a tool found or did, before the news is added: its words, a picture if it took one,
/// and whether what it was asked to do failed.
#[derive(Default)]
struct Told {
    words: String,
    picture: Option<Image>,
    failed: bool,
}

type Cancel<'a> = &'a mut dyn FnMut() -> bool;

fn text_content(words: &str) -> Value {
    Value::object([("type", "text".into()), ("text", words.into())])
}

/// Asks the bridge for `kind` with the model's `arguments`, which have the bridge's own names
/// and are checked by it: its refusal, written for a bot, is the tool's.
fn ask(
    game: &mut Game,
    kind: &str,
    arguments: &Value,
    cancelled: Cancel<'_>,
) -> Result<(u32, Value), Failed> {
    let mut request = Value::object([("type", kind.into())]);
    if let Value::Object(members) = arguments {
        for (key, value) in members {
            if key != "type" && key != "id" {
                request.insert(key, value.clone());
            }
        }
    }
    let (id, answer) = game.ask(request, ANSWER_WITHIN, cancelled)?;
    if answer.get("type").and_then(Value::as_str) == Some("error") {
        let why = answer.get("error").and_then(Value::as_str);
        // A refusal may name players, as one that cannot tell whom a name means.
        return Err(Failed::Because(
            game.unnamed(why.unwrap_or("The bridge refused, without a reason.")),
        ));
    }
    Ok((id, answer))
}

/// The game's state, as the model is told it: with the players it does not hear by number.
fn look(game: &mut Game, cancelled: Cancel<'_>) -> Result<Value, Failed> {
    let state = ask(game, "look", &Value::Null, cancelled)?.1;
    Ok(game.told_state(&state))
}

/// Carries out a tool that takes a player. One the model knows by number, as it does those
/// it does not hear, is asked of the bridge by name, and what the bridge says of them has
/// the number again.
fn with_player(
    game: &mut Game,
    arguments: &Value,
    cancelled: Cancel<'_>,
    tool: impl FnOnce(&mut Game, &Value, Cancel<'_>) -> Result<Told, Failed>,
) -> Result<Told, Failed> {
    // Who is here now, and by which numbers.
    look(game, cancelled)?;
    let asked = arguments.get("player").unwrap_or(&Value::Null);
    let Some((name, told_as)) = game.player_asked(asked) else {
        return tool(game, arguments, cancelled);
    };
    let Value::Object(members) = arguments else {
        return tool(game, arguments, cancelled);
    };
    let named = members.iter().map(|(key, value)| match key.as_str() {
        "player" => (key.clone(), name.as_str().into()),
        _ => (key.clone(), value.clone()),
    });
    let again = [(name.as_str(), told_as.as_str())];
    match tool(game, &Value::Object(named.collect()), cancelled) {
        Ok(told) => Ok(Told {
            words: with_names_put(&told.words, &again),
            ..told
        }),
        Err(Failed::Because(why)) => Err(Failed::Because(with_names_put(&why, &again))),
        Err(Failed::Cancelled) => Err(Failed::Cancelled),
    }
}

/// Sends Mario somewhere with `kind` and waits until he is there: what the bridge said of how
/// it went, and whether it failed. One still under way when the wait is over is left to go
/// on, and the model told how to see to it.
fn travel(
    game: &mut Game,
    kind: &str,
    arguments: &Value,
    cancelled: Cancel<'_>,
) -> Result<(String, bool), Failed> {
    let (id, started) = match ask(game, kind, arguments, cancelled) {
        // Withdrawn before the bridge said it had the order, which it may have all the same.
        Err(Failed::Cancelled) => return Err(stop_for_nobody(game)),
        asked => asked?,
    };
    match game.done(id, ARRIVE_WITHIN, cancelled) {
        Ok(done) => {
            let words = done.get("words").and_then(Value::as_str).unwrap_or("Done.");
            let arrived = done.get("ok") == Some(&Value::Bool(true));
            Ok((game.unnamed(words), !arrived))
        }
        Err(Stopped::TimedOut) => Ok((
            format!(
                "Still under way after {} seconds ({}) Call look to see how it goes, or stop \
                 to end it.",
                ARRIVE_WITHIN.as_secs(),
                game.unnamed(started.get("doing").and_then(Value::as_str).unwrap_or(".")),
            ),
            false,
        )),
        Err(Stopped::Cancelled) => Err(stop_for_nobody(game)),
        Err(lost) => Err(lost.into()),
    }
}

/// Stops Mario for a call its client withdrew: whoever sent him no longer waits for him, so he
/// is not left on his way. The call's failure, to return.
fn stop_for_nobody(game: &mut Game) -> Failed {
    let stop = Value::object([("type", "stop".into())]);
    let _ = game.ask(stop, Duration::from_secs(1), &mut || false);
    Failed::Cancelled
}

/// The exits of the area Mario is in now, for a tool that brought him somewhere new: what a
/// model asks next.
fn exits(game: &mut Game, cancelled: Cancel<'_>) -> Result<String, Failed> {
    let map = ask(game, "map", &Value::Null, cancelled)?.1;
    Ok(words::exits_here(&map))
}

/// A tool that sends Mario to another place: how it went, where he is now, and that place's
/// exits.
fn arrive(
    game: &mut Game,
    kind: &str,
    arguments: &Value,
    cancelled: Cancel<'_>,
) -> Result<Told, Failed> {
    let (went, failed) = travel(game, kind, arguments, cancelled)?;
    let state = look(game, cancelled)?;
    let mut told = format!("{went}\n{}\n", words::status(&state));
    if !failed {
        told.push_str(&exits(game, cancelled)?);
    }
    Ok(Told {
        words: told,
        failed,
        ..Told::default()
    })
}

/// A tool that moves Mario within his area by the controller: how it went, how far he moved,
/// and where he is now.
fn steer(
    game: &mut Game,
    kind: &str,
    arguments: &Value,
    cancelled: Cancel<'_>,
) -> Result<Told, Failed> {
    let before = look(game, cancelled)?;
    let (went, failed) = travel(game, kind, arguments, cancelled)?;
    let after = look(game, cancelled)?;
    Ok(Told {
        words: format!(
            "{went} {}\n{}\n",
            words::moved(Some(&before), &after),
            words::status(&after)
        ),
        failed,
        ..Told::default()
    })
}

/// A tool the bridge carries out at once: `done` in words, and where Mario is now.
fn act(
    game: &mut Game,
    kind: &str,
    arguments: &Value,
    done: &str,
    cancelled: Cancel<'_>,
) -> Result<Told, Failed> {
    let answer = ask(game, kind, arguments, cancelled)?.1;
    let doing = answer.get("doing").and_then(Value::as_str);
    let doing = doing.map_or_else(|| done.to_owned(), |doing| game.unnamed(doing));
    let state = look(game, cancelled)?;
    Ok(Told {
        words: format!("{doing}\n{}\n", words::status(&state)),
        ..Told::default()
    })
}

fn wait_for_events(
    game: &mut Game,
    arguments: &Value,
    cancelled: Cancel<'_>,
) -> Result<Told, Failed> {
    let asked = arguments.get("seconds").and_then(Value::as_f64);
    let seconds = asked.unwrap_or(WAIT_USUAL).clamp(1.0, WAIT_MOST);
    let happened = game.wait_for_news(Duration::from_secs_f64(seconds), cancelled)?;
    let state = look(game, cancelled)?;
    let said = if happened {
        String::new()
    } else {
        format!("Nothing was said and nobody changed area in {seconds:.0} seconds.\n")
    };
    Ok(Told {
        words: format!("{said}{}\n", words::status(&state)),
        ..Told::default()
    })
}

/// The game's picture, small enough for a client to take. A client may count a picture
/// against the size it allows a result by its bytes, and a busy picture is several times
/// the size of a plain one, so one over `PICTURE_MOST` is asked for again as the next of
/// `PICTURE_TRIES`.
fn screenshot(game: &mut Game, arguments: &Value, cancelled: Cancel<'_>) -> Result<Told, Failed> {
    let asked = arguments.get("scale").and_then(Value::as_f64);
    let scale = asked.unwrap_or(PICTURE_SCALE_USUAL);
    // Looked at first: it makes the link if there is none, and with it who the game's own
    // player is, whose lines the picture may have. Unknown, it has nobody's.
    let state = look(game, cancelled)?;
    let mut picture = None;
    let mut takes_jpeg = true;
    for (own_size, shot) in PICTURE_TRIES {
        let (format, setting) = match shot {
            Shot::Png(bits) => ("png", ("bits", bits)),
            Shot::Jpeg(_) if !takes_jpeg => continue,
            Shot::Jpeg(quality) => ("jpeg", ("quality", quality)),
        };
        // The chat and the players' names are in the picture as the game draws them: a
        // model is not to read there what it is not told.
        let request = Value::object([
            ("scale", if own_size { 1.0 } else { scale }.into()),
            ("format", format.into()),
            (setting.0, setting.1.into()),
            ("chat", game.chat_seen()),
            ("names", game.chat_seen()),
        ]);
        let taken = ask(game, "picture", &request, cancelled)?.1;
        // The file is what the bridge says it made, which one from before JPEG makes a PNG
        // whatever it is asked.
        let made = taken.get("format").and_then(Value::as_str);
        let mime_type = if made == Some("jpeg") {
            "image/jpeg"
        } else {
            "image/png"
        };
        if matches!(shot, Shot::Jpeg(_)) {
            takes_jpeg = made == Some("jpeg");
        }
        let data = taken.get("data").and_then(Value::as_str);
        let is_small = data.is_some_and(|data| data.len() <= PICTURE_MOST);
        picture = data.map(|data| Image {
            data: data.to_owned(),
            mime_type,
        });
        if is_small {
            break;
        }
    }
    Ok(Told {
        words: format!("The game's picture. {}\n", words::status(&state)),
        picture,
        failed: false,
    })
}

/// Carries out the tool `name`; None if there is none of that name.
fn run(
    game: &mut Game,
    name: &str,
    arguments: &Value,
    cancelled: Cancel<'_>,
) -> Option<Result<Told, Failed>> {
    let words_only = |words: String| Told {
        words,
        ..Told::default()
    };
    Some(match name {
        "look" => look(game, cancelled).and_then(|state| {
            let mut told = words::state(&state, game.welcome.as_ref());
            told.push_str(&exits(game, cancelled)?);
            Ok(words_only(told))
        }),
        "level_map" => ask(game, "map", arguments, cancelled).and_then(|(_, map)| {
            let state = look(game, cancelled)?;
            Ok(words_only(format!(
                "{}{}\n",
                words::level(&map),
                words::status(&state)
            )))
        }),
        "objects" => {
            let mut asked = arguments.clone();
            if asked.get("limit").is_none() && matches!(asked, Value::Object(_)) {
                asked.insert("limit", OBJECTS_USUAL.into());
            }
            ask(game, "objects", &asked, cancelled).and_then(|(_, objects)| {
                let state = look(game, cancelled)?;
                Ok(words_only(format!(
                    "{}{}\n",
                    words::objects(&objects),
                    words::status(&state)
                )))
            })
        }
        "screenshot" => screenshot(game, arguments, cancelled),
        "take_exit" => arrive(game, "exit", arguments, cancelled),
        "warp" => arrive(game, "warp", arguments, cancelled),
        "go_to_player" => with_player(game, arguments, cancelled, |game, arguments, cancelled| {
            arrive(game, "goto", arguments, cancelled)
        }),
        "walk_to" => steer(game, "go", arguments, cancelled),
        "press" => steer(game, "press", arguments, cancelled),
        "teleport" => act(
            game,
            "teleport",
            arguments,
            "Mario is put there.",
            cancelled,
        ),
        "follow_player" => with_player(game, arguments, cancelled, |game, arguments, cancelled| {
            act(game, "follow", arguments, "Following.", cancelled)
        }),
        "stop" => act(game, "stop", arguments, "Stopped.", cancelled),
        "heal" => act(
            game,
            "heal",
            arguments,
            "Mario's health is full.",
            cancelled,
        ),
        "say" => {
            let line = arguments.get("text").and_then(Value::as_str);
            game.saying(line.unwrap_or_default());
            ask(game, "say", arguments, cancelled).map(|_| words_only("Said.\n".to_owned()))
        }
        "wait_for_events" => wait_for_events(game, arguments, cancelled),
        _ => return None,
    })
}

/// What was said and what happened since the model was last told, as the end of a result.
fn news(game: &mut Game) -> String {
    let news = game.take_news();
    // That others spoke is told, and not what they said: it is kept from the model so that
    // nobody but those its player chose can ask anything of it.
    let unheard = match game.take_unheard() {
        0 => String::new(),
        lines => {
            format!("({lines} chat lines from players you are not set to hear were left out.)\n")
        }
    };
    if news.is_empty() {
        return unheard;
    }
    let mut told = format!("{unheard}Since your last call:\n");
    let skipped = news.len().saturating_sub(NEWS_TOLD_MOST);
    if skipped > 0 {
        let _ = writeln!(told, "  ({skipped} earlier things are left out.)");
    }
    for line in news.iter().skip(skipped) {
        let _ = writeln!(told, "  {line}");
    }
    told
}

/// Carries out the tool `name` with `arguments`, asking `cancelled` now and then whether the
/// client still wants the result.
pub(super) fn call(
    game: &mut Game,
    name: &str,
    arguments: &Value,
    cancelled: Cancel<'_>,
) -> Called {
    let told = match run(game, name, arguments, cancelled) {
        None => return Called::Unknown,
        Some(Err(Failed::Cancelled)) => return Called::Cancelled,
        Some(Err(Failed::Because(why))) => Told {
            words: format!("{why}\n"),
            picture: None,
            failed: true,
        },
        Some(Ok(told)) => told,
    };
    let mut content = Vec::new();
    if let Some(picture) = told.picture {
        content.push(Value::object([
            ("type", "image".into()),
            ("data", picture.data.into()),
            ("mimeType", picture.mime_type.into()),
        ]));
    }
    let words = format!("{}{}", told.words, news(game));
    content.push(text_content(words.trim_end()));
    Called::Result(content, told.failed)
}
