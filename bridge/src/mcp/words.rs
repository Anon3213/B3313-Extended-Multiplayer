//! What the bridge tells a bot, in words for a model to read: each answer of the bot API
//! (`crate::bots`) as a few lines of text, with numbers rounded and nothing a model need work
//! out left to it. A model reads these as a person would, so they say things the way the
//! guide does: "level 9 area 1", "40° to his left".

use crate::json::Value;
use std::fmt::Write as _;

/// The most of a list that is written out; the rest is counted, with how to see it.
const LISTED_MOST: usize = 30;

fn number(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(Value::as_f64)
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("?")
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).unwrap_or_default()
}

/// A whole number of the bridge's, as written: no decimals, and `?` for one that is missing.
fn whole(value: Option<f64>) -> String {
    value.map_or_else(|| "?".to_owned(), |value| format!("{value:.0}"))
}

/// A level and an area, as the guide writes them.
fn place(value: &Value) -> String {
    format!(
        "level {} area {}",
        whole(number(value, "level")),
        whole(number(value, "area"))
    )
}

/// A position, to the nearest unit.
fn point(value: Option<&Value>) -> String {
    let along: Vec<String> = value
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .map(|along| whole(along.as_f64()))
        .collect();
    if along.is_empty() {
        "nowhere in this area".to_owned()
    } else {
        format!("[{}]", along.join(", "))
    }
}

/// Where something lies from Mario, from the `distance`, `left` and `above` the bridge gives
/// it; nothing for what it gives none.
fn lying(value: &Value) -> String {
    let Some(distance) = number(value, "distance") else {
        return String::new();
    };
    let side = match number(value, "left") {
        Some(left) if left.abs() < 10.0 => ", ahead".to_owned(),
        Some(left) if left.abs() > 170.0 => ", behind him".to_owned(),
        Some(left) if left > 0.0 => format!(", {left:.0}° to his left"),
        Some(left) => format!(", {:.0}° to his right", -left),
        None => String::new(),
    };
    let height = match number(value, "above") {
        Some(above) if above >= 100.0 => format!(", {above:.0} above him"),
        Some(above) if above <= -100.0 => format!(", {:.0} below him", -above),
        _ => String::new(),
    };
    format!(", {distance:.0} away{side}{height}")
}

/// One line that says where Mario is and how he is: what every answer ends with, so that a
/// model always has the game's own word for it and never its own guess.
pub(super) fn status(state: &Value) -> String {
    let empty = Value::Null;
    let mario = state.get("mario").unwrap_or(&empty);
    let mut line = format!(
        "Now: {}, Mario at {} facing {}°, {}, health {} of {}.",
        place(state),
        point(mario.get("pos")),
        whole(number(mario, "yaw")),
        text(mario, "group"),
        whole(number(mario, "health")),
        whole(number(mario, "health_most")),
    );
    if let Some(why) = state.get("not_playing").and_then(Value::as_str) {
        let _ = write!(line, " The game is not playing: {why}.");
    }
    if let Some(doing) = state.get("doing").and_then(Value::as_str) {
        let _ = write!(line, " Mario is {doing}.");
    }
    line
}

/// The state in full: who the bot is, where Mario is and how, the floor under him, and the
/// other players.
pub(super) fn state(state: &Value, welcome: Option<&Value>) -> String {
    let empty = Value::Null;
    let mario = state.get("mario").unwrap_or(&empty);
    let mut words = String::new();
    if let Some(welcome) = welcome {
        let _ = writeln!(
            words,
            "You play {} (player {}) in {}.",
            text(welcome, "name"),
            whole(number(welcome, "player")),
            text(welcome, "game"),
        );
    }
    let _ = writeln!(words, "{}", status(state));
    let _ = writeln!(
        words,
        "Mario: {} coins, {} stars, {} lives; speed {}; action {} ({}).",
        whole(number(mario, "coins")),
        whole(number(mario, "stars")),
        whole(number(mario, "lives")),
        whole(number(mario, "speed")),
        text(mario, "action"),
        text(mario, "group"),
    );
    if let Some(floor) = mario.get("floor").filter(|floor| **floor != Value::Null) {
        let _ = writeln!(
            words,
            "Floor under him: {}, at height {}.",
            text(floor, "kind"),
            whole(number(floor, "height")),
        );
    }
    let players = list(state, "players");
    if players.is_empty() {
        let _ = writeln!(words, "No other player is in a level.");
    } else {
        // Each by name, or by number if the model is not told their name.
        let _ = writeln!(words, "The other players:");
    }
    for player in players {
        let whereabouts = if number(player, "distance").is_some() {
            format!("here at {}{}", point(player.get("pos")), lying(player))
        } else {
            format!("in {}", place(player))
        };
        let _ = writeln!(words, "  {}: {whereabouts}.", text(player, "name"));
    }
    words
}

