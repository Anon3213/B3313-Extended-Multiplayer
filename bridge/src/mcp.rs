//! The bot API as an MCP server, for a model to play a game through: `b3313-bridge mcp`. A
//! client such as Claude Code or Claude Desktop starts the program and speaks the Model
//! Context Protocol with it over its input and output, one JSON-RPC message a line; the
//! program is a bot of the bot API (`crate::bots`), connected to the port a game's bridge
//! opened, and offers the model that API as tools (`tools`), each carried out to its end
//! (`calls`) and answered in words (`words`).
//!
//! It answers both of the protocol's ways of opening: the `initialize` handshake of the
//! revisions up to 2025-11-25, and the requests of 2026-07-28, which each say their revision
//! and need no handshake, with `server/discover` for a client that asks first. It offers
//! tools and nothing else. Nothing but the protocol is ever written to its output, which a
//! client reads as the protocol.
//!
//! One request is carried out at a time, in the order they come: the game is one, and so is
//! the link to it. While a tool waits on the game, the client's lines are still read: a ping
//! is answered at once, a notice that the client no longer wants the result ends the wait,
//! and other requests wait their turn.

mod calls;
mod game;
mod tools;
mod words;

use crate::json::{self, Value};
use calls::Called;
use game::Game;
pub use game::Hear;
use std::collections::VecDeque;
use std::io::{self, Write};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

/// The revision whose requests carry their own revision, and those that open with a
/// handshake, the latest first.
const MODERN: &str = "2026-07-28";
const LEGACY_LATEST: &str = "2025-11-25";
const LEGACY: [&str; 4] = [LEGACY_LATEST, "2025-06-18", "2025-03-26", "2024-11-05"];
const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const SERVER_INFO_KEY: &str = "io.modelcontextprotocol/serverInfo";
/// JSON-RPC's error codes, and the protocol's for a revision the server does not speak.
const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
const UNSUPPORTED_VERSION: i32 = -32022;
/// How long a client may keep the list of tools, which never changes while the program runs.
const LIST_KEPT_MS: u32 = 3_600_000;
/// The tools a client is asked to tell the model of from the start, not only when the model
/// searches for one: those a mapper begins with.
const ALWAYS_LOADED: [&str; 5] = ["look", "level_map", "take_exit", "warp", "screenshot"];
/// The most requests remembered as withdrawn before their turn came.
const WITHDRAWN_MOST: usize = 64;

/// The server: the client's lines in, the protocol out, and the link to the game.
#[derive(Debug)]
pub struct Server<W> {
    out: W,
    incoming: Receiver<String>,
    /// The client's lines that came while a tool was waiting on the game, in their order.
    backlog: VecDeque<String>,
    /// The ids of requests the client withdrew before their turn came.
    withdrawn: Vec<Value>,
    game: Game,
    /// The release this program is part of, as a client is told.
    version: String,
}

fn write_message(out: &mut impl Write, message: &Value) -> io::Result<()> {
    writeln!(out, "{message}")?;
    out.flush()
}

fn response(id: &Value, result: Value) -> Value {
    Value::object([
        ("jsonrpc", "2.0".into()),
        ("id", id.clone()),
        ("result", result),
    ])
}

fn failure(id: &Value, code: i32, message: &str, data: Option<Value>) -> Value {
    let mut error = Value::object([("code", code.into()), ("message", message.into())]);
    if let Some(data) = data {
        error.insert("data", data);
    }
    Value::object([
        ("jsonrpc", "2.0".into()),
        ("id", id.clone()),
        ("error", error),
    ])
}

/// Whether the client has withdrawn request `id`, by what it sent while the request was
/// carried out: a ping is answered at once, a withdrawal of a request still waiting is
/// remembered for its turn, and every other line waits in `backlog`. A client that has gone
/// has withdrawn everything.
fn is_withdrawn(
    id: &Value,
    incoming: &Receiver<String>,
    (backlog, withdrawn): (&mut VecDeque<String>, &mut Vec<Value>),
    out: &mut impl Write,
) -> bool {
    loop {
        let line = match incoming.try_recv() {
            Ok(line) => line,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => return true,
        };
        let message = json::parse(line.trim()).unwrap_or(Value::Null);
        match message.get("method").and_then(Value::as_str) {
            Some("notifications/cancelled") => {
                let which = message
                    .get("params")
                    .and_then(|params| params.get("requestId"));
                if which == Some(id) {
                    return true;
                }
                if let Some(which) = which {
                    withdrawn.truncate(WITHDRAWN_MOST - 1);
                    withdrawn.insert(0, which.clone());
                }
            }
            Some("ping") => {
                if let Some(ping) = message.get("id") {
                    // A client that cannot be written to is found out by the next write.
                    let _ = write_message(out, &response(ping, Value::Object(Vec::new())));
                }
            }
            _ => backlog.push_back(line),
        }
    }
}

