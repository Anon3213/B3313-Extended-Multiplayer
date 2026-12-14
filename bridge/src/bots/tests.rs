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
fn a_bot_says_hello_asks_and_is_answered_under_its_id() -> Result<(), Box<dyn std::error::Error>> {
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
fn a_connection_that_does_not_begin_with_hello_is_closed() -> Result<(), Box<dyn std::error::Error>>
{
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
    let says = (0..100).map(|id| format!("{{\"type\":\"say\",\"text\":\"hi\",\"id\":{id}}}\n\n"));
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