/// One exit, as a line: its node, what it is, where it leads and where it is.
fn exit(exit: &Value) -> String {
    let empty = Value::Null;
    let to = exit.get("to").unwrap_or(&empty);
    // What it is is known only for the area Mario is in.
    let kind = exit
        .get("kind")
        .and_then(Value::as_str)
        .map_or_else(String::new, |kind| format!(" ({kind})"));
    let whereabouts = match exit.get("pos") {
        Some(Value::Null) | None => String::new(),
        position => format!(", at {}{}", point(position), lying(exit)),
    };
    format!(
        "  {}{kind} -> {}{whereabouts}",
        whole(number(exit, "node")),
        place(to),
    )
}

/// The exits of the area Mario is in, from the level's map.
pub(super) fn exits_here(map: &Value) -> String {
    let here = number(map, "area");
    let area = list(map, "areas")
        .iter()
        .find(|area| number(area, "area") == here);
    let Some(area) = area else {
        return "The game has no area to tell the exits of now.\n".to_owned();
    };
    let mut words = String::new();
    let exits = list(area, "exits");
    if exits.is_empty() {
        let _ = writeln!(words, "This area has no exits by warp nodes.");
    } else {
        let _ = writeln!(
            words,
            "Exits of this area, by node (take_exit takes one; an arrival is where Mario comes \
             out and no way to leave; unused is a node nothing here leaves by):"
        );
    }
    for one in exits {
        let _ = writeln!(words, "{}", exit(one));
    }
    instant_warps(&mut words, area);
    words
}

fn instant_warps(words: &mut String, area: &Value) {
    for warp in list(area, "instant") {
        let whereabouts = match warp.get("pos") {
            Some(Value::Null) | None => String::new(),
            position => format!(", around {}", point(position)),
        };
        let _ = writeln!(
            words,
            "  A floor here takes Mario to area {} as he steps on it{whereabouts}.",
            whole(number(warp, "to_area")),
        );
    }
}

/// Every area of the level and its exits.
pub(super) fn level(map: &Value) -> String {
    let here = number(map, "area");
    let mut words = format!(
        "Level {} has these areas; Mario is in area {}. What an exit is, and where, is known \
         for the area he is in.\n",
        whole(number(map, "level")),
        whole(here),
    );
    for area in list(map, "areas") {
        let mark = if number(area, "area") == here {
            " (Mario is here)"
        } else {
            ""
        };
        let _ = writeln!(words, "Area {}{mark}:", whole(number(area, "area")));
        let exits = list(area, "exits");
        if exits.is_empty() {
            let _ = writeln!(words, "  no exits by warp nodes");
        }
        for one in exits {
            let _ = writeln!(words, "{}", exit(one));
        }
        instant_warps(&mut words, area);
    }
    words
}

/// The objects of Mario's area, as the bridge listed them.
pub(super) fn objects(objects: &Value) -> String {
    let mut words = String::new();
    let counts: Vec<String> = match objects.get("counts") {
        Some(Value::Object(counts)) => counts
            .iter()
            .map(|(kind, count)| format!("{} {kind}", whole(count.as_f64())))
            .collect(),
        _ => Vec::new(),
    };
    let _ = writeln!(
        words,
        "In {}: {}.",
        place(objects),
        if counts.is_empty() {
            "no objects".to_owned()
        } else {
            counts.join(", ")
        }
    );
    let listed = list(objects, "objects");
    for object in listed.iter().take(LISTED_MOST) {
        let leads = object.get("exit").map_or_else(String::new, |exit| {
            format!(", exit {} to {}", whole(number(exit, "node")), place(exit))
        });
        let _ = writeln!(
            words,
            "  {} {} at {}{}{leads} (behavior {})",
            text(object, "kind"),
            whole(number(object, "id")),
            point(object.get("pos")),
            lying(object),
            text(object, "behavior"),
        );
    }
    let more = number(objects, "more").unwrap_or_default();
    let unlisted = listed.len().saturating_sub(LISTED_MOST);
    if more > 0.0 || unlisted > 0 {
        let _ = writeln!(
            words,
            "More match than are listed: narrow it with kinds or within, or raise limit."
        );
    }
    words
}