impl<W: Write> Server<W> {
    /// A server that reads the client's lines from `incoming`, writes to `out` and plays the
    /// game whose bridge listens for a bot at `port` of this PC.
    pub fn new(
        out: W,
        incoming: Receiver<String>,
        (port, hear): (u16, Hear),
        version: &str,
    ) -> Self {
        Self {
            out,
            incoming,
            backlog: VecDeque::new(),
            withdrawn: Vec::new(),
            game: Game::new(port, hear),
            version: version.to_owned(),
        }
    }

    /// Serves the client until it closes its end.
    ///
    /// # Errors
    /// Fails if the client can no longer be written to.
    pub fn run(&mut self) -> io::Result<()> {
        loop {
            let line = match self.backlog.pop_front() {
                Some(line) => line,
                None => match self.incoming.recv() {
                    Ok(line) => line,
                    Err(_) => return Ok(()),
                },
            };
            self.take(&line)?;
        }
    }

    fn server_info(&self) -> Value {
        Value::object([
            ("name", "b3313-bridge".into()),
            ("title", "B3313 Extended Multiplayer bot".into()),
            ("version", self.version.as_str().into()),
        ])
    }

    /// Sends the result of request `id`. A request of the revision without a handshake gets
    /// what that revision has every result carry.
    fn send_result(&mut self, id: &Value, mut result: Value, is_modern: bool) -> io::Result<()> {
        if is_modern {
            result.insert("resultType", "complete".into());
            let info = Value::object([(SERVER_INFO_KEY, self.server_info())]);
            result.insert("_meta", info);
        }
        write_message(&mut self.out, &response(id, result))
    }

    /// One line from the client: a request is answered, and anything else needs no answer.
    fn take(&mut self, line: &str) -> io::Result<()> {
        if line.trim().is_empty() {
            return Ok(());
        }
        let message = match json::parse(line.trim()) {
            Ok(message @ Value::Object(_)) => message,
            Ok(_) => {
                let refused = failure(
                    &Value::Null,
                    INVALID_REQUEST,
                    "Invalid request: one JSON object a line, and no batches.",
                    None,
                );
                return write_message(&mut self.out, &refused);
            }
            Err(why) => {
                let refused = failure(
                    &Value::Null,
                    PARSE_ERROR,
                    &format!("Parse error: {why}"),
                    None,
                );
                return write_message(&mut self.out, &refused);
            }
        };
        // A notification has no id and is never answered; nor is what is no request at all.
        let (Some(method), Some(id)) = (
            message.get("method").and_then(Value::as_str),
            message.get("id").filter(|id| **id != Value::Null),
        ) else {
            return Ok(());
        };
        if let Some(at) = self.withdrawn.iter().position(|withdrawn| withdrawn == id) {
            self.withdrawn.remove(at);
            return Ok(());
        }
        let no_params = Value::Null;
        let params = message.get("params").unwrap_or(&no_params);
        let revision = params
            .get("_meta")
            .and_then(|meta| meta.get(VERSION_KEY))
            .and_then(Value::as_str);
        if let Some(asked) = revision.filter(|asked| *asked != MODERN) {
            let data = Value::object([
                ("supported", vec![MODERN].into()),
                ("requested", asked.into()),
            ]);
            let refused = failure(
                id,
                UNSUPPORTED_VERSION,
                "Unsupported protocol version",
                Some(data),
            );
            return write_message(&mut self.out, &refused);
        }
        let is_modern = revision.is_some();
        let result = match method {
            "initialize" => self.initialized(params),
            "server/discover" => {
                return self.send_result(id, discovered(), true);
            }
            "ping" => Value::Object(Vec::new()),
            "tools/list" => listed(is_modern),
            "tools/call" => return self.call(id, params, is_modern),
            _ => {
                let unknown = format!("Method not found: {method}");
                let refused = failure(id, METHOD_NOT_FOUND, &unknown, None);
                return write_message(&mut self.out, &refused);
            }
        };
        self.send_result(id, result, is_modern)
    }

