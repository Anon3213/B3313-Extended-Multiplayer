# Changelog

What each version changed, newest first. Versions of the same protocol play together. A
version that changed it says it does not play with the ones before it, as 0.2.1, 0.3.0, 0.4.1,
0.5.1, 0.6.1 and 0.7.0 do, and every version after it plays with it until the next that says so:
0.1.0 to 0.1.4 join each other's servers, as do 0.2.0 to 0.2.2.

From 0.5.1 on, versions follow [Semantic Versioning](https://semver.org/). What a version
number is about is what players, server owners and bot writers depend on: which versions play
together, the game the panel builds, the bots' API and the MCP tools, the settings files, the
save and progress files, the chat's and the console's commands, and the programs' command
lines. While the first number is 0, only a version that breaks any of those raises the second
number, and every other, one that adds a feature included, raises the third: 0.7.x versions
play together, and the next that does not will be 0.8.0.

## Not yet released

- On a connection whose delay varies, news that arrives late no longer takes back newer news of
  the same kind for a moment: the rules, the game settings, the game played, the timer, the list
  of players and which game runs which object.
- `/goto` and `/follow`, and a bot's, no longer put Mario beside a player whose changed program
  says they are far beyond any level, which could stop the game. Such a player is in no level, as
  they were already not shown.
- A Lua mod that keeps making fields in its shared tables and deleting them no longer runs out of
  room on the server, which after some thousands of deletions took none of its writes any more.
- A player whose connection broke in the moment after they joined, and who was back before the
  server gave them up, has their name again, not "Player" and a number for the whole session.
- A hit, a coin, a touch on an object or an enemy gone, reported by the game at the very moment
  the bridge reads a full list of them, no longer counts twice.
- The server no longer passes on an object that a changed program says is, or moves, far beyond
  any level, which could stop the others' games.
- The server no longer keeps a session's world that no game can use, as a broken save or a changed
  program could give: every game then made its own levels, unlike everyone else's. It says so in
  its log and takes the world of the player in the session longest after that one.

## 0.7.2

Plays with 0.7.0 and 0.7.1, and builds the same multiplayer ROMs as 0.7.1.

- The panel's preferences are saved as it closes even when a save while it ran failed (the file
  held open by another program, say): before, that change was lost after its one message.
- A player's outbound rate in the panel counts only the datagrams the server could send.
- `b3313-server` gives back the port it had the router open when it stops on an error too, not
  only when it is stopped: before, the port stayed open until its lease ran out.
- Chat lines a write to the game's memory failed to show are shown once it can be written again,
  in their order, rather than lost.
- The panel downloads B3313 Recompiled 0.6.0: less input lag from a controller, each stick and
  trigger tuned on its own, button pictures as the controller labels them, menu changes that
  count at once, and the A that closes its menu kept from the game. It plays the same ROMs as
  0.5.0.

## 0.7.1

Plays with 0.7.0. The game patches are new, and the panel builds the multiplayer ROMs again;
B3313 Recompiled 0.5.0, which the panel now downloads, plays only these new ROMs, and its
earlier releases only those of 0.7.0.

- **Game settings, as sm64coopdx's host settings.** A session's host (`/setting`), its server's
  owner (`setting` at the console) and the server's settings file decide whether players push
  each other (`bumping`), how hard a hit throws (`knockback weak`, `normal` or `strong`), whether
  a star keeps a player in the level (`on_star stay`), whether Start pauses anywhere
  (`pause_anywhere`) and whether names show over the players (`nametags`); `/settings` lists
  them, and the panel's **Server settings** has them under **Game settings**. Each player's own
  game plays by them: the game patches are new, and the recompiled game needs a release newer
  than 0.4.0 for them. Versions of before still play with this one, as the game plays alone.
  sm64coopdx's skip intro is left out, as B3313 plays no opening to skip.