/// A piece of news from the bridge as a line for the model, if it is news for it: a line of
/// the chat, a player who came to another area, or the end of something Mario was sent to do
/// that no call is waiting for.
pub(super) fn news(message: &Value) -> Option<String> {
    let empty = Value::Null;
    match message.get("type").and_then(Value::as_str)? {
        "chat" => Some(match message.get("from").and_then(Value::as_str) {
            Some(from) => format!("{from} said: {}", text(message, "text")),
            None => format!("The server said: {}", text(message, "text")),
        }),
        "moved" => {
            let (from, to) = (
                message.get("from").unwrap_or(&empty),
                message.get("to").unwrap_or(&empty),
            );
            let who = if message.get("you") == Some(&Value::Bool(true)) {
                "Mario (you)".to_owned()
            } else {
                text(message, "name").to_owned()
            };
            Some(format!(
                "{who} went from {} at {} to {} at {}.",
                place(from),
                point(from.get("pos")),
                place(to),
                point(to.get("pos")),
            ))
        }
        "done" => Some(format!(
            "What Mario was sent to do ended: {}",
            text(message, "words")
        )),
        _ => None,
    }
}

/// What a move did, from where Mario was before it and after: how far he went, or that he
/// did not move at all, which a model must be told rather than left to assume.
pub(super) fn moved(before: Option<&Value>, after: &Value) -> String {
    let position = |state: &Value| -> Option<Vec<f64>> {
        let along = state.get("mario")?.get("pos")?.as_array()?;
        Some(along.iter().filter_map(Value::as_f64).collect())
    };
    let places = before.map(|before| (number(before, "level"), number(before, "area")));
    if places.is_some_and(|before| before != (number(after, "level"), number(after, "area"))) {
        return "Mario is in another area than before.".to_owned();
    }
    let (Some(from), Some(to)) = (before.and_then(position), position(after)) else {
        return String::new();
    };
    let apart: f64 = from
        .iter()
        .zip(&to)
        .map(|(one, other)| (one - other).powi(2))
        .sum::<f64>()
        .sqrt();
    if apart < 10.0 {
        "Mario did not move: something is in the way, or the game is not taking the controller \
         (not_playing says why)."
            .to_owned()
    } else {
        format!("Mario moved {apart:.0} units.")
    }
}

#[cfg(test)]
mod tests {
    use super::{exits_here, level, moved, news, objects, state, status};
    use crate::json;

