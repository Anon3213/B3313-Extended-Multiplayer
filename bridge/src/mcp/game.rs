//! The MCP server's link to a game: a bot's end of the bot API (`crate::bots`), over TCP to
//! the port a bridge opened. It connects when a tool first needs the game and again whenever
//! the link is lost, so the server can start before the session does and outlive it. What the
//! bridge sends unasked, the chat and who went where, is kept as news for the model's next
//! tool result.

use super::words;
use crate::bots::ANNOUNCEMENT;
use crate::json::{self, Value};
use b3313_protocol::Message;
use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

/// How long connecting to the port, and the bridge's welcome, may take.
const CONNECT_WITHIN: Duration = Duration::from_secs(2);
const WELCOME_WITHIN: Duration = Duration::from_secs(5);
/// How long one wait for the bridge lasts before whoever waits is asked whether to go on.
const POLL: Duration = Duration::from_millis(40);
/// The most news kept for a model that asks nothing; the oldest goes first.
const NEWS_MOST: usize = 200;
/// The most of the model's own lines remembered until the chat brings them back.
const SAID_MOST: usize = 16;

/// How a wait for the bridge ended without what was waited for.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Stopped {
    /// The time allowed ran out.
    TimedOut,
    /// Whoever asked no longer wants the answer.
    Cancelled,
    /// The link failed, for this reason, in words for the model.
    Lost(String),
}

#[derive(Debug)]
struct Link {
    stream: TcpStream,
    received: Vec<u8>,
}

/// Whose lines of the chat the model is told. Anyone in a session can type to a bot, and a
/// model that has other tools than the game's, as one in Claude Code has for files and
/// commands, can be asked by a stranger to use them. So unless its player says otherwise it
/// is told only what its own player says, and never who else said what.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hear {
    /// Only the player whose game the bot plays, by the name the bridge gave at its welcome:
    /// the bot's owner, typing in that game or in the panel.
    Owner,
    /// Only the players of these names, in any case.
    Named(Vec<String>),
    Everyone,
}

impl Hear {
    /// Reads the option as typed: `owner`, `everyone`, or names with commas between them.
    #[must_use]
    pub fn named(text: &str) -> Self {
        match text.trim().to_lowercase().as_str() {
            "owner" | "" => Self::Owner,
            "everyone" => Self::Everyone,
            names => Self::Named(
                names
                    .split(',')
                    .map(|name| name.trim().to_owned())
                    .collect(),
            ),
        }
    }

    /// Whether a line said by `from` is told, in a game whose own player is `owner`. The
    /// server's own lines, and those of a player the game has no name for, are nobody's the
    /// model was set to hear.
    fn allows(&self, from: Option<&str>, owner: Option<&str>) -> bool {
        let Some(from) = from.map(str::to_lowercase) else {
            return *self == Self::Everyone;
        };
        match self {
            Self::Everyone => true,
            Self::Owner => owner.is_some_and(|owner| owner.to_lowercase() == from),
            Self::Named(names) => names.contains(&from),
        }
    }
}

/// The link to one game's bot port.
#[derive(Debug)]
pub(super) struct Game {
    port: u16,
    link: Option<Link>,
    /// What the bridge said when the link was made: who the bot plays.
    pub welcome: Option<Value>,
    /// What happened that the model has not been told yet, in words.
    pub news: VecDeque<String>,
    next_id: u32,
    hear: Hear,
    /// How many lines of the chat were kept from the model since it was last told how many.
    unheard: u32,
    /// The lines the model said that the chat has yet to bring back, which are not news.
    said: VecDeque<String>,
    /// Every other player the bridge listed while the link is up, each by name and the number
    /// it last gave them, the latest last: one the model does not hear is told to it by number,
    /// as a name is its player's to choose and would be words from them. It only grows, as the
    /// bridge's words may name a player it no longer lists, as one who left the level.
    roster: Vec<(String, u32)>,
    /// Why the bridge said it lets this bot go, if it did: what the model is told when the
    /// link then closes.
    parting: Option<String>,
}

/// The most players the roster keeps; the earliest listed go first.
const ROSTER_MOST: usize = 256;

/// Whether a character belongs to a word, which a name is found only at the edges of.
const fn is_word(character: char) -> bool {
    character.is_ascii_alphanumeric()
}

