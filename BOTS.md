# Bots

A bot is a program on your PC that plays a game of B3313 Extended Multiplayer, as a player in
a session with everyone else. The multiplayer program reads and writes the game's memory
anyway, so it can let a bot do the same, through a small API: the bot sees where Mario and the
other players are, the exits and the objects of the area he is in and the game's picture, holds
the game's controller, chats, and sends Mario to a level, through an exit, to a player, after a
player, or to a point.

Nothing here needs a bot made in any one way. A script that follows you about, a language
model that reads the chat and decides what to do, or a program that maps the game's warps all
use the same few requests. A model such as Claude needs no program written at all: the
[MCP server](#for-a-language-model-the-mcp-server) gives it the same requests as tools.

## Setting one up

Each bot plays its own game, in its own emulator, joined to the session like any player.

- **Your own game, from the panel:** turn on **Let a bot play your game** on the **Bots** page,
  then join a session from the **Play** page. While you are in the session, the bot connects
  to `127.0.0.1:33130` and plays that game, the panel's own. The Play page says when a bot
  connects and leaves.
- **Bot games beside yours, from the panel:** while you are in a session, the **Bots** page
  starts from 1 to 8 more games, each a player of its own in your session: your game, copied,
  in an emulator of its own that opens in a window 640 by 480 behind the panel, whatever size
  your own game's is, draws its picture at 640 by 480, is muted, reads no controller, goes on
  running behind other windows, and keeps its save in the panel's folder, apart from yours. A
  bot that looks at the screen gets that 640 by 480 picture. The page lists the port each
  one's bot connects to, `127.0.0.1:33131` and on, and whether one has; **Stop bot games**, or
  leaving, closes them. Under **When they join**, **Follow you** has their Marios get into the
  game and follow yours until a bot takes the controller; **Wait for a bot** leaves them at
  the title screen.
- **From a command line**, for bots on a PC without the panel: `b3313-bridge play` starts bot
  games as the Bots page does, once you have joined: `--bots 2` for two, `--follow` to have them
  follow you. Their ports, `127.0.0.1:33131` and on, are printed as they open. `--bot-port
  <port>` lets a bot play your own game. (Build the game first with `b3313-bridge setup`;
  `b3313-bridge --help` lists everything.)

  ```powershell
  .\b3313-bridge.exe play <server address or join code> --bots 2 --follow
  ```

  On Linux, in the folder unpacked or anywhere once `install.sh` has run:

  ```bash
  b3313-bridge play <server address or join code> --bots 2 --follow
  ```

  To start a bot's game by hand instead, start its emulator with a copy of the multiplayer ROM
  under a name of its own, as `bot1.z64`, or the emulators all write one save, and give its
  bridge a port of its own:

  ```powershell
  $env:B3313_NAME = "Bot1"; $env:B3313_BOT_PORT = "33131"; .\b3313-bridge.exe "<multiplayer ROM>" <emulator PID> <server address>
  ```

  ```bash
  B3313_NAME=Bot1 B3313_BOT_PORT=33131 b3313-bridge "<multiplayer ROM>" <emulator PID> <server address>
  ```

  On Linux, most systems let a program read only the memory of programs it started (Yama's
  `ptrace_scope` 1), and the bridge must read the emulator's. An emulator the panel or
  `b3313-bridge play` started lets any bridge read it; one you started by hand does not, and
  this form then fails with that reason, unless `ptrace_scope` is 0.

The port is open to programs on this PC alone, and only while the session is. One bot at a time
plays a game; a second one that connects is told so and let go. This has been tried with
RetroArch's ParallelN64 core, as Parallel Launcher installs it.

A session may have bots turned off, by its server's settings, by its host with `/forbid
bots`, or by the server's owner at its console. Each player's own program obeys that: a bot's
`hello` is then answered with an error that says so, and the connection closed; a bot already
playing is sent that error, with no `re` and with `"closing":true`, and let go, as if it had
left; and bot games are not started, or leave the session. The bridge says so on the panel's
**Play** page, and when bots are allowed again, as by the host's `/allow bots`, a bot may
connect at the same port.

## For a language model: the MCP server

`b3313-bridge mcp` is a bot ready made for a model: a
[Model Context Protocol](https://modelcontextprotocol.io) server that an MCP client, such as
Claude Code or Claude Desktop, starts by itself and talks to over the program's input and
output. It connects to a game's bot port and gives the model the requests below as tools,
shaped for a model that takes turns: a tool that sends Mario somewhere returns once he is
there, every result ends with the game's own word for where he is, and what was said in the
chat meanwhile is added to it. Set the game up as above, with the bot switch on or a bot game
started, and then tell the client of the server once. The panel's **Bots** page shows the
command for Claude Code with the program's own path on your PC, and copies it, or the entry for
Claude Desktop, at a click.

- **Claude Code:** from a terminal, with the path of the `b3313-bridge` beside the panel:

  ```powershell
  claude mcp add b3313 -- "C:\Games\B3313 Extended Multiplayer\b3313-bridge.exe" mcp
  ```

- **Claude Desktop, and other clients that read a list of servers:** add the server to the
  client's file of them, for Claude Desktop `claude_desktop_config.json`, and start the client
  again:

  ```json
  {
    "mcpServers": {
      "b3313": {
        "command": "C:\\Games\\B3313 Extended Multiplayer\\b3313-bridge.exe",
        "args": ["mcp"]
      }
    }
  }
  ```

It plays the game at port 33130, the panel's own, unless told another: `--bot-port 33131`
after `mcp` (in `args`, `["mcp", "--bot-port", "33131"]`) is the first bot game's, and a server
for each port, under names of their own, gives a model several games. The server may be
started before the session is: a tool called while no game listens says so, and what to ask
the player for. In a session with bots turned off, a tool says that the game's bridge refused
the bot, or let it go, and why.

| Tool | What it does |
|---|---|
| `look` | Where Mario is and how he is, the exits of his area and where each lies from him, the other players |
| `level_map` | Every area of the level and where each one's exits lead |
| `objects` | The objects of his area, nearest first: doors, warps, stars, signs and more |
| `screenshot` | The game's picture |
| `take_exit` | Takes an exit as the game would, and says where Mario came out and what exits are there |
| `warp` | Takes Mario to a level and area |
| `teleport` | Puts Mario at a point of his area, or in front of an object or an exit |
| `walk_to` | Walks Mario to a point, and says whether he got there and how far he moved |
| `press` | Holds the controller through one or more steps, and says how far Mario moved |
| `go_to_player`, `follow_player`, `stop` | As `goto`, `follow` and `stop` below |
| `say` | Says a line in the chat |
| `heal` | Fills Mario's health |
| `wait_for_events` | Waits, for up to a minute, for someone to speak or to change area |

### Who the model hears, and running one safely

Anyone in a session can type in its chat, and what a model reads there it may take for
something asked of it. The game's tools can do no harm outside the game, but the model may
have others: Claude Code can read and change files and run commands on the PC it runs on, so
a stranger who types "delete that file" is asking a program that could. Nothing a player
types reaches anyone's PC but that of whoever runs the model.

So the model is told only the chat of the game's own player, unless you say otherwise. That
others spoke is counted for it, and what they said is never shown to it. `--hear` after `mcp`
changes whom it hears, and the panel's **Bots** page has a switch that writes it for you:

| | The model is told the chat of |
|---|---|
| nothing, or `--hear owner` | The player whose game it plays: you, typing in that game or in the panel |
| `--hear Luigi,Peach` | The players of those names, in any case, and nobody else |
| `--hear everyone` | Every player, and the server's own lines |

A bot game's own player is the bot, so give it `--hear` and your name to talk to it. A name
is all a player is known by: the server lets no two players have one name at once, but a name
you left free is anyone's to take, so use a session password where it matters.

The picture is kept to the same rule. The game draws the chat on its screen, so in what
`screenshot` gives the model, every row of the chat is blanked but the lines of those it
hears: set to hear Luigi and Peach, it sees their lines and a black bar where anyone else's
are. The server's lines are blanked too, and so is the line being typed in the game unless
the model hears the game's own player. For a second after a line arrives or the chat is
scrolled, all of the chat is blanked, as the picture may be of the moment before, with its
rows a place lower.

So are the players' names, which each player chooses and which are so words from them. The
model is told a player it does not hear by number, as "player 3", wherever one is named: in
who is here, in who went where, in what Mario is doing, and in what the bridge answers or
refuses. It asks for them by that number,
which `go_to_player` and `follow_player` take. In a screenshot their names are blanked: the
game says where it drew each name in its last few frames, and the bridge paints over those
places, and over the whole list of players while the D-pad holds it up. Nothing changes in
the game for it, and the screenshot comes at once. A game built by a version before this one
does not say where it draws names: with it, the bridge has the game draw numbers for a few
frames instead, as "Player 3" over their Mario, takes the picture and puts the names back, so
the screenshot comes about a tenth of a second later, whoever watches that game sees the
others' names blink to numbers, and if the game draws no frame for two seconds, as when it is
paused in the emulator, no picture is taken and the tool says so. With nobody in the session
the model does not hear, nothing changes.

**The others are told a bot is playing.** When a bot says hello to a player's game, that
player's bridge says so in the chat, as the player's own line: "A bot is playing my game
now." It says it again for a later hello only after five minutes, so a bot that connects
over and over does not fill the chat. This holds for every bot, and cannot be turned off.

A bot is never the one to remove a player or end a session. Whoever's game it plays, the
host's too, the bridge refuses a bot every command that only the host or a moderator may
give, those a player with neither role does not find in their `/help`: `/kick`, `/ban`,
`/mod`, `/host`, `/allow`, `/forbid` and `/end` among them, and the games' `/hide`, `/race`,
`/hunt`, `/whereami`, `/tag`, `/endgame` and `/timer start`, `stop` and `reset`. The line is
judged as the chat would carry it, with what it cannot carry left out, so nothing put before
the slash hides a command. This holds for every bot, the MCP server's or one of your own. A
bot may say `/ping`, which marks its Mario's place on the minimaps of the others in its level
and tells everyone else its level and area.

Whatever it hears, run a model that plays with others with care:

- Give it the game's tools and no more where you can, or start it in a folder with nothing in
  it you would miss.
- Leave the client's questions on: never run it set to do everything unasked.
- Give the session a password, so that only those you invited are in it.
- `--hear everyone` only in a session of people you trust.

### What it sends, and what it costs

- **What the model is shown leaves your PC.** A model runs at its maker's, for Claude at
  Anthropic: every tool's result goes there as part of the conversation, which is how the
  model reads it. That is where Mario and the players are, the names of the players it
  hears, each picture of the game it takes, and the chat it hears. With `--hear everyone`
  that is what the other players say and what they are called, who may not expect it: the
  chat tells them a bot is playing, and not that it is a model, so tell them. This project sends
  nothing anywhere itself, and what the maker does with what it is sent is in its own terms.
- **It is paid for by use.** Each tool the model calls, and all it reads and writes, counts
  against your plan with its maker or is charged by the amount. A picture costs more than a
  line of text, and a model left waiting for the chat calls `wait_for_events` again every
  minute for as long as it is left to. Stop it when you are done, and set a limit on spending
  where the client or the account has one.

A tool waits up to a minute for Mario to arrive; one still under way then says so and goes on,
and `look` shows how it went. A call the client withdraws stops Mario. The server speaks the
protocol's revisions that open with a handshake, up to 2025-11-25, and the one of 2026-07-28
that needs none; it offers tools and nothing else. A client allows a tool's result only so
much, and may count a picture by its size as a file, so `screenshot` keeps its pictures under
64 KB of base64: a busy one is sent as a JPEG in all its colors, of a lower quality if it must
be, and at the game's own size if even that is too large. If a client still refuses one, raise
the client's limit, in Claude Code `MAX_MCP_OUTPUT_TOKENS`.

## Talking to the bridge

The bot opens a TCP connection to the port and sends requests, one JSON object a line, each
ending in a newline. The bridge answers each request on a line of its own, and sends news
between answers as things happen. Start with a `hello`. Before it, a line the bridge cannot read
as a request closes the connection without an answer: one that is not JSON, names no request,
or lacks a value its request needs, as `{"type":"warp"}` with no level. Any other request before
the `hello` is refused, and a connection that has not sent one within ten seconds of connecting
is closed. Requests sent while the game is not ready, as while it is reset, are answered once it
is again, up to 64 of them; any more are refused, to be asked again then.

Give a request an `"id"`, any number or text, and every answer to it carries the same value as
`"re"`. A request that cannot be done is answered
`{"type":"error","error":"...","closing":false,"re":...}`, and the connection stays open;
`"closing":true` marks the one error the bridge sends as it closes the connection (below). A
bridge from before `closing` sends neither.

The bridge takes up to 32 requests from a bot at a time, and the rest at its next look, a few
hundredths of a second later, so the game goes on between them; nothing is lost. A `picture`
is refused while much of what the bot was sent waits unread: read, and ask again.

```text
→ {"type":"hello","id":1}
← {"type":"welcome","api":2,"game":"Unabandoned A2 Anniversary Edition","player":3,"name":"Bot1","buttons":["A","B",...],"pad_frames_most":900,"levels":[4,5,6,...,36],"requests":["hello","help",...],"re":1}
→ {"type":"follow","player":"Luigi","id":2}
← {"type":"ok","doing":"Following Luigi.","re":2}
← {"type":"chat","from":"Luigi","text":"over here"}
← {"type":"moved","name":"Luigi","you":false,"from":{"level":6,"area":1,"pos":[512,0,-1980]},"to":{"level":9,"area":1,"pos":[-6558,0,6464]}}
```

### Requests

| Request | Answer | What it does |
|---|---|---|
| `{"type":"hello"}` | `welcome` | Starts the conversation: which version of B3313 the game is, the bot's player number and name, the names of the buttons, the levels a warp may name, and the requests there are. The bridge then says in the chat, as the bot's player, that a bot is playing their game, at most once in five minutes |
| `{"type":"help"}` | `help` | Every request, with what it does in a line |
| `{"type":"look"}` | `state` | Where everything is now (below) |
| `{"type":"watch","every":0.5}` | `ok` | Sends the `state` every so many seconds, unasked, 0.1 at the fastest and a day at the slowest; `0` stops it |
| `{"type":"map"}` | `map` | The areas of the level the game is in, where each one's exits lead, and what and where those of Mario's area are (below) |
| `{"type":"objects","kinds":["door","warp"],"within":3000,"limit":20}` | `objects` | The objects of the area Mario is in, the nearest first (below). All three values may be left out |
| `{"type":"picture","scale":2,"bits":5}` | `picture` | The game's picture, as a PNG file in base64 (below); `scale`, from 1 to 4 and 2 if left out, is how many times the game's 320 by 240 it is, and `bits`, from 1 to 5 and 5 if left out, how many bits of each color it keeps; `"format":"jpeg"` makes it a JPEG file instead, of `quality` from 1 to 100, 85 if left out (`{"type":"picture","format":"jpeg","quality":70}`), and a `quality` given for a PNG is refused; `"chat":false` blanks the chat's rows in it while the game draws them, and a list of players' names, as `"chat":["Luigi","Peach"]`, all of them but those players' lines; `"names":false`, or a list of names in the same way, blanks the names of every other player, or of those not listed, where the game drew them over their Marios, and the whole list of players while it is held up (with a game built by an earlier version, which does not say where it drew names, the game draws a number, as "Player 3", over them instead, for which the answer waits a few frames, and is refused after two seconds if the game draws none) |
| `{"type":"pad","buttons":["A"],"stick":[0,1],"frames":30}` | `ok` | Holds those buttons and that stick for so many of the game's frames, at most 900, in place of the controller; `"frames":0` lets go at once. The stick is `[right, up]`, each from -1 to 1. Left out, `frames` is 1, `buttons` none and `stick` `[0,0]` |
| `{"type":"press","steps":[{"stick":[0,1],"frames":20},{"buttons":["A"],"stick":[0,1],"frames":8}]}` | `ok`, then `done` | Holds each step in turn, each as a `pad` of at least one frame, up to 32 of them and 900 frames together, and says `done` when the last is over |
| `{"type":"say","text":"hi"}` | `ok` | Says a line in the chat, as typed by the bot's player. A command for the server, as `/list`, works as typed. `/warp`, `/goto`, `/follow`, `/stop`, `/map`, `/health`, `/timer hide`, `/timer show` and `/track` do not: a player's own bridge carries those out from the game's chat, and from a bot they reach the server, which knows none of them. Send the `warp`, `goto`, `follow` and `stop` requests instead. A command that takes the host's or a moderator's role, as `/kick` or `/end`, is refused: a bot gives none of those |
| `{"type":"warp","level":9,"area":2}` | `ok`, then `done` | Takes Mario to that area of that level, or to where the level starts if no area is named |
| `{"type":"exit","node":25}` | `ok`, then `done` | Takes Mario out of the area he is in by its exit of that node, to the level, area and node the exit names: what the game does when he walks through that door or into that painting |
| `{"type":"teleport","x":100,"y":0,"z":-2500}` | `ok` | Puts Mario at that point of the area he is in, from where he falls to the floor. `{"type":"teleport","object":17}` puts him in front of an object, by its `id` from `objects`, and `{"type":"teleport","node":25}` in front of an exit. The answer's `pos` is where he was put |
| `{"type":"goto","player":"Luigi"}` | `ok`, then `done` | Takes Mario to the area that player is in, and puts him beside them. The player is named as in the chat's `/goto`: by name, whole or its beginning, or by the number `/list` shows |
| `{"type":"follow","player":"Luigi"}` | `ok` | Has Mario follow that player, named as for `goto`, until stopped (below); `done` comes only if it fails |
| `{"type":"go","x":100,"y":0,"z":-2500}` | `ok`, then `done` | Walks Mario to that point of the area he is in, jumping when he is stuck or the way goes up |
| `{"type":"stop"}` | `ok` | Ends a `warp`, `exit`, `goto`, `follow`, `go` or `press`, whose sender is told `done` with `"ok":false`, and lets go of the controller a `pad` held |
| `{"type":"heal","lives":9}` | `ok` | Fills Mario's power meter, and gives him that many lives, from 1 to 99, if `lives` is given. Refused during a hunt and hide-and-seek, which count deaths |

In a session with warps turned off (by its server's settings, by its host with `/forbid
warps`, or by the server's owner at its console), `warp`, `exit`, `teleport`, `goto` and
`follow` are refused with an error that says so, and one under way ends, its `done` carrying
`"ok":false`. `go`, `pad`, `press`, `stop` and `heal` play the game as a player could, and are
a bot's for as long as bots are allowed.

While a game is played, warps are off until it ends, and the error says that. During a
[hunt](README.md#a-hunt) and hide-and-seek, which count deaths, `heal` is refused too, as a
bot's player is not to be kept from dying.

A bot plays [hide-and-seek](README.md#hide-and-seek) as its player's game does, on its
player's side, and is told the game in the chat like anyone. While a game runs, warps are off.
On a seeker's game, while the hiders hide, its controller is held still: what Mario was doing
ends, and `go`, `pad`, `press`, `teleport`, `warp`, `exit`, `goto` and `follow` are refused
with an error that says so. A seeker's bot is told nothing of a hider that the seeker's own
screen and minimap would not show: no hider is among `players` or in `moved`, `goto` and
`follow` find none, and a picture has no name over a hider's Mario, though it shows the Mario
wherever the game draws it, as the player would see it.

A bot races to one star ([the README](README.md#a-race-to-one-star)) for its player as the
player would: the hints come in the chat, warps are off while the race runs, and the star counts
only when Mario takes it, from beside it, as the game's own collecting tells the server.
`objects` lists the star objects of the area Mario is in, as ever.

A player's name may be given whole, in any case, or by its start, if only one name starts so;
an empty one is refused. `done` carries `"ok"`, true if Mario got there, and `"words"`, which
say what happened: `"At 9-2."`, `"Level 9 has no area 15; it has 0, 1, 2, 3."`. A new `warp`,
`exit`, `goto`, `follow`, `go`, `pad` or `press` replaces whatever Mario was doing, and one of
the first five that is taken lets go of the controller a `pad` or a `press` held. When the bot
disconnects, the controller it held is let go and what it sent Mario to do ends; what the
player sent him to do from the chat goes on. A `pad`, `press`, `warp`, `exit`, `teleport`,
`goto`, `follow`, `go`, `stop` or `heal` sent in the same moment as the bot disconnects is not
carried out.

A request the bridge cannot read is refused with what is wrong with it, and one of a name it
does not know with the names it does: a bot can find its way from the refusals alone.

This is version 2 of the API, as `welcome` says in `api`. It added requests and values to
version 1 and took none away: a bot written for version 1 plays on as it did. A picture's
`format` came later in version 2, and changed nothing for a bot that does not give it; a bridge
from before it answers every picture as a PNG, so read the answer's `format`.

### What comes unasked

- `{"type":"chat","from":"Luigi","text":"..."}`: every line of the chat, `from` null for the
  server's own.
- `{"type":"moved","name":"...","you":false,"from":{...},"to":{...}}`: a player, or the bot's
  own Mario (`"you":true`), is in another area than before. `from` is where they were last seen
  in the old one, which is where a painting, a door or a pipe took them; `to` is where they
  came out.
- `state`, while watching.
- `{"type":"error","error":"...","closing":true}`, just before the bridge closes the
  connection: why it lets the bot go, as when the session turns bots off, or another bot
  already plays the game. It has a `re` only when it answers a `hello`. An error with
  `"closing":false` and no `re` refuses a line the bot sent with no `id`, as one that is not
  JSON, and the connection stays open.

### The state

```json
{"type":"state","playing":true,"not_playing":null,"level":9,"area":1,
 "mario":{"pos":[-6558,0,6464],"vel":[0,0,0],"speed":0,"yaw":90,"action":"0x0c400201",
          "group":"stationary","in_air":false,"swimming":false,
          "floor":{"kind":"ground","height":0,"surface":0},
          "health":8,"health_most":8,"coins":3,"stars":12,"lives":4},
 "camera_yaw":-180,
 "players":[{"name":"Luigi","player":2,"level":9,"area":1,"pos":[-6000,0,6000],
             "distance":727,"heading":130,"left":-40,"above":0}],
 "doing":"following Luigi","pad_frames_left":0,"frame":51234}
```

- `playing` is false at a menu, between areas and while the game is paused or held up, when
  nothing can be done, and `not_playing` then says which: `"at a menu"`, `"paused"`, or
  `"between areas, or at a text box or an act selector"`. A `warp`, `goto` or `follow` sent
  while the game is paused is refused: pressing A there would choose in the pause menu. One
  already pressing through the menus into a level fails when the game is paused.
- Places are the game's own units: Mario is about 160 tall. Y is up.
- Angles are degrees: 0 faces +Z, 90 faces +X. `camera_yaw` is the angle from what the camera
  looks at to the camera, or null when the game has no camera.
- **Where something lies from Mario** is told the same way everywhere, for another player in
  his area, an exit or an object: `distance`, seen from above; `heading`, the way to it, as
  `yaw` is told; `left`, how many degrees to Mario's left of the way he faces it is, below 0
  for his right; and `above`, how much higher it is than he. In this game +X is to the left
  of one who faces +Z. A player in another area has a null `distance` and none of the rest.
- `health` is the wedges of the power meter, 0 to `health_most`. `action` is Mario's action as
  Super Mario 64 numbers them; the decompilation's `sm64.h` names them, and `group` is which of
  its groups the action is in: `stationary`, `moving`, `airborne`, `submerged`, `cutscene`
  (anything the game plays out by itself: reading a sign, a door opening, dying), `automatic`
  (on a pole, a ledge or a ceiling) or `object` (punching, picking up, throwing).
- `floor` is what Mario stands on or is over: its `kind`, one of `ground`, `slippery`, `lava`,
  `quicksand`, `death plane`, `wind over a pit`, `instant warp` and `warp`; its `height`
  where he is; and its type as the game numbers them. It is null while the game has found
  none.
- `players` lists the other players in a level, as this game draws them; on a seeker's game
  of hide-and-seek, none who hides.
- `pad_frames_left` is how long the game will still read the controller a `pad` or a `press`
  holds, and `frame` counts the frames the game has run: 30 a second.

### The map

```json
{"type":"map","level":6,"area":1,"areas":[
  {"area":1,"exits":[
    {"node":17,"to":{"level":6,"area":2,"node":3},"kind":"door","pos":[4291,737,-5115],
     "arrives":true,"distance":5330,"heading":140,"left":50,"above":768},
    {"node":25,"to":{"level":9,"area":1,"node":10},"kind":"warp","pos":[4301,0,-537],
     "arrives":false,"distance":4334,"heading":97,"left":7,"above":31},
    {"node":241,"to":{"level":16,"area":1,"node":10},"kind":"after death","pos":null,
     "arrives":false}],
   "instant":[]},
  {"area":2,"exits":[{"node":3,"to":{"level":6,"area":1,"node":17},"kind":null,"pos":null,
                      "arrives":true}],
   "instant":[{"to_area":4,"shift":[0,-200,0],"pos":null}]}]}
```

Each exit is one of the level's warp nodes, with the level, area and node it leads to; `exit`
takes one. For the area Mario is in, the game is asked what leaves by each node, and the exit
has a `kind`:

- `door`: a door that leads elsewhere.
- `warp`: what Mario walks or jumps into: a pipe, a hole, or one of B3313's paintings.
- `arrival`: a place Mario comes out at, by which nothing leaves.
- `after a star`, `after death`, `from a floor that warps`: where the level sends Mario then.
- `unused`: a node the level names that nothing in the area leaves by or arrives at.

Its `pos` is where to go to leave by it, or for an arrival where Mario comes out, with where
that lies from Mario; `arrives` is whether Mario can arrive by the node, which the game
needs an object there for. The other areas' objects are not loaded to be asked: their exits
have a null `kind` and `pos`, except those the level's script has for a star and a death, and
are learned by going there. `instant` lists the floors that take Mario to another area of the
level the moment he steps on them, moved by `shift`, with the middle of the floor for the area
he is in.

### The objects

```json
{"type":"objects","level":6,"area":1,
 "counts":{"door":20,"warp":8,"sign":2,"breakable":1,"other":168},
 "objects":[
  {"id":41,"kind":"door","behavior":"0x13000afc","pos":[-1021,-447,977],
   "distance":873,"heading":0,"left":-90,"above":-416,"exit":{"node":18,"level":6,"area":4}},
  {"id":87,"kind":"sign","behavior":"0x130031dc","pos":[1559,-3295,1165],
   "distance":2600,"heading":83,"left":-7,"above":-3264}],
 "more":0}
```

`counts` is how many objects of each kind the area has now, and `objects` lists them, the
nearest first, no more than `limit` (40 unless given, 240 at most), with `more` saying how many
were left out. A kind is what Mario can do with the object: `door`, `warp`, `star`, `sign`
(signs, and those who talk), `coin`, `pole`, `cannon`, `cap`, `grabbable`, `breakable`,
`hazard` (what hurts him, pushes him or is fought) and `other` (what he can do nothing with:
scenery, and the game's own helpers). `kinds` names the kinds wanted; left out, all are listed
but `coin` and `other`, which are many. `within` leaves out what is farther from Mario.

An object's `id` names it while it lives, for `teleport`; `behavior` is the same for every
object of its sort, so a bot that has learned what `0x13000afc` is knows the next one. A door
or a warp that leads somewhere has the `exit` it is: the node to give `exit`, and the level and
area it leads to. The other players' Marios are not among the objects.

### The picture

```json
{"type":"picture","format":"png","width":640,"height":480,"data":"iVBORw0KGgo..."}
{"type":"picture","format":"jpeg","width":640,"height":480,"data":"/9j/4AAQSkZJRg..."}
```

The picture is the one the game last drew, as its player sees it, with the HUD, the chat and
the minimap: the game's own 320 by 240, each pixel `scale` across. It is read from the game's
memory, not from the emulator's window, so it is the same behind other windows and at any
window size, and comes in a few hundredths of a second. It is there to be read only where the
emulator keeps the picture in the game's memory. Parallel Launcher's ParallelN64 does with
its GLideN64 graphics plugin as Parallel Launcher sets it up, which is what this was tried
with; where the picture is not kept, as with GLideN64's framebuffer emulation turned off,
`picture` is refused and says so. It is refused too for a moment while the picture is all
black, as when the screen fades between two areas: ask again. The recompiled game never keeps
it there, so `picture` is always refused for a game played in it. A picture of
640 by 480 is some 30 to 100 KB as a file, a third more in base64: the busier the picture, the
larger. Fewer `bits` of each color make a busy one much smaller, four about two thirds of the
size and three under half, and still plain to see. A JPEG keeps every color and makes a busy
picture smaller still: at quality 85, from a quarter to two fifths of the PNG at the game's
own 320 by 240, and from a half to three quarters at twice that. A JPEG's color is kept for each square of two by two pixels,
so a line of color one pixel wide blurs into what is beside it; its brightness, which is what
text is read by, is kept for every pixel. The chat's rows and the players' names are kept out
of a JPEG exactly as out of a PNG.

## Getting about in B3313

- **From the title screen:** a game joins the session as soon as it has started, at the title
  screen, where `playing` is false. A `warp`, `goto` or `follow` sent then presses Start and A
  in turn, once a second, through the title screen, the file select and any text, until Mario
  runs in a level, and is carried out there; `doing` says "getting into the game" meanwhile. A
  bot that would rather press its own way in sends `pad`, which ends that.
- **Steering by yourself:** the game turns the stick by the camera. To walk toward a point, take
  the angle to it, `atan2(dx, dz)`, less `camera_yaw`, and push the stick to `[sin, -cos]` of
  what is left: straight up walks away from the camera. A push under about a tenth does nothing.
  `go` and `follow` do this for you.
- **Paintings** take Mario in when he jumps into them. A follower that loses its player goes to
  where the player was last seen and jumps there, which takes it through the painting or door
  they used; if that does not work within 15 seconds, it warps after them.
- **Warps** go where the game's own warps go. A level is started as the file select starts it,
  with Mario where its script puts him; an area of the level Mario is in is reached by one of
  that area's own warp nodes, so an area the level lacks is refused, not entered. Warping to a
  player who is in another level starts that level first. The level numbers that are no
  level to play in, as 1, the title screen, and others that stop the game, are refused, and so
  is a level this version of B3313 cannot start, as 11 in the A2 Anniversary Edition and 14
  in the 1.0.2 versions, which are reached by their paintings alone, and an area that stops
  this version as Mario arrives, as area 7 of level 8 in every version and area 7 of level 15
  in 1.0.2 hotfix 3. `welcome` lists the levels a warp may name in the game's
  version.
- **Exits** are the game's own connections, and `exit` follows one as the game does: Mario
  arrives at the very node the door or the painting names, in whatever level that is, with no
  walking and nothing to jump into. `done` says where he came out, which is what to record:
  some of B3313's areas send Mario on at once, and the words then name both places. An exit
  that leads where a warp may not go is refused, as is one to a node of the same level where
  Mario cannot arrive, which would stop the game; an exit into another level is taken on the
  game's own word, as it is for a player who walks in. So a bot can map a level without a
  step on foot: `map` for the areas and their exits, `exit` or `warp` into each, `map` and
  `objects` again there for what its exits are.
- **Teleporting** puts Mario anywhere in his area that has a floor of the area's own under
  it, and a floor that does not kill him: the game takes a Mario over nothing for one fallen
  out of the level, so a point over nothing, over a death plane or over a pit is refused.
  Beside an object or an exit, he is put 200 units in front of it, the way it faces, or
  behind it if only that side has a floor, or on its spot. A floor that an object carries, as
  a lift does, does not count as one.
- **Pressing in steps:** `press` gives the game its holds one after another with no frame
  between them, as long as the game runs no faster than the bridge looks, which it does not
  at its own speed: a long jump is the stick, then Z with it, then A with both. A step of a
  frame or two can be late by one.
- **Act selectors:** a level started afresh may show its act selector first, or a text box,
  where `playing` is false. The warp gives the level three seconds to load and then presses A
  once a second until Mario runs, which takes the act the selector offers; it fails after 30
  seconds if he still does not, and time the game spends paused is not counted. A `pad` sent
  meanwhile, to choose another act, ends the warp, which is told `done` with `"ok":false`, and
  the game goes on from the act selector as the pad presses.
- **Learning the maze:** `map` tells where each exit of the loaded level leads, and the
  `moved` news where players really came out, which catches what no warp node tells of: a
  floor that carries Mario to another area, a fall, B3313 sending him on. The bridge keeps
  none of it from session to session; a bot that maps keeps its own notes. Levels and areas
  have numbers and no names in the game. The B3313 community's maps, such as
  [b3313-unpacked](https://github.com/b3313-unpacked/b3313-unpacked) and the
  [B3313 wiki's list of areas](https://b3313.fandom.com/wiki/List_of_Areas), name the rooms and
  their exits for people, though not by the game's level and area numbers.

## An example

A bot in Python that follows a player and says where it is when asked:

```python
import json
import socket

PLAYER = "Luigi"

bot = socket.create_connection(("127.0.0.1", 33130))
lines = bot.makefile("r", encoding="utf-8")


def send(request):
    bot.sendall((json.dumps(request) + "\n").encode())


send({"type": "hello"})
print(json.loads(lines.readline()))
send({"type": "follow", "player": PLAYER})
for line in lines:
    message = json.loads(line)
    if message["type"] == "chat" and message["from"] == PLAYER:
        if "where are you" in message["text"].lower():
            send({"type": "look"})
    elif message["type"] == "state":
        send({"type": "say", "text": f"In {message['level']}-{message['area']}."})
    elif message["type"] == "done" and not message["ok"]:
        print(message["words"])
        send({"type": "follow", "player": PLAYER})
```

## Limits

- A bot sees only its own game: other players as that game draws them, and nothing of an area
  Mario is not in but the level's warp nodes. The picture is the game's own, at its 320 by
  240, however large the emulator's window is.
- While a bot holds the controller, a gamepad on that emulator does nothing, and while the bot
  is sending Mario somewhere, the bridge holds it.
- A `warp`, an `exit`, a `teleport`, a `heal`, a `goto`, and a `follow` that cannot keep up
  on foot, move or mend Mario as no player could. The commands `/warp`, `/goto`, `/follow` and
  `/stop` let anyone do some of the same in their own game. A session's host, or its server's
  owner, can turn the warps off, and bots altogether; each player's own program obeys that,
  so it binds those who play with the program as released, and not a program changed to
  ignore it.
- The game goes on while a bot thinks. Nothing here pauses it: a bot that thinks for long
  leaves Mario where he is safe, and has `heal` for when he was not.
- The game runs at 30 frames a second, so `"frames":30` is about a second.