    const STATE: &str = r#"{"type":"state","playing":true,"not_playing":null,"level":6,"area":1,
        "mario":{"pos":[-1023.4,-31,1850.6],"vel":[0,0,0],"speed":0,"yaw":90,
        "action":"0x0c400201","group":"stationary","in_air":false,"swimming":false,
        "floor":{"kind":"lava","height":-31,"surface":1},"health":6,"health_most":8,
        "coins":3,"stars":12,"lives":4},"camera_yaw":-180,
        "players":[{"name":"Luigi","player":2,"level":6,"area":1,"pos":[0,0,0],
        "distance":727,"heading":30,"left":-60,"above":-250},
        {"name":"Wario","player":3,"level":9,"area":2,"pos":[5,5,5],"distance":null}],
        "doing":"following Luigi","pad_frames_left":0,"frame":900}"#;

    #[test]
    fn the_state_reads_as_a_person_would_say_it() -> Result<(), String> {
        let told = json::parse(STATE)?;
        let welcome = json::parse(r#"{"name":"Bot 1","player":3,"game":"B3313 1.0.2"}"#)?;
        let words = state(&told, Some(&welcome));
        let lines: Vec<&str> = words.lines().collect();
        assert_eq!(
            lines,
            [
                "You play Bot 1 (player 3) in B3313 1.0.2.",
                "Now: level 6 area 1, Mario at [-1023, -31, 1851] facing 90°, stationary, \
                 health 6 of 8. Mario is following Luigi.",
                "Mario: 3 coins, 12 stars, 4 lives; speed 0; action 0x0c400201 (stationary).",
                "Floor under him: lava, at height -31.",
                "The other players:",
                "  Luigi: here at [0, 0, 0], 727 away, 60° to his right, 250 below him.",
                "  Wario: in level 9 area 2.",
            ]
        );
        Ok(())
    }

    #[test]
    fn a_game_not_playing_says_so_in_the_status() -> Result<(), String> {
        let waiting = STATE
            .replace(r#""not_playing":null"#, r#""not_playing":"paused""#)
            .replace(r#""doing":"following Luigi""#, r#""doing":null"#);
        let line = status(&json::parse(&waiting)?);
        assert!(line.ends_with("health 6 of 8. The game is not playing: paused."));
        Ok(())
    }

    const MAP: &str = r#"{"type":"map","level":6,"area":1,"areas":[
        {"area":1,"exits":[
          {"node":17,"to":{"level":6,"area":2,"node":3},"kind":"door","pos":[100,0,0],
           "arrives":true,"distance":100,"heading":90,"left":0,"above":0},
          {"node":25,"to":{"level":9,"area":1,"node":10},"kind":"warp","pos":[0,300,1000],
           "arrives":false,"distance":1000,"heading":0,"left":175,"above":300},
          {"node":241,"to":{"level":16,"area":1,"node":10},"kind":"after death","pos":null,
           "arrives":false}],
         "instant":[]},
        {"area":2,"exits":[{"node":3,"to":{"level":6,"area":1,"node":17},"kind":null,
          "pos":null,"arrives":true}],
         "instant":[{"to_area":1,"shift":[0,-200,0],"pos":null}]}]}"#;

    #[test]
    fn the_exits_of_marios_area_say_where_each_leads_and_lies() -> Result<(), String> {
        let told = json::parse(MAP)?;
        let words = exits_here(&told);
        let lines: Vec<&str> = words.lines().skip(1).collect();
        assert_eq!(
            lines,
            [
                "  17 (door) -> level 6 area 2, at [100, 0, 0], 100 away, ahead",
                "  25 (warp) -> level 9 area 1, at [0, 300, 1000], 1000 away, behind him, \
                 300 above him",
                "  241 (after death) -> level 16 area 1",
            ]
        );
        // The whole level: the other area's exit is listed, with what is known of it.
        let whole = level(&told);
        assert!(whole.contains("Area 1 (Mario is here):"));
        assert!(whole.contains("Area 2:\n  3 -> level 6 area 1\n"));
        assert!(whole.contains("A floor here takes Mario to area 1 as he steps on it."));
        Ok(())
    }

    #[test]
    fn objects_are_counted_and_listed_with_where_they_lead() -> Result<(), String> {
        let told = json::parse(
            r#"{"type":"objects","level":6,"area":1,"counts":{"door":1,"coin":70},
            "objects":[{"id":4,"kind":"door","behavior":"0x13000afc","pos":[100,0,0],
            "distance":100,"heading":90,"left":40,"above":0,
            "exit":{"node":17,"level":6,"area":2}}],"more":3}"#,
        )?;
        let words = objects(&told);
        let lines: Vec<&str> = words.lines().collect();
        assert_eq!(
            lines,
            [
                "In level 6 area 1: 1 door, 70 coin.",
                "  door 4 at [100, 0, 0], 100 away, 40° to his left, exit 17 to level 6 area 2 \
                 (behavior 0x13000afc)",
                "More match than are listed: narrow it with kinds or within, or raise limit.",
            ]
        );
        Ok(())
    }

    #[test]
    fn news_is_told_in_a_line_and_what_is_no_news_is_not() -> Result<(), String> {
        let line = |message: &str| json::parse(message).map(|message| news(&message));
        assert_eq!(
            line(r#"{"type":"chat","from":"Luigi","text":"over here"}"#)?.as_deref(),
            Some("Luigi said: over here")
        );
        assert_eq!(
            line(r#"{"type":"chat","from":null,"text":"Restarting"}"#)?.as_deref(),
            Some("The server said: Restarting")
        );
        let went = r#"{"type":"moved","name":"Luigi","you":false,
            "from":{"level":6,"area":1,"pos":[512,0,-1980]},
            "to":{"level":9,"area":1,"pos":[-6558,0,6464]}}"#;
        assert_eq!(
            line(went)?.as_deref(),
            Some(
                "Luigi went from level 6 area 1 at [512, 0, -1980] to level 9 area 1 at \
                 [-6558, 0, 6464]."
            )
        );
        assert_eq!(line(r#"{"type":"state","playing":true}"#)?, None);
        Ok(())
    }

    #[test]
    fn a_move_says_how_far_mario_went_or_that_he_did_not() -> Result<(), String> {
        let before = json::parse(STATE)?;
        let at = |position: &str, area: &str| {
            let state = STATE.replace("[-1023.4,-31,1850.6]", position).replace(
                r#""level":6,"area":1,"#,
                &format!(r#""level":6,"area":{area},"#),
            );
            json::parse(&state)
        };
        assert!(moved(Some(&before), &before).starts_with("Mario did not move"));
        assert_eq!(
            moved(Some(&before), &at("[-723.4,-31,2250.6]", "1")?),
            "Mario moved 500 units."
        );
        assert_eq!(
            moved(Some(&before), &at("[0,0,0]", "2")?),
            "Mario is in another area than before."
        );
        assert_eq!(moved(None, &before), "");
        Ok(())
    }
}