/// `text` with each of `names` put as what is given with it, in one pass from the left: at
/// each place the longest name that is a whole word there, and what was put in is never read
/// again. So a short name is not found inside a word or another's name, and a name is not
/// found inside what was put for another.
pub(super) fn with_names_put(text: &str, names: &[(&str, &str)]) -> String {
    let mut names: Vec<&(&str, &str)> = names.iter().filter(|(name, _)| !name.is_empty()).collect();
    names.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
    let mut put = String::with_capacity(text.len());
    let mut skip_to = 0;
    let mut previous = None;
    for (at, character) in text.char_indices() {
        let ends_word = previous.is_some_and(is_word);
        previous = Some(character);
        if at < skip_to {
            continue;
        }
        let rest = text.get(at..).unwrap_or_default();
        let whole = |name: &str| {
            let after = rest
                .get(name.len()..)
                .and_then(|after| after.chars().next());
            let starts_alone = !(ends_word && name.starts_with(is_word));
            let ends_alone = !(after.is_some_and(is_word) && name.ends_with(is_word));
            rest.starts_with(name) && starts_alone && ends_alone
        };
        match names.iter().find(|(name, _)| whole(name)) {
            Some((name, instead)) => {
                put.push_str(instead);
                skip_to = at + name.len();
            }
            None => put.push(character),
        }
    }
    put
}

/// The value of an object with its member `key` made by `change` from the text it was.
fn with_text(object: &Value, key: &str, change: impl Fn(&str) -> String) -> Value {
    let Value::Object(members) = object else {
        return object.clone();
    };
    let changed = members.iter().map(|(name, value)| match value {
        Value::String(text) if name == key => (name.clone(), change(text).into()),
        _ => (name.clone(), value.clone()),
    });
    Value::Object(changed.collect())
}

impl Game {
    pub(super) const fn new(port: u16, hear: Hear) -> Self {
        Self {
            port,
            link: None,
            welcome: None,
            news: VecDeque::new(),
            next_id: 1,
            hear,
            unheard: 0,
            said: VecDeque::new(),
            roster: Vec::new(),
            parting: None,
        }
    }

    /// The name of the game's own player, as the bridge gave it at its welcome.
    fn owner(&self) -> Option<&str> {
        self.welcome.as_ref()?.get("name")?.as_str()
    }

    /// What the model is told for the player of this `name`: the name of one it hears, and
    /// of the others the number the bridge lists them by.
    fn called(&self, name: &str) -> String {
        if self.hear.allows(Some(name), self.owner()) {
            return name.to_owned();
        }
        let listed = self.roster.iter().find(|(listed, _)| listed == name);
        listed.map_or_else(
            || "another player".to_owned(),
            |(_, number)| format!("player {number}"),
        )
    }

    /// `words` of the bridge's with the name of every player the model does not hear put as
    /// their number: whatever the bridge says, as its refusals and what Mario does, may name
    /// one.
    pub(super) fn unnamed(&self, words: &str) -> String {
        let called: Vec<(&str, String)> = (self.roster.iter())
            .map(|(name, _)| (name.as_str(), self.called(name)))
            .collect();
        let names: Vec<(&str, &str)> = (called.iter())
            .map(|(name, instead)| (*name, instead.as_str()))
            .collect();
        with_names_put(words, &names)
    }

    /// The state the bridge gave, as the model is told it: it notes who is here, and has the
    /// players the model does not hear by their numbers, in the list and in what Mario does.
    pub(super) fn told_state(&mut self, state: &Value) -> Value {
        let players = state.get("players").and_then(Value::as_array);
        let players = players.unwrap_or_default();
        let listed = players.iter().filter_map(|player| {
            let number = player.get("player")?.as_f64()?;
            // A player's number is a small whole one.
            let number: u32 = format!("{number:.0}").parse().ok()?;
            Some((player.get("name")?.as_str()?.to_owned(), number))
        });
        for (name, number) in listed {
            self.roster.retain(|(kept, _)| *kept != name);
            self.roster.push((name, number));
        }
        let over = self.roster.len().saturating_sub(ROSTER_MOST);
        self.roster.drain(..over);
        let Value::Object(members) = state else {
            return state.clone();
        };
        let told = members.iter().map(|(key, value)| {
            let value = match (key.as_str(), value) {
                ("players", Value::Array(players)) => Value::Array(
                    (players.iter())
                        .map(|player| with_text(player, "name", |name| self.called(name)))
                        .collect(),
                ),
                ("doing", Value::String(doing)) => self.unnamed(doing).into(),
                _ => value.clone(),
            };
            (key.clone(), value)
        });
        Value::Object(told.collect())
    }