- **The chat's line is edited as in sm64coopdx, and Lua mods' commands can be typed in the
  chat.** In the game and the emulator, the line has a cursor and a selection: Left and Right
  (with Ctrl, by word), Home, End, Delete, Ctrl+Backspace and Ctrl+Delete, Shift to select,
  Ctrl+A, and typing over a selection. A Ctrl combination never types its letter. Backspace on
  an empty line no longer closes the chat, and the down arrow past the newest line sent gives
  back what was half typed; 256 lines are kept, not 20. Tab completes command names (the
  bridge's, the server's and the mods'), the options a command's description lists in square
  brackets, and players' names, one at a time. A typed `/name` that is the name of a Lua mod's
  command, and of no command of the bridge's or the server's, goes to the recompiled game; `/help`
  lists the mods' commands, from link version 4 on; the bridge still links the released game's
  version 3, to which it sends no new frame. Copying and pasting are
  not there: no safe clipboard library is among the dependencies.

- **The recompiled game's own menu has every control of a session.** Your name and colors, the
  other players (go to, follow and track them; kick, ban and roles for those who may), the
  games, warps, the session's rules, its timer, and how the chat and the minimap show are in
  the menu that Escape opens there, for the mouse, the keyboard and a controller. What it does is
  said to the server as the commands are, which judges it by your role as before, and the panel
  keeps what you change of the chat and the minimap. The chat's and the minimap's keys are not
  read while that menu is open. It needs a newer B3313 Recompiled than 0.4.0, which is linked as
  before: the link is version 5.

- **The others' health no longer follows their names.** Names show no wedges of the power
  meter any more, in the game and in the player list. The chat's `/health`, the bridge's
  `--no-health` and `B3313_HEALTH`, and the panel's switch for it are gone; a `health` line
  in a saved settings file does nothing. Stars after names, `/timer` and the server's health
  ratings are as they were.

## 0.7.0

It does not play with the versions before it: its servers and players' programs must both be
0.7.0 or newer.

- **Fewer packets on the network.** What a player's program sends in each thirtieth of a
  second now goes in one packet, where each message was a packet of its own, and the server
  puts what it sends a player at once in as few as hold it. A player in a busy level receives
  about a fifth fewer packets, and a game with many moving objects about half as many in each
  direction; the bytes fall a little too. The server's `packets_per_second` setting now counts
  messages, however few packets carry them, so its numbers mean what they did (the panel calls
  it **Messages per player**).
- **Later additions need no new protocol.** Programs now tell each other as they join what
  they can do, and one is never sent what the other cannot read, so a later version can add
  to what is sent and still play with this one.
- **The server shares the recompiled game's mods.** Servers now keep and pass on what each
  sm64coopdx mod shares (its sync tables, and the messages it sends) between the games that run
  the same mod, in one order for everyone, so no game sees a state the others never saw, and
  what mods read of the other players' Mario (his action and speed) to the games that see him.
  A mod's tables hold 128 KB on the server. Two
  rules decide it: `allow_mods` turns the sharing off, and `allow_modwrites = no` lets a game
  write only its own player's part of a mod's tables, and the mod's global table only from the
  game longest in it. The host changes them with `/forbid mods`, `/forbid modwrites` and
  `/allow`, as the other rules; the panel shows them under **Mods** on **Server settings**. The
  panel and `b3313-bridge play --recomp` start the recompiled game with a private link on
  your own PC to pass its mods' data on through; the game's side of it is in B3313
  Recompiled 0.4.0, which the Play page's **Download** or **Update** now gets.
- **The recompiled game's chat looks as sm64coopdx's does.** The player's program now gives
  the recompiled game the session's chat whole, and the game draws it itself: each line in a
  box at the lower left, names in their players' colors, the whole history while you type,
  and popups at the upper right when a player connects, leaves, dies, or comes into your level
  or leaves it, with sm64coopdx's sounds, in Super Mario 64's own lettering read from your
  ROM. It needs B3313 Recompiled 0.4.0; with an older one, and in the emulator,
  the chat is as it was.
- **The recompiled game's list of players and names look as sm64coopdx's do.** Holding D-pad
  down, or Tab, shows the players in a panel in sm64coopdx's style, with the crown and the
  shield before the host's and the moderators' names, and the names over the others' Marios
  are sm64coopdx's, outlined, shrinking with distance, with their health over them. It needs
  B3313 Recompiled 0.4.0 too.
- **A server can offer its mods.** The `mods_folder` setting (**Mods offered** on **Server
  settings**) names a folder of Lua mods, laid out as the game's `lua-mods`, to offer the
  players who lack them: up to 32, 1 MB each and 4 MB in all. As a player joins with the
  recompiled game, the Play page's **Server's mods** asks which to take (or takes all, or none,
  as they choose; `--server-mods` and `B3313_SERVER_MODS` for `b3313-bridge play`). A mod taken
  is checked against what the server listed before it is kept, runs for that session in place
  of the player's own of the same name, and never changes their own mods or saved values. No
  mod is needed to join. The game's side needs B3313 Recompiled 0.4.0 too.
- `/rules` and the console's `status` now say the rules allowed and those turned off as two
  lists, "Allowed: warps, bots and hits. Turned off: mods.", which fits a line of the chat.
- `/goto` and `/follow`, and a bot's `goto` and `follow`, take a player's number from `/list`
  as well as their name, as `/track` does.
- The game modes' clocks show an hour as `1:00:00`, as the timer does.
- `b3313-bridge` says why it refuses a chat line it cannot send, in the panel's words.
- **Crash reports no longer show the server's mods folder.** The panel's crash report left the
  `mods_folder` setting's path in, where it leaves every other path out.

## 0.6.1

0.6.0 was never published: its build stopped at a check of the panel's code that only the
Linux build fails. This is that version with that mended, and with Lua mods in the recompiled
game.

It does not play with the versions before it: its servers and players' programs can tell each
other of new games, so each must be this version or newer.

- **Hide-and-seek plays more like other mods' versions of it.** A game is 3 minutes unless
  the host says otherwise (it was 5). More players seek from the start in a large session:
  two when more than four players are in a level, three when more than ten, the player the
  host names among them. A seeker's punch or kick that lands on a hider finds them, as a
  touch does. A hider who dies seeks from then on, but their first death in a game is
  forgiven, and they are told so.
- **A race to one star after another.** `/race many` (the console's `race many`) draws a new
  star each time one is collected, never one already won in that race, and counts each
  player's stars. When time is up, or no star known is left, the most stars wins, and a tie
  is shared. Each star is hinted at from when it was drawn: its level at once, its area two
  minutes later, and how near the racers are every two minutes after that. `/race` without
  `many` is as before.
- **A hunt.** The host types `/hunt` (the console's `hunt`): a few players run and collect
  stars together while everyone else, in orange, hunts them. Hunters wait out a ten-second
  head start; each death of a runner's, and each hunter's punch or kick that lands, costs a
  life (a death within ten seconds of a hit is that hit's, and costs no second one), and a
  runner with none left is caught and hunts. The runners win with the stars asked for (3
  unless said), the hunters when every runner is caught or time is up (20 minutes unless
  said); of stars the server had not seen when the hunt began, one counts in each area.
  `/hunt Luigi, Peach 2 runners 5 stars 0 lives 30m` names runners and changes each setting.
  Warps are off, but a hunter may `/goto` a runner, held still five seconds after.
- **"Where am I?"** The host types `/whereami` (the console's `whereami`) while standing in a
  place some player's warp has reached: each round takes everyone to another such place for
  15 seconds' look, then back to where the host stood, and the first three to find their way
  there score 3, 2 and 1 points. The chat hints at the level at half time.
  `/whereami 5 rounds 20s 6m` changes the rounds (3 unless said), the time to look and the
  time to seek (4 minutes unless said). Warps are off but for the game's own trips. The
  server keeps the places with its stars, in `stars-<version>.txt`, which a server of before
  this version cannot read.
- **A timer, and everyone's stars.** A session's timer starts as its first player joins, and
  each game shows it in the player's own row of the player list, after their name, with the
  stars they collected since it was last reset: "Mario 3* 12:34". The others' names end with
  their stars once they have one, as "Luigi 6/8 2*". The host types `/timer start`,
  `/timer stop` or `/timer reset` (the console's `timer start`, `timer stop`, `timer reset`),
  and anyone `/timer` to hear the time and everyone's stars. A star counts once for each
  player who collects it while the timer runs, even one their save had, and stays theirs if
  they leave and come back. `/timer hide` and `/timer show` in the chat hide and show it in
  one's own game, the panel's Preferences page has it as a switch, and `b3313-bridge play`
  takes `--no-timer` or `B3313_TIMER=off`.
- **Tag.** The host types `/tag` (the console's `tag`): one player is it, in orange, and
  passes it on by touching another player or landing a punch or kick on them; the player
  tagged can't tag straight back for three seconds. Whoever is it waits out a ten-second head
  start. When time is up (3 minutes unless said), whoever was it the longest in all loses.
  Whoever is it and stays out of a level for ten seconds has it passed on, and anyone else's
  time out of a level beyond 30 seconds counts as time it. A player who leaves is still
  counted, and one who comes back under the same name takes up their time again.
  `/tag Luigi 5m` names who is it first and the length. Warps are off.
- In every game, a player who loses their connection and comes back keeps their side and
  score, also with no name of their own, or with their program started anew under the name
  they had; and their deaths go on being counted across joining again.
- **Hits between players can be turned off.** The setting `allow_hits = no` (**Hits between
  players** on the panel's Server settings page) turns them off from the start, and the
  host's `/forbid hits` and `/allow hits` (the console's `forbid hits`, `allow hits`) change
  it during a session. The server itself refuses the hits, so no player's program can get
  around it, but for those a game being played counts: a hunter's on a runner, a seeker's on
  a hider, and a hit of whoever is it in tag. Players still bump into each other.
- **B3313's green, orange, purple and white coins go for everyone** when one player collects
  one, as yellow coins do. Before, they stayed in the others' games, to be collected again
  there. What such a coin does, healing, hurting or anything else, is still only for whoever
  collected it, and it adds no coins to the others' counts.
- **The others' health is shown after their names**, as "Luigi 6/8", eight being full: a
  long name is cut short to make room. `/health` in the chat hides and shows it, the panel's
  Preferences page has it as a switch, and `b3313-bridge play` takes `--no-health` or
  `B3313_HEALTH=off`.
- **The game can be played in a recompiled program in place of the emulator**, B3313
  Recompiled, released apart from this program. On Windows, **Download** under **Recompiled
  game** on the Play page fetches its release, refuses any file but that one, and chooses
  it. **Cancel** beside it stops the download and leaves the game chosen as it was (pressed
  while the release is being unpacked, it lets that finish, and says so), and closing the
  panel during a download asks first and stops it. A download that stalls ends after a
  minute at under 1 KB a second, or 30 seconds without reaching GitHub. **Choose…** there,
  or `b3313-bridge play --recomp <program>` (`B3313_RECOMP`), takes one built by hand, by a
  full path or one from the current folder, and a download never replaces a program chosen
  by hand. When a newer version of this program pins a newer release, **Update to B3313
  Recompiled …** downloads it and plays it in place of the one chosen, with your saves and
  settings from the release you played last (or else each file from the release where it is
  newest); a file that could not be copied over is said, and the release is unpacked again
  at the next try, which copies again what you changed since. The release it downloads,
  B3313 Recompiled 0.3.0, plays all three versions of B3313, each only as the multiplayer
  ROM this version builds; were a release not to play one, **Download** would be turned off
  for it, its tip saying why, and Join refused before anything starts. Where one of B3313's
  own traps stops the game, as its crashing 1-up does, the emulator freezes and the
  recompiled program closes. Since its release 0.3.0 it runs Lua mods written for sm64coopdx,
  from a `lua-mods` folder beside it that **Mods…** on the Play page makes and opens. A mod
  changes your own game alone: nothing it adds is sent to the other players, who may play in
  the emulator, without mods, or with mods of their own. Its saves are copied aside before each join like the emulator's, from `%LOCALAPPDATA%\B3313Recompiled\saves` for one
  built without `portable.txt`. Its players and the emulator's play together. A bot can't
  take its picture, and it can't join a server that keeps the save its players play. A
  program that refuses the ROM is reported in its own words.
- **The panel joins its own server in one click.** While it runs a server, the Play page has
  **This PC's server**, which fills in that server's address on this PC, its key, its
  password and its host password.
- The command line's bridge says "Started the game" when it starts one, no longer naming
  RetroArch, which it may not be.

- **Hits that come while your game is paused, or while a dialog holds Mario, are let go**
  when it goes on, where they all landed at once, the kicks of a whole string of them
  together. Only the player whose punch began a combo lands its next swings through the
  flinch it gives, where anyone's did, and a punch that lands through it no longer begins the
  combo's time again, so a string of punches lets Mario go. The game changed for this, so
  the panel builds it again from your ROM.
- **A star claimed away from where it is no longer moves it** in the list of stars the server
  keeps, so a race or a hunt for that star still counts it where it really is.
- **The list of stars a server keeps can no longer be filled up for good.** Once full, a new
  star takes the place of the one seen longest ago that nobody collected. The server owner's
  new `reset stars` (`a2ae reset stars` for one version) empties the list of stars and places
  alone, keeping the shared progress and the session.
- **Emptying a stopped server's kept progress on the panel forgets its stars too**, as the
  console's `reset` does: before, the record of the stars collected there stayed behind.
- **Fixed: a server's save that could not be written once stopped being kept.** It is now
  tried again every few seconds, and the log says when it fails, once a minute while it
  lasts, and when it is saved again. Before, a server that keeps the save its players play
  stopped asking for it, so players coming back were refused. The stars kept beside it are
  saved the same way. The last try, as the server stops or the save's session ends, always
  says when it fails, as what it did not write is lost.
- **A `reset` whose save cannot be emptied changes nothing**: the session plays on, and the
  log says why, for `reset` to be tried again. Before, the session ended and the next read the
  old save back, under its old number for a server that keeps the save its players play.
- **A ban of an IPv6 address keeps out its network of 64 bits**, from any address of which one
  machine can join; `bans` shows the network, and `unban` with any address of it lifts the
  ban. The ban file is written as before. Shared progress and coins are limited for that
  network as one player too.
- **A host's or moderator's `/ban` no longer reaches other versions' sessions:** it is refused,
  and they are told, when a player of another version plays from that address, or lost their
  connection from it and may still come back. `/kick` works as before, and the server owner
  can still ban the address.
- **Wrong passwords lock an address out less readily.** Five wrong passwords close together
  still keep that address out for a minute, but typos a minute apart, or before someone there
  joins with the right one, no longer count toward it, and a player kept out is told the
  password was refused instead of hearing nothing: that it is wrong, or was tried wrong too
  often from their network just now, and to wait a minute if it is right.
- **Fixed: a host password with a letter outside plain ASCII, or of more than 64 characters,
  kept its player from being listed at all.** The server now lists them without the host's
  role, as with a wrong password, and the panel and `b3313-bridge` refuse such a password
  before the game is started, in words that say what it may hold: up to 64 letters, digits,
  punctuation and spaces.
- **Fixed: a warp now and then stopped the game, or left it between areas.** A `/warp`,
  `/goto` or `/follow`, a game's trip or a bot's warp that came as a frame began could put
  Mario in the area he was leaving, at a place only the other area has: the emulator froze or
  the recompiled program closed, about once in a dozen warps between some areas, and where
  that area had such a place too, the game stood still there for good.
- **Fixed: `/end game` ended the session.** A chat command that takes nothing, such as `/end`,
  `/list` or `/endgame`, now refuses words after it, as the console does, and `/end` with
  words after it points to `/endgame`.
- **Fixed: a changed program could get past the server's limit on jumps** by stepping through
  many made-up places, or by skipping its packets' numbers ahead, before landing far off.
- **Fixed: the server owner's `say` to a version nobody plays did nothing and said nothing.**
  It now says nobody is playing that version, as the owner's other commands do.
- **Security:** the host password the panel and `b3313-bridge host` make up for a server
  hosted without one, and the server's cookies and handshake salt, now come from the system's
  random numbers, the cookies made with HMAC-BLAKE2s. Nothing changed on the network.
- The server's log says a player whose program will join again "lost their connection", as
  the chat does, instead of that they left or timed out.
- **Joining again after the connection drops gives up less easily.** A session that is full
  for the moment, most often with your own place not yet freed, is tried again until there
  is room, and the game tells you so once. A game the emulator is loading again meanwhile is
  looked for rather than taken for closed. A moment without a network no longer makes the
  bridge join again by itself. A refusal of the password or of the version that anyone could
  have sent from the server's address is believed only once the server's own answer does not
  say otherwise; one the server means still ends joining again at once, so a password the
  server's owner changed does not lock your address out by being tried again and again.
- A game paused, or behind the emulator's menu, for a long time is looked for elsewhere in the
  emulator's memory less and less often, at most once a minute; once the game is seen loaded
  again elsewhere, it is found a second later. A game reset while the server is away is no
  longer looked for elsewhere while it runs where it was.
- **A game reset as another version of B3313** ends the session at once, with nothing of the
  session written into it.
- **Coins you collect while the server is away all count** once it is back, not only the last
  sixteen.
- **Players stay smooth after the sender's program was held up**: they were drawn jerkily for
  about two seconds after.
- **Your emulator hotkeys on Escape do nothing while you can type the chat in the game**, as
  those on typing keys already did, but for the one that closes the emulator, which takes two
  presses: Escape closes a line of chat, and a menu or pause on it acted on the same press.
- **Each game's save copies are kept in a folder of their own** under `save-backups`, named
  after its ROM, and the recompiled game's in `B3313 Recompiled`, 30 of each. Kept together,
  joining with one version after another copied each save again every time, and 30 joins of
  one version pushed out the copies of the others. Copies made before stay where they were.
- **`b3313-bridge play` refuses a chat or map key it cannot use**, as `--chat-key F2`, where it
  turned the chat's key off unsaid, and names the option or variable it came from; `off`
  still turns it off. `B3313_PASSWORD`, `B3313_HOST_PASSWORD` and `B3313_SERVER_KEY` set but
  empty no longer override the panel's saved ones, and a path that is not Unicode no longer
  stops the program.
- **Bot games keep their saves in the panel's folder** (`bot-games\saves`), no longer among
  your own emulator's saves; the Bots page says so with the rest. Their saves from before stay
  where they were, and a bot game begins with a save of its own again. A bot game that did
  not start is said once, not again at each change to the list of players.
- **A game joined takes far less of the program's memory**: its session kept the whole ROM,
  50 to 96 MB, for as long as it ran, so eight bot games held most of a gigabyte. A bot game's
  copy of the ROM cut short by the panel closing no longer stays in use.
- **Stopping bot games closes only their own emulators.** Before, a RetroArch that had come to
  have the same process number, your own game's even, could be closed in their place.
- **Security, for bots:** a bot could give a command only the host or a moderator may, as
  `/end`, by putting a character the chat cannot carry, or a space, before its slash. The
  line is now judged as the server will read it. Every such command is refused to a bot,
  the games' `/hide`, `/race`, `/hunt`, `/whereami`, `/tag`, `/endgame` and `/timer start`
  among them.
- **A model playing through `b3313-bridge mcp` is no longer told the names of players it
  does not hear** in the bridge's refusals and in what Mario is doing, nor of a player who
  has left the level since it last looked. A player whose name is one or two letters no
  longer turns other words into numbers.
- **A bot may not `heal` during a hunt or hide-and-seek**, which count deaths. While a game
  holds warps off, a warp is refused with "Warps are off until the game ends."
- **Bots:** an error the bridge sends as it closes the connection says `"closing":true`, and
  any other `"closing":false`. A request sent before `hello` is refused at once, not when the
  bot says hello. A bot that sends a flood of requests, or asks to `watch` at a period of
  years, no longer holds up or stops its player's game. A picture is refused while much of
  what the bot was sent is unread, and, refused because the screen is black, says to ask
  again. A `follow` of a player who is gone before Mario sets off gives up in time, and a
  follower that comes to another area than the one the player left by warps after them.
- A reading of the game for a bot, the minimap or `/follow` that meets a pointer the game left
  half made, as between two areas, now finds nothing there, and no longer interrupts the
  player's session. A bot's `heal` and a warp no longer undo a change the game made to the
  rest of the memory they write at the same moment. A bot or a game that lets go of the
  controller at the wrong instant no longer, rarely, leaves it held for many minutes.
- `/track` no longer says `/goto` takes you to the player tracked without saying that only
  works while warps are on.
- **The panel's text fields edit by words and can undo.** Ctrl with the arrows, Backspace or
  Delete moves or deletes a word at a time, a double click selects a word and a triple click
  everything, and Ctrl+Z undoes what was typed a word at a time (Ctrl+Y or Ctrl+Shift+Z does
  it again), up to a hundred steps.
- **Ctrl+Z does what the Undo of the message at the corner does**, as after clearing the log
  or a ban, unless you are typing in a field, where it undoes the typing.
- **Colors easier to read:** the faint text of every color scheme, and the green, yellow and
  red of the light schemes and of a few dark ones, are darker or lighter against their
  backgrounds.
- **A report the panel saves keeps back more.** Players' names no longer reach it from what
  the panel showed or noted, nor server names from the servers you saved; and the recompiled
  game's folder is given, as every file setting is, by its file name alone. Old minidumps
  left without their report are cleared with the old reports, and a crash while the panel
  was taking a stack trace no longer leaves it hanging.
- **Times in the panel's log are when each line was logged**, by the clock as it was then,
  not counted on from when the panel opened, so a change of the clock or a long sleep no
  longer shifts them.
- **A newer panel's preferences survive an older one.** Settings the panel does not know are
  written back as they were when it saves, those of a saved server with that server, so going
  back a version and forward again loses nothing. The panel writes them once changes pause,
  not at every step of a column dragged or the interface resized.
- The panel no longer keeps the orange a game dresses a seeker, a hunter or whoever is it in
  as the player's own colors, nor the colors the server gives by number to a player who never
  chose, also when they joined again under another number: only colors chosen on the Play
  page or by `/color`, orange among them when no game is played.
- The server's chat on the Players page is kept when the server is restarted, with a line
  saying where it restarted.
- Server settings that could not be saved are kept in the Log and the recent messages, as
  other problems are.
- Closing the panel names the bot games it closes, and closes them before the window goes,
  without the window standing still meanwhile. Another click on the close button meanwhile
  waits for them too, for up to 30 seconds, where it closed the window at once and left the
  window standing still while they closed. While it waits, Join, Start server, Start bot
  games and Download are off, as what they started would be closed unasked, and a preference
  changed meanwhile is kept.
- On Linux, the panel no longer waits on GNOME's settings each time the desktop's appearance
  or its own preferences change, and follows the desktop's high contrast being turned on or
  off within a few seconds.
- The panel is built with serde_json 1.0.157, for two advisories against the version before
  (RUSTSEC-2026-0649 and RUSTSEC-2026-0650), about JSON read through its raw values. The
  panel reads no JSON from the network itself; the library comes with its window toolkit.

## 0.5.2

It plays with 0.5.1. The `/ping` change is the server's alone: a 0.5.1 player sees it on a
server of this version.

- **`/ping` is told to everyone in the session.** Players in your level see the ring on their
  minimaps as before; players in other levels, who could not see it and were told nothing,
  now read in the chat which level and area you pinged in. You can ping with nobody else in
  your level.
- **Fixed, for a model playing through `b3313-bridge mcp`:** a warp, walk or follow that the
  model's program withdrew in the instant after sending it, before the bridge had said it
  took the order, left Mario on his way with nobody waiting for him. He is stopped now, as
  for a call withdrawn later.

## 0.5.1

0.5.0 was never published: its build stopped at a check of the panel's dependencies, one of
which its author had withdrawn that day. This is that version with the dependency updated.

**It does not play with the versions before it:** everyone, players and server owners, needs
this version. An older program is told the server is newer and to update. The game changed,
so the panel builds it again from your ROM.

- **The list of players held up with the D-pad shows only players with a name:** a hider in
  a seeker's own area no longer shows there as a row with no name, so seekers cannot count
  the hiders, and the rows below close up.
- **A model's screenshots keep names back without the names blinking:** the game now says
  where it drew each name, and the bridge blanks those places in the picture, with the list
  of players too while it is held up. Before, the game drew numbers for names while the
  picture was taken, which whoever watched that game saw blink. A game built by an earlier
  version still gets numbers that way.
- **Names go over the six players nearest you** that are on screen. Before, with more than
  six in view, they went over the six with the lowest player numbers, wherever they stood.
- **Your round trip to the server in the list of players:** holding down on the D-pad shows
  it in your own row, in milliseconds. The others' are not shown: only each player's own
  program knows theirs.
- **Punch, punch, kick lands on another player.** A punch now makes them flinch, a short way
  back and still in reach, and costs no health; the kick that ends the combo knocks them
  back and costs a wedge, as a kick or a trip always did. Before, the first punch sent them
  out of reach, so the rest of the combo missed. A lone punch no longer costs health.
- **Star doors open for other players going through them,** as ordinary doors already did.
  One looking about in first person right beside a star door opens it for the others too.
- **A player riding a tilting platform is drawn on it** where they stand, tilt and all; before,
  only its turning was followed, and they were drawn a little off it.

- **If your connection drops and your game joins again within two minutes, you come back as
  yourself:** with your name, and still the host or a moderator if you were, even if your
  internet address changed. Nobody else can take your name or the host's role meanwhile,
  even with the host password.
- **If your game or the panel was started again,** you get your name back by joining from
  the same internet connection. You are the host again only with the host password, and a
  moderator needs to be made one again.
- **When the host leaves, or is not back within two minutes, the host's role passes** to the
  player longest in the session who joined with the host password. A server's owner can
  still hand it on at once with `host <player>`.
- **Hide-and-seek.** The host types `/hide`, with a player to seek first, a hiding time such
  as `45s` and a length such as `8m` if wanted; a server's owner types `hide` in the console.
  One player seeks and the rest hide. Seekers wear orange and are held still while the others
  hide, then find a hider by touching them, and whoever is found seeks too. The seekers win
  when everyone is found; whoever still hides when the time runs out wins. `/endgame` ends
  it early. While a game runs a seeker sees no hider's name, mark on the minimap or
  `/track`, warps are off for everyone and come back as the host had them, and a hider
  cannot `/ping`.
- **A race to one star.** The host types `/race`, with a length such as `15m` if wanted (2
  to 30 minutes, 10 unless said); a server's owner types `race` in the console. Everyone
  races for the same star, told only by hints in the chat that say more as time goes on:
  first its level, then its area, then whether anyone is near. The first to collect it
  wins. `/race new` is for a star nobody has collected yet, which may be out of reach.
  Warps are off while a race runs, and `/endgame` ends it early. For it the server now
  remembers the stars its players collect and see, in `stars-<version>.txt` beside the
  shared progress, which `reset` empties: stars collected before this version are not known
  to it until someone collects them again.
- **`/ping`** (or `/mark`) marks where your Mario is on the minimap of everyone in your
  level for five seconds, as a growing ring in your color, and tells them in the chat. Once
  every five seconds.
- **A host can turn warps and bots off for a session.** `/forbid warps` refuses `/warp`,
  `/goto`, `/follow` and bots' warps for everyone, and stops any under way; `/forbid bots`
  lets no bot connect, lets go one that plays, and closes bot games. `/allow warps` and
  `/allow bots` bring them back, and `/rules` tells anyone what is allowed. A server's owner
  can set both from the start with `allow_warps` and `allow_bots` (**Server settings** in
  the panel), or type `forbid <rule>` and `allow <rule>` in the console. Each player's own
  program keeps these rules, so they hold for everyone who runs this program as released;
  a changed one could ignore them.
- **Enemies run by other players move smoothly when many players are in one area.** The
  server tells each game of every such enemy about ten times a second, where with eight or
  more players it could fall to two to four. A server then sends more: with sixteen players
  and many enemies moving at once, over a megabyte a second in all.
- **Security:** someone who recorded a player joining could send that recording from
  elsewhere to take up places in a session, with no password. That no longer works.
- **Banning an address** also drops the name and role kept for anyone whose connection
  dropped there.

- **Closing the game and loading it again no longer ends your session.** If you close the
  game in RetroArch and load it again while in a session, it is found again and you are
  back in, the others seeing you away meanwhile. Loading another version of B3313 ends the
  session and says so; no game for two minutes ends it as "The game closed."
- **`/track <player>`** (a name, or a number from `/list`) marks one player out on the
  minimap: ringed, or an arrow at its edge pointing the way to them, and the chat says which
  level and area they are in whenever that changes. `/track` alone, or the same player
  again, stops it. Like `/map`, your own game carries it out.
- The minimap keeps each player in their own color. With more than ten colors on the map,
  some players were drawn in another player's color; the rest are now gray.
- **A bot can ask for the game's picture as a JPEG** (`"format":"jpeg"`, with a `quality`;
  `BOTS.md` has it), and a model playing through `b3313-bridge mcp` is sent one when the PNG
  is too large: a busy screenshot now reaches it at full size and in all its colors, where it
  was shrunk or cut to fewer colors.
- **Save a report**, on the Play page under the session's state, saves what the panel and
  your session did lately, with each level and area you came to, to a file in the panel's
  `reports` folder and shows it there, to send with a problem you saw. It keeps back what a crash report does: IP addresses, server
  names, players' names, the chat and passwords. Nothing is sent anywhere; the file is yours
  to pass on.
- The Play page's **Remember the password for this server** now says what the padlock on a
  recent server means: that its password is saved on this PC, not that the server has one.

## 0.4.11

It plays with 0.4.1 to 0.4.10, in both directions, but for one thing: a server set to keep
the save its players play (below) takes only this version and later, and tells an older one
to update. The game did not change. Only a server of this version has what follows.

- **Every version of B3313 on one server at once.** A server has a session for each version
  of the game, where it had one session whose first player decided the version and kept
  players of the others out. You join the session for your game, with its own players, player
  numbers, host and chat, and never see those of another version. The player limit is each
  session's.
- **A server's owner chooses what becomes of shared progress**, under **Shared progress** on
  the panel's **Server settings**, or with `progress` for `b3313-server`:
  - **Forgotten when the server stops** (`forget`), as it always was, and still unless you
    choose another.
  - **Kept by the server** (`keep`): what each version's players collect together is also
    kept in a file beside the server's key, and given to that version's players again after
    the server stops and starts.
  - **The server's own save** (`own`): the save played is the server's, and players' own
    saves are never opened. Each player's game is started with a save of the server's that
    begins empty and is filled in as they join, and is closed when they leave. For a public
    server, so that a visitor's save is left as it was.
- **Joining a server that keeps its own save.** The panel and `b3313-bridge play` ask the
  server before they start the game, start it with the server's save, say so, and close the
  game when the session is over. A game already running is not joined with there: you are
  asked to close it first. A wrong password or an unreachable server is now said before the
  game starts, not after.
- **The server's owner can empty shared progress**: `reset` at the console or in the panel's
  Server chat, or **Empty shared progress…** on **Server settings**. It ends the session for
  whoever is in it, who can join again at once. Where players play their own saves it takes
  nothing from them; where the save is the server's, everyone starts from nothing.
- **The server owner's commands say which session they mean** by the version's word before
  them, as `a2ae kick 3` or `v102h3 list`; the words are `a2ae`, `v102h3` and `v102h3ua`.
  Without one, `list`, `status`, `say` and `reset` are for every session, and a command that
  names a player asks for the word only while players of several versions are there. Lines of
  the log about a session begin with its word, as `a2ae: Player 3 joined`.
- **A host's `/end` ends their own session.** The server stops with it only if nobody is
  playing in another session, which on a server with one version in play is as it was. The
  owner's `end` stops the server, and `a2ae end` ends that one session.
- A session everyone has left no longer loses its progress when a player of another version
  joins the server: each version's is its own.
- `b3313-loadtest --game <number>` has its simulated players say a version, to try a
  server's sessions; they ask a server which save it wants played, as a player's program does.
- The library the encrypted handshake is built on, `snow`, is its newest release, 0.10.3,
  after a flaw was reported in the one before (RUSTSEC-2026-0626). These programs were not
  open to it, as they never use a handshake again once it has failed. Programs of before
  and after join each other all the same.

## 0.4.10

It plays with 0.4.1 to 0.4.9: what the programs tell each other did not change, and nor did
the game.

- **A model is not told the names of players it does not hear.** A name is its player's to
  choose, so it was 16 characters anyone could put before a model. `b3313-bridge mcp` now
  tells it those players by number, as "player 3", and takes the number where it asks for
  one. In its screenshots the game draws the number over their Mario: the bridge has the game
  draw numbers for a few frames while the picture is taken, so whoever watches that game sees
  the others' names blink to numbers, and the screenshot comes a tenth of a second later.
  With `--hear everyone`, or with nobody in the session it does not hear, nothing changes.
  A bot of your own asks for the same with `"names":false`, or a list of names, in `picture`.
- **The others are told when a bot plays.** When a bot connects to a player's game, the chat
  says so for everyone, as that player's line: "A bot is playing my game now." At most once
  in five minutes.

## 0.4.9

It plays with 0.4.1 to 0.4.8: what the programs tell each other did not change, and nor did
the game.

- **A model does not read in its pictures the chat it is not told.** The game draws the chat
  on its screen, so a model set to hear only its own player could still read others' lines in
  a screenshot. Now each row of the chat is blanked in the picture but the lines of those the
  model hears: set to hear Luigi and Peach, it sees theirs and a black bar over anyone
  else's. For a second after a line arrives all of the chat is blanked, as the picture may be
  of the moment before. A bot of your own asks for the same with `"chat":false`, or with a
  list of names, as `"chat":["Luigi","Peach"]`.
- **A bot is refused the host's and the moderators' commands**, `/kick`, `/ban`, `/unban`,
  `/mod`, `/unmod`, `/host` and `/end`, whoever's game it plays. A bot may play the host's own
  game, and what it says may be what someone else asked of it.
- BOTS.md and the panel's Bots page say what a model is sent, the game's pictures, players'
  names and the chat it hears, and that its use is paid for.

## 0.4.8

It plays with 0.4.1 to 0.4.7: what the programs tell each other did not change, and nor did
the game.

- **A model hears only its own player's chat, unless you say otherwise.** Anyone in a session
  can type to a bot, and a model that can reach your files could be asked for them by a
  stranger. `b3313-bridge mcp` now tells the model what its own player says and nothing of
  what others say, only that they spoke; `--hear` names other players, or `everyone`. The
  panel's Bots page has the switch, **Claude hears every player**, off unless you turn it on.
  Until now it was told every line. BOTS.md says how to run a model safely.
- A model is no longer told its own lines as they come back in the chat.

## 0.4.7

There is no 0.4.6 to download: this is it. A crate the programs are built with was withdrawn
by its authors as 0.4.6 was tagged, the checks that run before a release refused it, and
nothing was built. 0.4.7 is 0.4.6 with the version of that crate that replaced it (sha2
0.11.3), and a tag once pushed is never moved, so the number went on.

It plays with 0.4.1 to 0.4.5: what the programs tell each other did not change, and nor did
the game. All of it is for bots, and for a bot that maps B3313 most of all.

- **A model can play with no program written.** `b3313-bridge mcp` is an MCP server: Claude
  Code, Claude Desktop or another MCP client starts it, and the model gets the game as tools.
  A tool that sends Mario somewhere returns once he is there, every result ends with where
  Mario is now, and what was said in the chat meanwhile is added to it. The panel's Bots page
  shows the one command that sets it up in Claude Code, and copies it or the entry for Claude
  Desktop; BOTS.md has the rest.
- **The panel:** Page Up, Page Down, Home and End scroll the page in view from wherever the
  focus is; until now only the mouse wheel did. The sidebar says "Server stopped", not
  "Stopped", which on the Play page read as the game's; and the Players page has its Start
  server button at the corner, where the other pages have theirs.
- **Paintings are on the map.** `map` now says what each exit of Mario's area is, a door, a
  warp such as a pipe or a painting, or a place he only arrives at, and where it is and lies
  from him. Until now a painting's exit had no place and had to be found by walking into it.
  It also lists the floors that carry Mario to another area as he steps on them.
- **`exit` takes one of an area's exits as the game would**, to the very node the door or the
  painting names, and says where Mario came out.
- **`objects` lists what is in the area**, nearest first: doors, warps, stars, signs, poles
  and more, each with where it lies from Mario and, for a door or a warp, the exit it is.
- **`picture` is the game's picture**, read from the game's memory: no window is captured, so
  it is the same behind other windows and at any window size.
- **`teleport`** puts Mario at a point of his area, or in front of an object or an exit, and
  only over a floor he can live on; **`heal`** fills his health; **`press`** holds the
  controller through several steps in turn and says when the last is over; **`help`** lists
  the requests.
- **`look` tells more:** the floor under Mario and whether it is lava or a death plane, what
  group his action is in, why the game is not playing when it is not, and where each other
  player lies from him.
- Requests the bridge refuses name what it does take: an unknown request is answered with the
  requests there are, an unknown kind of object with the kinds.
- This is version 2 of the bot API. Nothing was taken from version 1: a bot written for it
  plays on as it did.

## 0.4.5

It plays with 0.4.1 to 0.4.4: what the programs tell each other did not change. The game did,
so the panel builds it again by itself the next time you play.

- **Enemies move as their owner's do.** An enemy with more than one animation, such as a
  Chuckya or a Bully, kept playing whatever it started with in every game but the one running
  it; each now plays the animation and frame its owner's game does.
- **Each player's Mario wears their own colors** in every case: one could be drawn for a moment
  in the colors of a player who had just left, or the local Mario in another's.
- **Coins are not lost when your game joins again.** Coins you collected as the server went
  silent, and while your game played on alone, now reach the others when it is back.
- **Still enemies stay in every game.** In a busy area, enemies standing still could vanish
  from the other games after a few seconds and not come back.
- **Bots:** a bot hears every line of the chat, not only those said as it last looked, and
  none from before it connected; what it asks while the game is reset is answered once the game
  is back; and a program that connects to the bot port and says nothing for ten seconds is
  closed, so it cannot keep a real bot out.
- `/follow` and `/goto` keep going after the same player when the server restarts and
  everyone joins again with new numbers. `/warp` and the others are refused while your game is
  paused, instead of warping with the pause menu still up or choosing in it, and an order given
  at the title screen presses through its menus as it should, and stops if you pause on the way.
- **Less memory:** joining while your game is paused, behind RetroArch's menu or in the
  background no longer makes the bridge search all of the emulator's memory, which left
  RetroArch holding 1.5 GB more for as long as it ran. A game Windows has set aside while it ran
  long is still found.
- A punch landed just as its puncher left is no longer counted as coming from whoever joins
  next in their place.
- **Warps no longer stop the game.** A warp into an area with no painting's way in could
  arrive by one of the level's ways out, which stopped the game; and `/goto`, `/follow` and
  bots no longer go after a player whose game says it is somewhere a warp may not go.
- **Shared progress:** leaving and joining again, or joining twice from one address, no longer
  gives a player a fresh allowance of stars, keys and switches to share; and a new save file
  given only stars by the session is marked as used, so the file select no longer shows it as
  new.
- **Names:** a name that reads as a player's number or an address, such as `5`, `Player 7` or
  `10.0.0.1`, is no longer given, as commands would take it for one; a player the server named for saying
  nothing can no longer take the name of someone whose game went quiet.
- **The server** keeps a ban typed just before `restart`, writes its ban file whole so that a
  crash cannot leave it empty, counts a jump made by stepping through another area, and stops
  waiting on a router that answers slowly.
- **Your passwords stay with their server.** A server's passwords the panel filled in are
  emptied when you type another server's address, so they are never sent to it or saved under
  its name; and turning **Remember the password** off forgets them at once.
- **You stay host of your own server** after Stop and Start, after a restart that could not
  start at once, and when you join it with your own invite.
- **The chat:** keys that type an accent, such as ' and " on US-International, now type it;
  the chat opens with its key on a layout of another alphabet, such as Russian; the `/` key of
  Brazilian keyboards types; and messages your system gives in another language, such as why
  a session ended, are cut into rows right in the game's chat.
- A minimap left on screen by a bridge that was closed is hidden when the next session starts
  with the minimap off.
- **The panel** keeps a crash report whole when two parts of it fail at once, no longer
  writes its settings file for every letter typed in the invite name, offers bot games only
  once you are in the session, has them join your server by its key, restarts nothing if the
  server stopped while you were asked, and Undo after resetting the preferences no longer
  undoes what you changed since. On a PC with a public address it no longer asks a router to
  open the port, as `b3313-server` never did, and says players anywhere can join.
- **`b3313-bridge play`** uses the password the panel remembered for a server given by its
  address, and `B3313_CHAT_HOVER=off` and `B3313_MINIMAP=on` now override the panel's setting.
- Joining again with a mistyped password no longer makes a new save backup each time, which
  pushed out the older ones.
- **`/warp` no longer stops the game in areas whose painting's way in has nothing behind
  it,** such as areas 6 and 11 of level 6 on the A2 Anniversary Edition: the bridge now knows,
  before it warps, which of an area's ways in Mario can arrive by, and takes one of those.
- **Warps that would stop the game are refused,** by the version of B3313: `/warp 11` on
  the A2 Anniversary Edition and `/warp 14` on the 1.0.2 versions, where starting that level
  stops the game (`/goto` and `/follow` do not start it either: it is reached by its
  painting), and the areas found to stop a version as Mario arrives: 8-7 on every version,
  15-7 on 1.0.2 hotfix 3, and 17-11 and 30-10 on the 1.0.2 versions.
- A warp that lands on a level's act selector, or on a text box, presses through it by itself
  after a few seconds, so a bot game sent after its player no longer waits there for someone.
- **Joining again works where it did not:** on Linux, a server gone for a moment ended the
  session at once instead of being waited for; and over a slow connection, such as a
  satellite's, a game that had joined could never join again, as each try was given a second.
- **Loading a save state in a session** no longer leaves your game making its levels unlike
  everyone else's: the bridge puts the session's world back.
- If the connection is lost while you have the chat scrolled back, the chat shows that and the
  time left, not the old lines.
- When the game cannot be found, joining says why in plain words: the game is paused, has not
  started, or the emulator runs another ROM.
- **In the game:** an enemy that pushes Mario away from itself, as Koopa the Quick does while
  he races, no longer pushes your Mario for where another player stands; a player who has just
  appeared is no longer drawn for a frame in an animation left from someone else; a reset in
  the middle of a level's loading no longer leaves the game on its own world for the rest of
  the session; and large chat text ends before the minimap instead of running under it.
- **Bots:** a bot that disconnects right after its last request lets go of the controller and
  ends what it sent Mario to do, and leaves what you typed in the chat going, which a request
  it sent as it left no longer replaces; `warp`, `goto`,
  `follow` and `stop` let go of a controller the bot held; an empty player name is refused;
  time the game is paused no longer counts against a walk or a warp; and a bot game whose port
  cannot be opened is closed and says so. `BOTS.md` says all of it, and what a bot must do at
  an act selector.
- **The server holds up better against misuse:** packets sent under made-up addresses can no
  longer fill its table of newcomers and keep players from joining; a player cannot make it
  send everyone the player list many times a second by changing colors; coins, like other
  progress, are allowed by address, so joining again gives no fresh allowance; it keeps up
  with a flood instead of resting between batches; and on IPv6 one machine's whole network
  counts as one sender, for its share of the server's attention and for the lockout after
  wrong passwords.
- **`b3313-server`** no longer stops when its console can no longer be written to; closing
  its terminal on Linux ends the session properly, as Ctrl+C does, unless it was started under
  `nohup`; `restart` asks the router again after it refused, and no longer leaves a port open
  that the settings no longer ask for; a key file left half written by a crash no longer blocks
  every later start; and an address only a private IPv6 network reaches is no longer said to be
  one players anywhere can join.
- Commands are read in any case, in the chat and at the server's console: `/Kick` and `LIST`
  work as `/kick` and `list` do.
- **The panel's log** keeps joins, kicks, flags and problems for a long session: the routine
  reports no longer push them out after about 25 minutes of a full one.
- **The panel's chat** on the Play page no longer cuts a long line or drops accents and emoji
  without a word: it keeps the line and says what the chat can carry.
- **The panel** also keeps a multiplayer ROM you choose while it builds one, alerts you to
  problems only if you chose to be alerted to them, does not bring back a server you removed
  from the recent ones when your game joins it again, gives bot games ports after the one your
  session really uses, names `ip addr` on Linux where it named `ipconfig`, and says what closing
  the window will do without naming players when nobody is playing.
- **Crash reports** no longer show the name players reach your server by, the folder of its
  log file, or the name of a player who hit you, and say where the minidump is when a second
  failure follows a first.
- A download's `THIRD-PARTY-LICENSES.txt` now carries the notice of Rust's standard library,
  which every program is built with.
- **`b3313-bridge play`** no longer sends a server's saved passwords to a server given with
  another key, and reads the panel's settings even if the file was saved in another encoding.

## 0.4.4

It plays with 0.4.1 to 0.4.3: neither the game nor what the programs tell each other changed.

- **Play on Linux.** Each release now has a download for Linux players as well as Windows: the
  panel, `b3313-bridge` and `b3313-server`, with `install.sh`, which adds the panel to your app
  menu. Players on Linux and Windows play in the same sessions, and either can host. The panel
  starts the game in Parallel Launcher's RetroArch, from its packages or its Flatpak; you can
  type the chat in the game, and on a Wayland desktop the game opens through XWayland so that
  you can. [README.md](README.md#on-linux) says what else differs.
- **Smaller arrows on the minimap**, about half the size, so that players a few steps apart
  are separate arrows instead of one blob.
- **`b3313-server` does everything hosting from the panel does.** `list` now shows names,
  roles, how long each player has been in and their connection; `status` sums the session
  up; `bans` lists the bans; `invite` shows the join code again; `restart` reads the settings
  file again and restarts the session, as the panel's Restart does. Players can be named by
  name as well as number. It finds the address players reach it at for its join code, asks
  your router to open its port as the panel does, and marks each line of its log with the time
  and what kind of thing it is. New settings it alone reads: `listen`, `invite_address`,
  `open_port`, `log_file` and `reports` (the 10-second reports are no longer logged unless
  asked for). `--init` writes a settings file, `--check` checks one, and `--version` says
  which version it is.
- **Linux servers for any distribution, and for ARM.** The server's own Linux download
  (`b3313-server-…-linux-x64.tar.gz`) now runs on any distribution, and there is one for ARM
  servers too (`-linux-arm64`). Each comes with `install.sh`, which sets
  the server up as a systemd service, and `b3313-server-console`, which gives it commands;
  [HOSTING.md](HOSTING.md#on-a-linux-server-as-a-service) says how.
- **`b3313-bridge` joins as the panel does.** `b3313-bridge setup` builds the game from your
  Super Mario 64 ROM and a B3313 patch; `b3313-bridge play` backs up your save, starts the
  emulator with the panel's changes and joins, by default the server the panel joined last,
  with the panel's settings; `b3313-bridge host` hosts a session and joins it as its host.
  `--bots` starts bot games beside yours. Every setting has an option as well as its
  environment variable; `b3313-bridge --help` lists them. The old form, a ROM, an emulator's
  process number and a server, works as before.
- In the panel's Server chat, `/restart` restarts the server as the button does, and
  `/status` and `/bans` answer as at the console.
- **A smaller server.** Asking your router to open the server's port is now done by code of
  this project's own instead of a library that brought nearly a hundred others with it, so
  `b3313-server` is less than half its size.

## 0.4.3

It plays with 0.4.2 and 0.4.1, and uses 0.4.2's game: only the bridge and the panel changed.

- **Show or hide the minimap in the game:** press **M** while the chat is closed, or type
  `/map` in the chat. Preferences → **Minimap key in the game** picks another key, or none for
  a player who plays Mario with M, and **Show the minimap** still says how a session begins.
  For the bridge on its own, `B3313_MAP_KEY` names the key, or `off`.

## 0.4.2

It plays with 0.4.1's servers and players: nothing a player's program tells the server
changed. The game did, for the minimap, so the panel builds it again by itself at the next
join.

- **A minimap** in the lower right corner of the game: the walls and floors around your
  Mario seen from above, turned with the camera, and an arrow for each player in the same
  area, in the color of their cap, pointing the way they face. A player beyond the map's edge
  is a dot at the edge, the way to them; one in another area of the level is a dot at the
  door, pipe or other warp that leads straight there, if one does. Holding the D-pad down
  shows the player list in its place. Preferences → **Show the minimap** turns it off, or
  `B3313_MINIMAP=off` for the bridge on its own.
- **A Bots page in the panel**, for everything about bots. **Let a bot play your game** moved
  there from Preferences. Its shortcut is Ctrl+7, so Preferences is now Ctrl+8.
- **Bot games:** while you are in a session, the Bots page starts from 1 to 8 more games beside
  yours, each a player of its own for a bot on your PC to play, and lists the port each bot
  connects to. Each is your game in an emulator of its own that opens in a window 640 by 480
  behind the panel, even when yours plays full screen, draws its picture at 640 by 480, is
  muted, ignores your controller and goes on running behind other windows. They close when you stop them or leave
  the session. With **Follow you**, their Marios follow yours by themselves until a bot takes
  over.
- **Bots and commands work from the title screen.** A `warp`, `goto` or `follow` asked for
  there, by a bot or as `/warp`, `/goto` or `/follow` in the chat, presses through the title
  screen and the file select into a level first, and is then carried out. They were refused
  until Mario was in a level.

## 0.4.1

**About the version numbers:** 0.4.0 was tagged the same day and never published, and this
takes its place. It holds everything 0.4.0 was to have, listed first, and what was added
after it, at the end. So the versions published go from 0.3.0 straight to 0.4.1. The tag
`v0.4.0` is still in the repository, and anything built from it plays with this version.

**This version does not play with 0.3.0 and earlier**: what a player's program tells the
server changed, so everyone in a session updates together. The panel builds the game again
by itself at the next join, as the game changed too.

- **A player with no Mario is no longer shown standing.** One at the title screen or a
  menu, or whose game crashed, stood where they last were in everyone else's game for as
  long as their emulator stayed open. They now go from the others' games, at once for a
  menu and after ten seconds for a game that has stopped, and are back when they are in a
  level again. A paused game's Mario still stands where he was.
- **Coins collected before you arrived stay gone** in a ring or a line you had not yet come
  near: they appeared when you did, and counted for everyone a second time.
- A bridge closed and started again beside a game still in the session no longer takes
  coins away that nobody collected.
- Enemies other players run are no longer lost for a moment after your game hitches.
- **Something a player picks up no longer vanishes from everyone else's game.** When one
  player grabbed Bowser, he went from the other players' games until they left the room, as
  would anything picked up. And the player holding something no longer sees a second one in
  every other player's hand.
- **Doors open for the players who go through them** in everyone's game, where they stayed
  shut for all but that player.
- **After B3313's Toad jumpscare your controller works again.** If the game went on after it,
  Mario ran on by himself for good and the game stopped at the next warp, which only closing
  the emulator ended.
- **The Play page has a Host password field**, under **Advanced**, for a server whose owner
  gave you one: join with it and you are the host. Most players never open it. It is kept
  with the server when the password is, and hidden in streamer mode.
- The Log and the chats scroll with the keyboard: reach one with Tab, then the arrows, Page
  Up, Page Down, Home and End.
- The Log page no longer goes through its whole log every time it is drawn.

Added since 0.4.0, from a second player's post:

- **Bots can play.** A program on your PC can play your game as a player in a session: see
  where Mario and everyone else are, hold the game's controller, chat, and warp, go to a player
  or follow one. Turn it on under **Preferences → Bots**; `BOTS.md`, in the zip, says how to
  write one, and how to run several from the command line.
- **Commands that move your own Mario:** `/warp <level> [area]` takes you to a level or an area
  of it, `/goto <player>` to another player, `/follow <player>` has Mario follow them by
  himself, through the paintings and doors they take, and `/stop` ends it. Your own game
  carries them out, so the host cannot turn them off.
- **Larger chat:** **Preferences → Chat in the game → Chat text size → Large** draws the chat
  in the game twice as big.
- **Chat history in the game:** while the chat is open, Page Up and Page Down scroll back
  through what was said, and the up and down arrows bring back lines you sent.
- **Less chat on screen if you want it:** **Preferences → Chat in the game → Chat lines on
  screen** shows from 1 to 6 lines at once as they arrive. Opening the chat still shows six.
- **The chat can show while the mouse rests on it**, on the chat's corner of the game's
  window. It is off unless you turn it on, under **Preferences → Chat in the game**.
- In a game the panel starts, the emulator's hotkeys on Page Up, Page Down and the up and down
  arrows are turned off too, as the chat now reads those keys.

## 0.4.0

Never published: 0.4.1 took its place the same day, and its changes are listed there.

## 0.3.0

**This version does not play with 0.2.2 and earlier**: the way a player's program and a
server greet each other changed, so everyone in a session updates together.

- **A server now has a key, and your program checks it.** Until now the session password was
  all that stood between you and someone posing as the server, and every player has the
  password. An invite now carries the server's key, after a `#` in its address, and with it
  your panel joins that server and nobody else who answers at the address. A server joined
  by its address alone is remembered with the key it had, and the panel refuses another
  there afterwards, saying so.
- **A server whose address changes is still the same server.** Paste a new invite and the
  panel knows it by its key: it takes the old one's place under **Recent**.
- **A session survives the server's address changing**, where the server was given by a
  name: your program looks the name up again each time it joins again, and joins only the
  server it was in.
- **A name for invites.** If you host and have a name that follows your address (dynamic
  DNS), type it on **Overview**: invites give it in place of the address, and go on working
  when the address changes.
- The Play page keeps ten recent servers, where it kept five, and marks one whose password is
  saved with a padlock.
- For whoever runs a server: its key is kept in `server.key`, in the panel's own folder, or
  beside the settings file of a `b3313-server` (the new `key_file` setting names another
  place). Keep that file to stay the same server, copy it to move the server to another PC,
  and show it to nobody. `b3313-server` prints the key to give players as it starts, and
  `b3313-bridge` takes an invite's address as it is, or the key alone as `B3313_SERVER_KEY`.
- The sidebar's line for your game says what happened in a few words that fit it, as "Did
  not join", and the Play page says why. A server is remembered once you have joined it, so
  a mistyped address no longer stays under **Recent**.
- The README is written anew for players, and what only a server's owner needs is in
  `HOSTING.md`, which comes in the zip and with the Linux server.

## 0.2.2

From a review of the whole project. It plays with 0.2.1's servers and players; the panel
builds the game again by itself at the next join, as the game changed. Everyone in a session
is better off with it: several of these are faults one player's game shows another.

In the game:

- **Pausing no longer takes coins away.** When a game was paused and went on, coins nobody
  had collected could vanish from it: as many as others had collected of the same ring.
- **Coins others collected stay gone after Mario dies** in the area, where they came back
  for the player who died.
- **Mario is no longer left stuck** when he talks to a character, or is grabbed by an
  enemy, that another player's game was running because that player stood nearer.
- **Enemies others defeated stay gone after Mario dies** in the area too, where the player
  who died had them back and fought what nobody else could see.
- Enemies no longer all turn on your Mario for one frame now and then, which happened when
  the game read who runs what while it was being written.
- An enemy you attacked is handed on to a nearer player's game when the server says so, not
  some seconds later, during which two games ran it.
- A game reset in a session has the session's world again before its first level.
- **With three or more players, two could become one Mario** after a level loaded: one was
  not drawn, and a hit on the other landed on both.
- The other players no longer turn see-through or metal when you put on such a cap.
- Mario no longer keeps the session's colors after its bridge was closed without leaving.
- A player who takes the number of one who just left is no longer shown frozen where that
  one stood for minutes; for a second at most.
- **A game no longer stands still for good** when another player talks to a character
  while it is speaking to you.

In the server:

- **A ban removes everyone who plays from the banned address**, each told why. The others
  used to be left in the session unheard until they timed out. In the chat, a ban that would
  shut out your own address, or a moderator only the host may remove, is refused.
- One machine can no longer keep newcomers out by sending from a thousand ports, nor cut a
  player off by sending a flood under that player's address.
- A player already in the session can no longer have another removed by claiming their name.
- In a busy area, every enemy now moves for everyone: with more news than a packet holds,
  the same few were sent each time.
- A session everyone has left no longer gives its stars to players of another version of
  B3313.
- A ban of an IPv4 address also holds on a server that hears both IPv4 and IPv6.
- A `/kick` or `/ban` in the chat removes only the player it named, not whoever took their
  number if they left first.
- A settings or ban file saved as "UTF-8 with BOM" is read, where it was refused whole, and
  an unban takes the address out of the ban file however it was written there.
- **`b3313-server` stopped with Ctrl+C, or by a signal on Linux, ends the session in order**:
  players are told at once, where they waited and tried to join again for two minutes.

In the panel and the bridge:

- **Ban on a player's row bans nobody if that player has left** while the question stood.
- A game the panel starts has preemptive frames off, and the key that closes the emulator,
  Escape with Parallel Launcher's settings, must be pressed twice, as it also closes a line
  of chat.
- Reset all no longer turns streamer mode off, and streamer mode hides a few things it
  missed.
- The bridge no longer risks crashing the emulator while it looks for a game that is slow
  to start, says at once when the emulator was closed, and makes about 2,700 fewer system
  calls a second in a busy area.
- The game the panel builds is written whole or not at all.
- The panel says when it found no save of the game to copy aside before a session.
- A panel that cannot open its window says why in a box, where it seemed to do nothing.
- A moderator's ban in the game no longer takes away the panel's message with your Undo.
- Restart keeps the router's port open for the server it starts, where it closed it and
  asked again, and the closing could arrive last and shut the port just opened.
- A host password taken out of the settings no longer lives on through Restart.
- A setting in your emulator's file that is not valid text no longer stops every join, and
  a file far too large to be a ROM or a patch is refused unread.
- A network that fails again each time the bridge has joined again ends the session with
  those words, and not as "The game closed".
- A line in the Server chat too long for the game's chat is refused, where players lost
  its end; `/list` there shows its answer.

In a release: Lucide's license, and for the Linux server the licenses of what it is built
from; the commit a panel was built from is in its crash reports again.

## 0.2.1

**About the version numbers:** 0.2.0 was made the same day and never published, and this
takes its place. It holds everything 0.2.0 was to have, listed here, and what was put right
after it, at the end. So the versions published go from 0.1.4 straight to 0.2.1. The tag
`v0.2.0` is still in the repository, and anything built from it plays with this version.

This version does not play with 0.1.4 and earlier: the panel, the bridge and the server must
all be this version. The panel builds the game again by itself when you join, if your Super
Mario 64 ROM and your patch are still where they were.

- **The mod plays three versions of B3313:** Unabandoned A2 Anniversary Edition, 1.0.2
  hotfix 3, and 1.0.2 hotfix 3 with Unabandoned tweaks. The last is what some downloads
  called "1.0.2 hotfix 3" are: the same release with the Unabandoned team's changes to the
  engine.
- **Choose any of their patches on the Play page.** The panel tells which version a patch is
  by the game it makes, not by the file's name, says which one it built, and shows it under
  Game from then on.
- **Everyone in a session plays the same version**, as the versions' levels differ. The
  first player in decides which, and a session everyone has left takes whichever comes next.
  A host should tell players which version to bring.
- A player whose game is another version is not let in, and is told which version the
  session is playing and which theirs is. The server's log says so too.
- **Each version has a multiplayer ROM and a save of its own**, so you can set up more than
  one and change between them by choosing another patch. The Anniversary Edition keeps the
  save it had.
- The two 1.0.2 versions have been through less than the Anniversary Edition: the automatic
  tests, and two linked games in levels 4, 5 and part of 9. In level 4 area 4, a player
  standing where the area is entered is pushed into a warp by the next one to arrive.

Put right since 0.2.0:

- **A game that could not be brought up to date is no longer played as it was.** With a game
  built by an older version of the panel, and a patch for another version of B3313 chosen on
  the Play page, joining built the patch's game and then played the old one. The panel now
  says which patch to choose.
- The panel says "a B3313 patch" where it said "the B3313 patch", as there are several.

## 0.2.0

Never published: 0.2.1 took its place the same day, and its changes are listed there.

## 0.1.4

- **Joining no longer costs the emulator 1.5 GB of memory.** To find the game, the bridge
  read all of the emulator's memory, including what the emulator had only set aside, which
  made Windows give it real memory for all of it: about 2 GB held where 0.5 GB was in use.
  It now reads only the memory in use.
- **The game is found in under a second**, where it took five, and the bridge no longer
  keeps a processor core busy while the game starts.
- A server with nobody playing rests: it used 1.4% of a processor core to look for packets
  a thousand times a second, and now uses about a fifth of that.

## 0.1.3

- **`/name <new name>` renames you** in a session. A name another player has is refused,
  and everyone sees who is now called what.
- **Your own name is yours again when you come straight back.** A game closed and started
  again within a few seconds found its old self still holding the name, and was called
  "Mario 2". The server now lets the old one go.
- A player whose name was taken, and so got a number after it, is told so in the chat, and
  the panel's name field says what a name may be.
- The panel shows its version: at the foot of the sidebar, and in a new "About" panel on the
  Preferences page, which also opens the project's page.

The names are the server's doing: a 0.1.3 panel or `b3313-server` is needed to host with
them, and players on earlier versions can join it and use `/name` as they are.

## 0.1.2

- The panel, the bridge and the server have an icon: two pairs of eyes in the dark, one
  pair to a player. The panel's window and taskbar button show it too.
- The panel's server settings show the host password under a new "Advanced" heading, which
  says that hosting from the panel needs nothing typed there.
- In the Players table, the lines between the headings follow the mouse that drags them, as
  the Log's do: right of the address they moved the other way. There is now a line between
  Address and Connected, and none after Flags, the last column.

Nothing changed in how games and servers talk, or in the game itself.

## 0.1.1

- **A session has one host.** A second player who joined with the host password used to
  become a host as well, and neither could remove the other. Now the first keeps the role,
  the second is an ordinary player, and the server owner is told. A host whose connection
  drops has the role again when they are back.
- **`/host <player>` passes the host's role on.** The host types it in the chat and is an
  ordinary player from then on. The server owner can name the host too, with `host <player>`
  at the server's console or `/host <player>` in the panel's Server chat, which is also how
  a session gets a host after its host has left.
- The README says that playing needs Windows, that the Linux download is the server alone,
  and that Parallel Launcher installs RetroArch.

Only the server changed in a way that matters: a 0.1.1 panel or `b3313-server` is needed to
host with these rules, and players on 0.1.0 can join it as they are.

## 0.1.0

The first public release.