    /// The answer to the handshake: the revision the client asked for if it is one of the
    /// handshake's, and the latest of those otherwise, for the client to take or leave.
    fn initialized(&self, params: &Value) -> Value {
        let asked = params.get("protocolVersion").and_then(Value::as_str);
        let revision = asked
            .filter(|asked| LEGACY.contains(asked))
            .unwrap_or(LEGACY_LATEST);
        Value::object([
            ("protocolVersion", revision.into()),
            (
                "capabilities",
                Value::object([("tools", Value::object([("listChanged", false.into())]))]),
            ),
            ("serverInfo", self.server_info()),
            ("instructions", tools::INSTRUCTIONS.into()),
        ])
    }

    /// Carries out a tool for request `id`, and answers with its result, unless the client
    /// withdrew the request meanwhile.
    fn call(&mut self, id: &Value, params: &Value, is_modern: bool) -> io::Result<()> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let no_arguments = Value::Object(Vec::new());
        let arguments = match params.get("arguments") {
            Some(arguments @ Value::Object(_)) => arguments,
            _ => &no_arguments,
        };
        let Self {
            out,
            incoming,
            backlog,
            withdrawn,
            game,
            ..
        } = self;
        let mut cancelled = || is_withdrawn(id, incoming, (&mut *backlog, &mut *withdrawn), out);
        match calls::call(game, name, arguments, &mut cancelled) {
            Called::Cancelled => Ok(()),
            Called::Unknown => {
                let known: Vec<&str> = tools::TOOLS.iter().map(|tool| tool.name).collect();
                let unknown = format!("Unknown tool: {name}. The tools are {}.", known.join(", "));
                write_message(&mut self.out, &failure(id, INVALID_PARAMS, &unknown, None))
            }
            Called::Result(content, failed) => {
                let result = Value::object([
                    ("content", Value::Array(content)),
                    ("isError", failed.into()),
                ]);
                self.send_result(id, result, is_modern)
            }
        }
    }
}

/// What a client that asks first is told: the revision spoken without a handshake, that the
/// server has tools, and how a model is to use them.
fn discovered() -> Value {
    Value::object([
        ("supportedVersions", vec![MODERN].into()),
        (
            "capabilities",
            Value::object([("tools", Value::Object(Vec::new()))]),
        ),
        ("instructions", tools::INSTRUCTIONS.into()),
        ("ttlMs", LIST_KEPT_MS.into()),
        ("cacheScope", "public".into()),
    ])
}

/// The tools, each marked to be told to the model from the start if it is one a mapper
/// begins with.
fn listed(is_modern: bool) -> Value {
    let mut tools = tools::list();
    if let Value::Array(tools) = &mut tools {
        for tool in tools {
            let name = tool.get("name").and_then(Value::as_str);
            if name.is_some_and(|name| ALWAYS_LOADED.contains(&name)) {
                let always = Value::object([("anthropic/alwaysLoad", true.into())]);
                tool.insert("_meta", always);
            }
        }
    }
    let mut result = Value::object([("tools", tools)]);
    if is_modern {
        result.insert("ttlMs", LIST_KEPT_MS.into());
        result.insert("cacheScope", "public".into());
    }
    result
}

/// Serves an MCP client over this program's input and output, playing the game whose bridge
/// listens for a bot at `port`, until the client closes the input.
///
/// # Errors
/// Fails if the output can no longer be written to.
pub fn serve(port: u16, hear: Hear, version: &str) -> io::Result<()> {
    let (lines, incoming) = mpsc::channel();
    // The input is read apart from the serving, so that a client's ping or withdrawal is
    // seen while a tool waits on the game. The thread ends with the input, or the program.
    thread::spawn(move || {
        for line in io::stdin().lines().map_while(Result::ok) {
            if lines.send(line).is_err() {
                break;
            }
        }
    });
    Server::new(io::stdout(), incoming, (port, hear), version).run()
}

#[cfg(test)]
mod tests;