    /// The player the model means by `asked`, a name or the number it was told in place of
    /// one, as "player 3" or 3: the name the bridge knows them by, and what the model was
    /// told for them. None if `asked` is no number, or nobody's.
    pub(super) fn player_asked(&self, asked: &Value) -> Option<(String, String)> {
        let number: u32 = match asked {
            Value::Number(number) => format!("{number:.0}").parse().ok()?,
            Value::String(text) => {
                let text = text.trim().to_lowercase();
                text.strip_prefix("player")?.trim().parse().ok()?
            }
            _ => return None,
        };
        // The latest to have the number, which another may have had before.
        let (name, _) = self.roster.iter().rfind(|(_, listed)| *listed == number)?;
        Some((name.clone(), self.called(name)))
    }

    /// Notes a line the model is saying, so that the chat bringing it back is not told to
    /// the model as its player's. Kept as the chat will bring it back: cleaned as any line is.
    pub(super) fn saying(&mut self, line: &str) {
        let Some(line) = Message::new(line) else {
            return;
        };
        if self.said.len() >= SAID_MOST {
            self.said.pop_front();
        }
        self.said.push_back(line.as_str().to_owned());
    }

    /// Whose lines of the chat a picture for the model may have, as `picture` takes it: all
    /// of it, or the names of those it is told the lines of. A model is not to read in a
    /// picture what it is not told.
    pub(super) fn chat_seen(&self) -> Value {
        let names: Vec<Value> = match &self.hear {
            Hear::Everyone => return true.into(),
            Hear::Owner => self.owner().into_iter().map(Value::from).collect(),
            Hear::Named(names) => names.iter().map(|name| name.as_str().into()).collect(),
        };
        Value::Array(names)
    }

    /// How many lines of the chat were kept from the model since this was last asked.
    pub(super) fn take_unheard(&mut self) -> u32 {
        std::mem::take(&mut self.unheard)
    }

    /// Whether a line of the chat is one to tell the model: not its own come back, and said
    /// by someone it is set to hear. One that is neither is counted, and that is all.
    fn is_heard(&mut self, message: &Value) -> bool {
        let from = message.get("from").and_then(Value::as_str);
        let owner = self.owner().map(str::to_owned);
        let owner = owner.as_deref();
        let line = message
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let is_own = from.is_some() && from == owner;
        // The bridge's own word to the others that a bot plays here is no word of the
        // player's to the model.
        if is_own && line == ANNOUNCEMENT {
            return false;
        }
        if let Some(at) = self
            .said
            .iter()
            .position(|said| is_own && said == line.trim())
        {
            self.said.remove(at);
            return false;
        }
        let allowed = self.hear.allows(from, owner);
        if !allowed {
            self.unheard = self.unheard.saturating_add(1);
        }
        allowed
    }

    /// Why no game answers at the port, for a model to tell its player.
    fn nobody_listening(&self) -> String {
        format!(
            "No game is listening for a bot at 127.0.0.1:{}. The port is open only while a \
             session is: ask the player to turn on \"Let a bot play your game\" on the panel's \
             Bots page (or to start a bot game there) and to join a session, then call again.",
            self.port
        )
    }

    /// Connects and says hello, unless the link is up.
    fn connect(&mut self, cancelled: &mut dyn FnMut() -> bool) -> Result<(), Stopped> {
        if self.link.is_some() {
            return Ok(());
        }
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        let stream = TcpStream::connect_timeout(&address, CONNECT_WITHIN)
            .and_then(|stream| {
                stream.set_read_timeout(Some(POLL))?;
                stream.set_nodelay(true)?;
                Ok(stream)
            })
            .map_err(|_| Stopped::Lost(self.nobody_listening()))?;
        self.link = Some(Link {
            stream,
            received: Vec::new(),
        });
        let id = self.send(Value::object([("type", "hello".into())]))?;
        let deadline = Instant::now() + WELCOME_WITHIN;
        match self.answer(id, None, deadline, cancelled) {
            Ok(welcome) if welcome.get("type").and_then(Value::as_str) == Some("welcome") => {
                self.welcome = Some(welcome);
                Ok(())
            }
            // Another bot plays the game, or the session has bots turned off: the bridge's
            // words say which, and what to do.
            Ok(refused) => {
                self.drop_link();
                let why = refused.get("error").and_then(Value::as_str);
                Err(Stopped::Lost(format!(
                    "The game's bridge refused this bot: {}.",
                    why.unwrap_or("it did not say why").trim_end_matches('.')
                )))
            }
            Err(stopped) => {
                self.drop_link();
                Err(match stopped {
                    Stopped::TimedOut => Stopped::Lost(
                        "The game's bridge did not answer: the game may be paused in the \
                         emulator, or reset. Call again once it runs."
                            .to_owned(),
                    ),
                    other => other,
                })
            }
        }
    }

    /// Sends `request` under an id of its own, which is returned.
    fn send(&mut self, mut request: Value) -> Result<u32, Stopped> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        request.insert("id", id.into());
        let sent = match &mut self.link {
            Some(link) => writeln!(link.stream, "{request}").is_ok(),
            None => false,
        };
        if sent {
            Ok(id)
        } else {
            self.drop_link();
            Err(Stopped::Lost(self.nobody_listening()))
        }
    }

    /// Forgets the link and all that held only for it: who the bot played, why the bridge
    /// said it would let it go, and the players it listed, whose numbers a link made later,
    /// perhaps to another session, may give others.
    fn drop_link(&mut self) {
        self.link = None;
        self.welcome = None;
        self.parting = None;
        self.roster.clear();
    }

    /// The next line the bridge sent, if one came within a moment. A link the bridge closed
    /// is lost, with whatever the bridge last said of why: a game that has a bot says so
    /// before it closes the door on a second.
    fn next_message(&mut self) -> Result<Option<Value>, Stopped> {
        let Some(link) = &mut self.link else {
            return Err(Stopped::Lost(self.nobody_listening()));
        };
        loop {
            if let Some(end) = link.received.iter().position(|&byte| byte == b'\n') {
                let bytes: Vec<u8> = link.received.drain(..=end).collect();
                let text = String::from_utf8_lossy(&bytes);
                if let Ok(message) = json::parse(text.trim()) {
                    return Ok(Some(message));
                }
                continue;
            }
            let mut buffer = [0; 16 * 1024];
            match link.stream.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => link.received.extend(buffer.get(..read).unwrap_or_default()),
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    return Ok(None);
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        // A bridge that lets the bot go says why first, as when bots are turned off.
        let parting = self.parting.take();
        self.drop_link();
        if let Some(why) = parting {
            return Err(Stopped::Lost(format!(
                "The game's bridge let this bot go: {why}"
            )));
        }
        Err(Stopped::Lost(
            "The game's bridge closed the link: the session ended, or the game was closed. \
             Call again once the player is in a session."
                .to_owned(),
        ))
    }

    /// Keeps what the bridge sent unasked as news, in words, if it is news; or, if it is an
    /// error the bridge sent as it closes, as why the link is about to close.
    fn note(&mut self, message: &Value) {
        let kind = message.get("type").and_then(Value::as_str);
        if kind == Some("error") {
            // A bridge from before `closing` sent an error that answers nothing only as it let
            // the bot go: this server gives every request an id.
            let closing = match message.get("closing") {
                Some(closing) => *closing == Value::Bool(true),
                None => message.get("re").is_none(),
            };
            if closing {
                let why = message.get("error").and_then(Value::as_str);
                self.parting = why.map(str::to_owned);
            }
            // A refusal of a request this server no longer waits for is no news.
            return;
        }
        let is_chat = message.get("type").and_then(Value::as_str) == Some("chat");
        if is_chat && !self.is_heard(message) {
            return;
        }
        // Who moved, and whom Mario was following or going to, by number if not heard.
        let message = with_text(message, "name", |name| self.called(name));
        let message = with_text(&message, "words", |words| self.unnamed(words));
        if let Some(line) = words::news(&message) {
            if self.news.len() >= NEWS_MOST {
                self.news.pop_front();
            }
            self.news.push_back(line);
        }
    }

    /// Waits for the bridge's answer to request `id`: of type `kind`, if one is named, or its
    /// first of any type. A refusal is an answer of any type. What else comes meanwhile is
    /// kept as news.
    fn answer(
        &mut self,
        id: u32,
        kind: Option<&str>,
        deadline: Instant,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Value, Stopped> {
        loop {
            if let Some(message) = self.next_message()? {
                let is_ours = message.get("re").and_then(Value::as_f64) == Some(f64::from(id));
                let said = message.get("type").and_then(Value::as_str);
                // A game that already has a bot refuses the next under no id, and closes.
                let is_refusal = said == Some("error") && (is_ours || self.welcome.is_none());
                if is_refusal || (is_ours && kind.is_none_or(|kind| said == Some(kind))) {
                    return Ok(message);
                }
                if !is_ours {
                    self.note(&message);
                }
                continue;
            }
            if cancelled() {
                return Err(Stopped::Cancelled);
            }
            if Instant::now() >= deadline {
                return Err(Stopped::TimedOut);
            }
        }
    }

    /// Asks the bridge `request` and waits for its first answer, until `within` has passed.
    /// The id it was asked under is returned too, for an answer that has more to come.
    pub(super) fn ask(
        &mut self,
        request: Value,
        within: Duration,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<(u32, Value), Stopped> {
        self.connect(cancelled)?;
        let id = self.send(request)?;
        let answer = self.answer(id, None, Instant::now() + within, cancelled)?;
        Ok((id, answer))
    }

    /// Waits for the `done` of request `id`, which the bridge said was under way.
    pub(super) fn done(
        &mut self,
        id: u32,
        within: Duration,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Value, Stopped> {
        self.answer(id, Some("done"), Instant::now() + within, cancelled)
    }

    /// Waits until there is news, or `within` has passed: whether there is any.
    pub(super) fn wait_for_news(
        &mut self,
        within: Duration,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<bool, Stopped> {
        self.connect(cancelled)?;
        let deadline = Instant::now() + within;
        while self.news.is_empty() {
            if let Some(message) = self.next_message()? {
                self.note(&message);
                continue;
            }
            if cancelled() {
                return Err(Stopped::Cancelled);
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Takes the news gathered so far, and whatever the bridge has sent since without being
    /// waited for.
    pub(super) fn take_news(&mut self) -> Vec<String> {
        while let Ok(Some(message)) = self.next_message() {
            self.note(&message);
        }
        self.news.drain(..).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{Game, Hear, with_names_put};
    use crate::json::{self, Value};

    /// A name is found only as a whole word, the longest at each place, and never in what was
    /// put for another.
    #[test]
    fn names_are_put_as_whole_words_in_one_pass() {
        let put = |text: &str, names: &[(&str, &str)]| with_names_put(text, names);
        assert_eq!(
            put("a is warping to a.", &[("a", "player 3")]),
            "player 3 is warping to player 3."
        );
        assert_eq!(
            put(
                "Lu and Luigi, and Luigis",
                &[("Lu", "player 2"), ("Luigi", "player 4")]
            ),
            "player 2 and player 4, and Luigis"
        );
        // What is put in is not read again for a name, though it holds one.
        assert_eq!(
            put(
                "player follows 5",
                &[("player", "player 5"), ("5", "player 6")]
            ),
            "player 5 follows player 6"
        );
        // A name with no letter at an end is found beside letters there.
        assert_eq!(put("x[Bot]y", &[("[Bot]", "player 7")]), "xplayer 7y");
        assert_eq!(put("nothing here", &[("", "player 1")]), "nothing here");
    }

    fn state(players: &[(&str, u8)]) -> Result<Value, String> {
        let listed: Vec<String> = (players.iter())
            .map(|(name, number)| format!(r#"{{"name":"{name}","player":{number}}}"#))
            .collect();
        json::parse(&format!(
            r#"{{"type":"state","players":[{}],"doing":null}}"#,
            listed.join(",")
        ))
    }

    /// A player the model does not hear is told by number in whatever the bridge says, after
    /// they are no longer listed too, as one who left the level.
    #[test]
    fn a_player_once_listed_stays_unnamed_for_the_life_of_the_link() -> Result<(), String> {
        let mut game = Game::new(0, Hear::named("luigi"));
        game.told_state(&state(&[("Luigi", 2), ("Eve", 5)])?);
        game.told_state(&state(&[("Luigi", 2)])?);
        assert_eq!(
            game.unnamed("Luigi could be Eve or Luigi."),
            "Luigi could be player 5 or Luigi."
        );
        // A number another has now is the newer player's.
        game.told_state(&state(&[("Mallory", 5)])?);
        let asked = game.player_asked(&Value::Number(5.0));
        assert_eq!(asked.map(|(name, _)| name).as_deref(), Some("Mallory"));
        Ok(())
    }
}
