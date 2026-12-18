# B3313 Extended Multiplayer

Online multiplayer for **B3313**, the Super Mario 64 ROM hack. Up to 16 players share one
world: everyone sees each other's Mario, and enemies, coins, stars and doors are shared. There
is a chat in the game, too.

Each player runs the real game in an emulator on their own PC, Windows or Linux, and players on
either can play together. A small desktop app, the **panel**, sets everything up: it builds the
multiplayer version of the game from files you already have, starts it, and connects you to a
session. It can also host a session for others.

This is an unofficial fan project. It is not affiliated with Nintendo or the B3313 team, and
it does not contain any ROM.

**[Download the latest release](https://github.com/Anon3213/B3313-Extended-Multiplayer/releases/latest)**:
on Windows, `B3313-Extended-Multiplayer-<version>-windows-x64.zip`; unzip it anywhere, and
start **`B3313 Extended Multiplayer.exe`**. On Linux,
`B3313-Extended-Multiplayer-<version>-linux-x64.tar.gz`; see [On Linux](#on-linux). (The
`b3313-server-…` downloads are the server alone, for hosting on a Linux server.) You'll also need the files listed under [What you need](#what-you-need).

> [!WARNING]
> **Still experimental.** It has been tested mostly by programs that run two games side by
> side on one PC, and played with other people only a little, so expect problems. See
> [Known limits](#known-limits) before you start.

## What you need

- **Windows 10 or 11, or a 64-bit Linux desktop** (see [On Linux](#on-linux)).
- **[Parallel Launcher](https://parallel-launcher.ca/)**, which installs the RetroArch
  emulator. Start any game in Parallel Launcher once so that it finishes setting RetroArch up.
  After that, the panel starts the game for you.
- **Your own Super Mario 64 (USA) ROM.**
- **A B3313 patch file (`.bps`)** for one of these versions:
  - Unabandoned A2 Anniversary Edition (available on romhacking.com)
  - 1.0.2 hotfix 3
  - 1.0.2 hotfix 3 with Unabandoned tweaks

  You play with those who have the same version as you. See
  [Versions of B3313](#versions-of-b3313).

## On Linux

Unpack `B3313-Extended-Multiplayer-<version>-linux-x64.tar.gz` wherever you will keep it, and
run `./install.sh` in its folder.
It adds **B3313 Extended Multiplayer** to your app menu, and `b3313-panel`, `b3313-bridge` and
`b3313-server` to `~/.local/bin`. Nothing is copied, so keep the folder where it is, and run
`./install.sh` again if you move it; `./install.sh --remove` takes it all away again. You can
also start `./b3313-panel` from the folder without installing anything.

- **Parallel Launcher** has packages for Debian and Ubuntu, for Fedora and other distributions
  that use RPM, and for Arch (AUR), and a Flatpak on Flathub. The panel finds its RetroArch in
  any of them. Parallel Launcher runs on x64 PCs only.
- **Your desktop** can be X11, or Wayland with XWayland, as GNOME and KDE have. On Wayland the
  panel starts the game as an X11 window through XWayland, because Wayland lets no program read
  the keys typed into another's window, and the chat is typed in the game that way. Without
  XWayland the game still plays; chat from the panel's **Play** page instead.
- **Start the game from the panel** (or `b3313-bridge play`), not from Parallel Launcher. Most
  distributions let a program read another's memory only if it started it, and the panel has to
  read the game's. A game the panel started can be joined again after you close and reopen the
  panel.
- The panel keeps its settings, the games it builds and your save backups in
  `~/.local/share/b3313-extended-multiplayer`. It draws with Vulkan, which current graphics
  drivers have.

Players on Windows and on Linux play together, and either can host.

## Getting started

### 1. Set up the game (once per version)

1. Start the panel (**`B3313 Extended Multiplayer.exe`**, or **B3313 Extended Multiplayer** in
   your Linux app menu) and open the **Play** page.
2. Under **Game**, choose your Super Mario 64 ROM and your B3313 patch.

The panel checks both files, builds the multiplayer ROM and keeps it. Then it tells you which
version of B3313 you have. You only need to do this once for each version.

### 2. Join a session

1. Copy the invite that whoever runs the server sent you.
2. On **Play**, select **Paste invite**, then **Join**.

The panel starts the game and connects you to the server's session for your version of the
game. Players of other versions can be on the same server, in sessions of their own: you
won't see them. (A server run by an older version of this program has one session only. If
that session plays another version you won't be let in, and the panel tells you which
version it plays.)

#### In the recompiled game, if you have it

The game can also be played as a native program, recompiled from your multiplayer ROM, in
place of the emulator. It is optional, and not released with this program: it is [B3313 Recompiled](https://github.com/Anon3213/B3313-Recompiled), which
holds none of the game and recompiles your own multiplayer ROM as it starts. On Windows,
**Download** under **Recompiled game** on **Play** fetches its release, checks that it is that
very file, keeps it in the panel's folder and chooses it (**Cancel** stops it, changing
nothing); **Choose…** picks one you built yourself. When a newer version of this program
comes with a newer release of it, **Update to B3313 Recompiled …** there downloads that one and
plays it in place of the one you had, with its saves and settings. The release plays all
three versions of B3313 that this program does. Join then starts it with your multiplayer
ROM, which must be one this version of the program built; **Use the emulator** goes back.
Its players and the emulator's play together.

It can run Lua mods written for [sm64coopdx](https://github.com/coop-deluxe/sm64coopdx):
**Mods…** beside it opens its `lua-mods` folder, where each mod is a `.lua` file or a folder
with a `main.lua`, and the game runs them the next time it starts. What a mod shares, its sync
tables and messages, reaches the other players whose games run the same mod, unless the server
turned that off; that needs B3313 Recompiled 0.4.0 or newer. Nothing else a mod does is sent
to anyone, so you can play with mods beside players in the emulator, players without mods and
players with other mods. [Its page on
mods](https://github.com/Anon3213/B3313-Recompiled/blob/main/docs/LUA.md) says which work.

A server may offer mods of its own. **Server's mods**, beside the recompiled game, says what
becomes of them as you join: **Ask** (the default) lists those you lack, or have in another
version, to tick before the game starts, and remembers each choice; **Take** takes them all
unasked; **Never** takes none. A mod taken runs for that session alone, in place of yours of
the same name, and keeps its saved values apart from yours; it is kept in `server-mods` in
the panel's folder, so it is fetched only once. The mod list in the game marks it as the
server's. Running them needs B3313 Recompiled 0.4.0 or newer.

In the recompiled game the chat and the news of players look as they do in sm64coopdx: each
line in a box of its own at the lower left, the whole history behind the line you type, and
a box at the upper right when someone connects, leaves, dies or moves to your level or away
from it, all in Super Mario 64's own lettering, read from your ROM. That too needs
0.4.0 or newer; an older one, and the emulator, show the chat as before.

In a release of B3313 Recompiled newer than 0.4.0, Escape (Back on a controller) opens the
game's menu, which has the session too: your name and colors, the other players, the games, warps,
the rules, the timer, and how the chat and the minimap show. It does nothing that the commands
below do not, so what you may do there goes by your role. What you change of the chat and the
minimap there is kept for your next session, as if changed in the panel.

A bot can't take the recompiled game's picture, and it can't
join a server that keeps the save its players play. Where one of B3313's own traps stops the
game, the emulator freezes and the recompiled program closes.

### 3. Or host your own

1. If you want a password, set one on the **Server settings** page.
2. Open the **Overview** page and set **Listen address** to `0.0.0.0:41313`. The default,
   `127.0.0.1`, only lets in games on your own PC.
3. Select **Start server**.
4. Under **Invite players**, copy the **Full invite** and send it to your friends. It includes
   the address, the password and instructions. Tell them which version of B3313 you're playing,
   too.
5. Go to **Play**, select **This PC's server** to fill in your own server, and join it.

The panel asks your router to open the server's port, so that players can join over the
internet. If your router refuses, see [HOSTING.md](HOSTING.md) for what to do instead. That
page also covers passwords, your server's key, and running a server without the panel.

## Playing

- **See who's playing:** hold **down on the D-pad**: everyone, with the level and area each
  is in. The number in your own row, before your level and area, is your round trip to the
  server in milliseconds (999 for that or more).
- **Find the others:** the minimap in the lower right corner shows the walls around you from
  above, turned with the camera, so up is the way you're looking. Each player in the same
  area is an arrow in the color of their cap; one beyond the map's edge is a dot at the edge,
  the way to them. A player in another area of the level is a dot at the door, pipe or warp
  that leads straight there, if one does. With more than ten colors among the others, the
  rest are gray. Press **M** to hide or show it, or type `/map`; `/track <player>` marks one
  player out on it. Type `/ping` to mark where you are for everyone in your level: their
  minimaps show a ring growing from that place, in your color, for five seconds, and their
  chat says you pinged. Players in other levels, whose minimaps show another place, are told
  in the chat which level and area you are in.
- **Time a run and count stars:** the session's timer starts as its first player joins, and
  your own row of the player list shows it after your name, as "Mario 3* 12:34", with the
  stars you collected since it was last reset. Each other player's name ends with theirs, as
  "Luigi 2*", once they have one. The host starts, stops and resets the timer with
  `/timer start`, `/timer stop` and `/timer reset`, and anyone types `/timer` to hear it and
  everyone's stars. A star counts once for each player who collects it while the timer runs,
  even one their save had. Type `/timer hide` or `/timer show` to hide or show it in your game.
- **Change Mario's colors:** pick a swatch on the **Play** page, or type `/color` in the chat
  to list the colors and `/color green` to wear one.
- **Chat:** press **T** in the game, type a line, and press **Enter** to send it. Press **/**
  instead to start typing a command. You can also chat from the **Play** page; both show the
  same lines.

While you're typing, the game ignores your controller, so Mario doesn't move. The keyboard is
only read while the game's window is in front. Chat lines stay on screen for 8 seconds, and
opening the chat shows the last six again. While it is open, **Page Up** and **Page Down**
scroll back through earlier lines, and the **up** and **down arrows** bring back lines you sent
(256 of them; the down arrow past the newest gives back what you had half typed).

The line is edited as in sm64coopdx: **Left** and **Right** move the cursor, **Ctrl** with them
by a word, **Home** and **End** to the ends, **Shift** with any of these selects, and **Ctrl+A**
selects all. **Delete** and **Backspace** remove a character, with **Ctrl** a word, or the
selection; what you type replaces it. **Tab** completes the word at the cursor: after **/**, the
name of a command (the bridge's, the server's and your game's mods'); the option after a command
that lists them, such as `/timer`; and anywhere else a player's name. Each further **Tab** goes
to the next, and any other key ends it. In the emulator the row shows the cursor where it is,
but no selection. Copying and pasting are not there.

In the recompiled game, the commands that Lua mods add can be typed in the chat, and `/help`
lists them after the bridge's own. A mod's command never takes the place of one of the
bridge's or the server's. That needs B3313 Recompiled with link version 4; an older one still
works, without them and without the cursor and selection being drawn.

Under **Preferences → Chat and minimap in the game** you can change:

- the chat key, or turn typing in the game off;
- how long lines stay up (5 to 60 seconds);
- how many lines show at once as they arrive (1 to 6), so the chat covers less of the game;
- the chat's size (**Large** draws it twice as big);
- whether resting the mouse on the chat's corner of the game shows it (off unless you turn it
  on);
- whether the game shows the minimap as you join (on unless you turn it off), and the key that
  shows or hides it (M, or none if you play Mario with that key; `/map` always works);
- whether the timer and everyone's stars show in the list of players (on unless you turn it
  off).

Your name can be up to 16 plain characters. If someone already has your name, you get a number
after it. A name that reads as a player's number or an address, such as `5`, `Player 7` or
`10.0.0.1`, is not given, since commands would take it for one. Type `/name` and a new name to change it.

### Your save file

Any stars, keys or doors that anyone collects during a session are added to every player's
save, permanently. As you join, you are given what the session's players have collected so
far. A server whose owner chose to keep that progress also gives you what players of your
version collected there before, on earlier days too, until the owner empties it. Because of
that:

- The multiplayer game keeps its own save, separate from the one you use to play B3313 alone.
- The panel copies your save aside each time you join, into the `save-backups` folder of its
  own (`%APPDATA%\B3313 Extended Multiplayer` on Windows,
  `~/.local/share/b3313-extended-multiplayer` on Linux), so you can undo a session: in a
  folder for each game, named after its ROM, or `B3313 Recompiled` for the recompiled game.
  It keeps the last 30 of each, and makes no new one when your save is as the last copy has
  it. Copies made by earlier versions stay where they were, straight in `save-backups`.

Some servers keep the save their players play, and your own is then left out of it
altogether. The panel asks the server as you join, and says so on the **Play** page:

- The game is started with a save of the server's, which begins empty and is filled in with
  what the server has as you join. Your own save is never opened, so nothing is added to it and
  it needs no copy.
- What you collect there is the server's. Its owner can empty it, and everyone then starts from
  nothing.
- The game closes when you leave the session, as there is nothing of yours in it to play on
  with. If a game is already running when you join, the panel asks you to close it first, as
  that one was started with another save.

### If the connection drops

If the server goes quiet, or its owner restarts it, your game keeps running on its own and
reconnects by itself for up to two minutes. The chat tells you when this happens. If the server
kept running, you come back with your name, and as host or moderator if you were one: nobody
else can take them while you may still come back. If your game or the panel was restarted
meanwhile, you have your name back only by joining from the same internet connection, and are
host again only if you join with the host password; a moderator asks the host to make them one
again. If the server is stopped for good, or the host ends the session, everyone's session
ends. A server that refuses your game as it reconnects, as when its owner changed the password
meanwhile, ends your session at once, saying why; a full one is tried again for those two
minutes.

### Pausing

While your game is paused, the other players see your Mario standing still where you left
him. Nobody can hit him, and another player's game takes over the enemies near you until you
carry on.

At the title screen or a menu you have no Mario, and the others see none. The same goes if
your game stops altogether, as when it crashes or you hold the emulator in its own menu:
after ten seconds your Mario goes from their games. You stay in the session either way, and
he is back when you are in a level again. After a crash, close the emulator and join again,
or reset the game.

### If something goes wrong

**Save a report**, on the Play page under the session's state, saves what the panel and your
session did lately to a file and shows you where it is. Send that file with a description of
what you saw. It hides IP addresses, server names and your user folder, gives only the name
of a file its settings name, and leaves out passwords, players' names, the chat and the words
of the panel's messages. The panel sends it nowhere itself.

## Versions of B3313

The versions of B3313 have different levels, so players can only share a session if they have
the same version. A server has a session for each version, all at once: you join the one for
your game, with its own players, player numbers, host and chat, and players of another
version on the same server play apart from you. Each session takes up to the server's player
limit.

The panel identifies a patch by the game it produces, not by its file name. This matters
because two files both called "1.0.2 hotfix 3" can be different versions. Once the game is
built, **Play** shows its version under **Game**, so players can compare before they join.

You can set up more than one version. Each one gets its own multiplayer ROM and its own save,
and you switch between them by choosing another patch.

## Roles and chat commands

| Role | Who | Shown as | Can also |
|---|---|---|---|
| **Player** | Everyone who joins | — | Play and chat |
| **Moderator** | A player the host appoints | Blue shield | Kick and ban ordinary players |
| **Host** | The one player in charge of the session | Gold crown | Appoint moderators, remove anyone, pass on the host role, turn the session's rules off or on, start, stop and reset the timer, start and end games, end the session |
| **Server owner** | Whoever runs the server | `[Server]` in the chat | Everything, from outside the game |

When you host from the panel and join your own server, you are both the server owner and the
host. They are still separate roles. The server owner doesn't have to be playing at all,
while the host is always one of the players. [HOSTING.md](HOSTING.md) explains how the host
role is decided.

Type these in the chat, in the game or on the **Play** page:

| Command | Who can use it | What it does |
|---|---|---|
| `/help` | Anyone | Lists the commands |
| `/list` | Anyone | Lists who is in the session, with their numbers |
| `/color [name]` | Anyone | Wears the colors you name, or lists them |
| `/name [new name]` | Anyone | Changes your name, or shows the one you have |
| `/ping` (or `/mark`) | Anyone | Marks where your Mario is on the minimap of everyone in your level, for five seconds, and tells them in the chat; players elsewhere are told your level and area. Once every five seconds |
| `/rules` | Anyone | Says which of the session's rules are allowed: warps, bots, hits, and the recompiled game's mods |
| `/timer` | Anyone | Says what the session's timer reads, and how many stars each player collected since it was reset |
| `/kick <player>` | Host, moderators | Removes a player from the session |
| `/ban <player>` | Host, moderators | Removes a player and keeps their address out of the whole server; refused while a player of another version plays from it, or may come back to it |
| `/mod <player>` | Host | Makes a player a moderator |
| `/unmod <player>` | Host | Makes a moderator an ordinary player again |
| `/host <player>` | Host | Hands the host role to another player |
| `/forbid warps`, `/allow warps` | Host | Turns off, or allows again, `/warp`, `/goto`, `/follow` and a bot's warps, for everyone in the session |
| `/forbid bots`, `/allow bots` | Host | Turns off, or allows again, bots and bot games in the session; a bot playing is let go |
| `/forbid hits`, `/allow hits` | Host | Turns off, or allows again, players' punches, kicks and trips landing on one another, but for those a game being played counts |
| `/forbid mods`, `/allow mods` | Host | Turns off, or allows again, the recompiled game's mods sharing what they keep between players' games |
| `/forbid modwrites`, `/allow modwrites` | Host | Turned off, a game writes only its own player's part of a mod's shared tables, and the mod's global table only from the game longest in it |
| `/settings` | Anyone | Says how the game plays in the session: bumping, knockback, what a star does, pausing anywhere and nametags |
| `/setting <name> <value>` | Host | Changes one of those for everyone: `bumping yes`/`no`, `knockback weak`/`normal`/`strong`, `on_star leave`/`stay`, `pause_anywhere yes`/`no`, `nametags yes`/`no`. Each player's own game plays by them, with a version of this project's that knows them |
| `/timer start`, `/timer stop`, `/timer reset` | Host | Starts or stops the session's timer, or sets it back to 0:00, running, with everyone's stars counted afresh |
| `/hide [player] [30s] [3m]` | Host | Starts a game of [hide-and-seek](#hide-and-seek): the player named seeks first, with as many more chosen at random as the number of players asks; the hiders have the seconds given to hide (10 to 120, 30 unless given), and the seekers the minutes given to find them (1 to 30, 3 unless given) |
| `/race [10m] [new] [many]` | Host | Starts a [race to one star](#a-race-to-one-star), lasting the minutes given (2 to 30, 10 unless given); with `new`, for a star nobody has collected; with `many`, to one star after another, the most stars winning |
| `/hunt [players] [2 runners] [3 stars] [1 life] [20m]` | Host | Starts a [hunt](#a-hunt): the players named, with commas between, and as many more as asked run and collect the stars asked for, with the lives given to spare, while everyone else hunts them for the minutes given (5 to 60, 20 unless given) |
| `/whereami [3 rounds] [15s] [4m]` | Host | Starts ["Where am I?"](#where-am-i), from where the host stands: the rounds given (1 to 10, 3 unless given), each showing a place for the seconds given (5 to 60, 15 unless given) and leaving the minutes given to find it (1 to 15, 4 unless given) |
| `/tag [player] [3m]` | Host | Starts a game of [tag](#tag): the player named is it first, or one chosen at random, and whoever is it longest in the minutes given (1 to 30, 3 unless given) loses |
| `/endgame` | Host | Ends the game being played, and says how it stood |
| `/end` | Host | Ends the host's session for everyone in it. The server stops too, unless players of another version are on it (one run as a Linux service starts afresh) |

A `<player>` can be a name or a number from `/list`. A command that takes nothing after it
refuses anything typed there, so `/end game` ends nothing and points to `/endgame`.

These eight are carried out by your own game, and only change your own game:

| Command | What it does |
|---|---|
| `/warp <level> [area]` | Takes you to that level, where it starts, or to that area of it, as `/warp 9 2` |
| `/goto <player>` | Takes you to the area a player is in, by name or a number from `/list`, and puts you beside them |
| `/follow <player>` | Has Mario follow a player, by name or a number from `/list`, by himself, through the paintings and doors they take, until you type `/stop`; your controller does nothing meanwhile |
| `/stop` | Stops a `/warp`, `/goto` or `/follow` |
| `/map` | Hides the minimap, or shows it again, as its key does |
| `/timer hide`, `/timer show` | Hides the timer and everyone's stars in the list of players, or shows them again |
| `/track <player>` | Marks a player out on the minimap, by name or a number from `/list`: ringed, or an arrow at the map's edge pointing the way to them, and the chat says which level and area they are in whenever that changes. `/track` alone, or the same player again, stops it |

Level and area numbers are the ones the player list shows, as "9-2". A number that is no level
to play in, as 1, the title screen, or one that stops the game, is refused. Any player can use these in their own game, unless
the session has warps turned off: then `/warp`, `/goto` and `/follow` are refused, and one under way stops, but for a
hunter's `/goto` to a runner in a [hunt](#a-hunt), and the trips of ["Where am I?"](#where-am-i).
`/stop`, `/map`, `/timer hide`, `/timer show` and `/track` always work.

The server owner chooses whether a session allows warps, bots and hits from the start (the
settings `allow_warps`, `allow_bots` and `allow_hits`, on the panel's **Server settings**
page), and the host can change it during the session. Each player is told in the chat when they change,
and as they join if any is turned off. Each player's own copy of this program obeys the rules
on warps and bots: a program changed to ignore them could, so they keep honest players to an
agreement, as the rules of any game do, and are no lock. Hits are another matter: every hit
goes through the server, and with hits turned off the server itself refuses them, so nobody
can get around it. Only the hits a game being played counts still land then: a hunter's on a
runner in a [hunt](#a-hunt), a seeker's on a hider in [hide-and-seek](#hide-and-seek), and a
hit of whoever is it in [tag](#tag). Players still bump into each other with hits off.

### Hide-and-seek

The host starts a game with `/hide` (the server owner with `hide` at the server's console),
which needs two players with a Mario in a level. A few players seek and everyone else hides:
one seeker, two when more than four players have a Mario in a level, three when more than
ten. A player the host names is one of them; the rest are chosen at random.

- **Hiding.** For the hiding time each seeker's Mario is held still, and the seekers are told
  how long is left. Seekers see nothing of the hiders meanwhile.
- **Seeking.** A seeker finds a hider by touching them: their Marios side by side, or one just
  over the other. The server decides it from where it has the two, so nobody can claim a find.
  A seeker's punch or kick that lands on a hider finds them too. A hider found seeks from then
  on, and the chat tells everyone.
- **Dying.** A hider who dies seeks from then on, but their first death in a game is forgiven,
  and they are told so.
- **The end.** The seekers win when nobody is left hiding; when time is up, those still hiding
  win. The chat says who was found by whom, in order, and who lasted. A hider with no Mario in a
  level, at a menu or with their connection lost, for more than 30 seconds in all while the
  seekers seek, does not count as lasting.

While a game runs:

- Every seeker wears orange, and nobody else may: a hider whose own color is orange is given
  another for the game. Everyone wears their own colors again when it ends.
- A seeker's game shows no hider's name over their Mario, no mark of them on the minimap, and
  `/track` finds none. A hider sees everyone as usual. A hider can still be seen: their Mario
  is drawn in a seeker's game whenever the two are in the same area, which is how a seeker who
  looks finds them. The D-pad's player list leaves hiders out.
- Warps are off for everyone, whatever the host had chosen, and are as the host last chose them
  once the game ends. A hider cannot `/ping`, which would show the seekers where they are, and
  no punch lands between a seeker and a hider while the hiders hide.
- A player who joins seeks. A player whose connection drops and who is back within two minutes
  keeps their side; one who leaves for good is out, and the game ends if they were the last
  hider or the last seeker.

The server sends a seeker where a hider is only while the two are in the same area and the
seekers seek, as their game needs it there to draw the hider; everywhere else it sends a place
that is nowhere. So a program changed to read that could learn where a hider in its own area
stands, which no unchanged copy shows, but not where anyone hides elsewhere.

### A race to one star

The host starts a race with `/race` (the server owner with `race` at the server's console).
Everyone races to collect the same star, which the server chooses, and the first to collect it
wins: the chat says who, and how long it took. When time is up nobody wins, and the chat says
where the star was. Anyone who joins meanwhile races too, and is told the hints so far.

- **Which star.** The server knows a star only once a player's game has shown it one, since
  this version: each star a player collects, and each star an area places as a player arrives
  there. So the stars a save already had before are not known until someone collects them
  again. By default the race is for a star some player has collected, so whatever leads to it
  has been opened by someone and is open for everyone, as progress is shared. `/race new` asks
  for a star seen in an area and never collected, which may be behind a door, a cap or a key
  nobody has yet. A star a box, a boss or a task gives is never one of those, as it is not
  there when the area loads. A key the game hands over as it does a star counts as one. If the
  server knows no such star, `/race` says so: play and collect some first. The star is in an
  area nobody stands in as the race begins, where there is one.
- **Hints.** The star is never named outright, and is hinted at the same for everyone in the
  chat: its level as the race begins, its area at a third of the time, and at two thirds and
  five sixths how many racers are in its area and how near the nearest is. The minimap shows
  nothing of it.
- **Collecting it.** A star collected for the race counts as shared progress as any other. A
  player's own game tells the server when their Mario takes a star, and it counts only if the
  server has their Mario in that star's area, beside where it is: so nobody wins by saying so
  from elsewhere, and a player at a menu or out of a level cannot win until they are back in
  one.
- **One star after another.** `/race many` draws a new star each time one is collected, never
  one already won in that race, and counts each player's stars. When time is up, or no star
  the server knows is left, the most stars wins, and players tied for the most share the win.
  Each star is hinted at from when it was drawn: its level at once, its area two minutes
  later, and how near the racers are every two minutes after that.
- Warps are off for everyone while it runs, as `/warp` or `/goto` would decide it, and are as
  the host last chose them once it ends. `/track` and `/ping` work as ever.

A program changed to say its player took the star could win from beside the star without
taking it; it would still have to find the star from the hints and get there.

### A hunt

The host starts a hunt with `/hunt` (the server owner with `hunt` at the server's console),
which needs two players with a Mario in a level. A few players run, and collect stars
together, while everyone else hunts them: one runner among up to four players in a level, a
quarter of them among more, unless the host says `2 runners`. Players the host names run, with
commas between their names, as `/hunt Luigi, Peach`; the rest are chosen at random. Someone in
a level always hunts.

- **The head start.** For ten seconds each hunter's Mario is held still.
- **Lives.** Each death of a runner's, and each punch or kick of a hunter's that lands on one,
  costs the runner a life; for three seconds after, nothing costs another, and a death within
  ten seconds of a hit is that hit's, as the game takes a Mario out. A runner who loses a
  life with none left is caught, and hunts from then on. Runners have one life to spare unless
  the host says, as `0 lives` or `3 lives`.
- **Stars.** The runners win once they have collected, between them, as many stars as the host
  asked for (3 unless said, as `5 stars`): any star, had before or not, each counted once. As
  in a race, a star counts only if the server has the runner's Mario beside it. Of stars the
  server had not seen when the hunt began, such as one a box gives, one counts in each area.
- **The end.** The hunters win when every runner is caught, or when time is up (20 minutes
  unless said, 5 to 60, as `30m`). The chat says who collected which stars and who was caught
  by whom.

While a hunt runs, hunters wear orange and nobody else may, warps are off for everyone, and no
punch lands between two hunters or two runners, nor any during the head start. A hunter may
still `/goto` a runner, and is held still for five seconds on arriving, so the runner sees them
come. A player who joins hunts.

Nothing is hidden in a hunt. A program changed not to hold its hunter still gains those
seconds; one changed to claim stars still needs its Mario where the server knows each star is,
though a star the server had not seen when the hunt began, such as one a box gives, it could
claim from anywhere its Mario stands: of those, one counts in each area.

### Where am I?

The host starts it with `/whereami` while standing in a place some player's warp has reached
(the server owner with `whereami` at the server's console, from where the first player listed
in such a place stands), as everyone is taken back there by a warp. Each round
goes:

- **Look.** Everyone's game takes them to a place: a level and area that some player's `/warp`
  (or `/goto`, `/follow` or a bot's warp) has reached on this server, that nobody stands in
  now. A place only walked into, as through a painting, does not count, as a warp may not reach
  it. They have 15 seconds to look around (`20s` for 20).
- **Back.** Everyone's game takes them back to where the game began.
- **Seek.** Everyone finds their way to the place, with warps off. The first there scores 3
  points, the second 2 and the third 1. An arrival counts only once you have been back at the
  start: if your game was paused while the others were taken back, it takes you back as you go
  on. At half time the chat says the level. The round ends when everyone in a level is there,
  or after 4 minutes (`6m` for 6), and says where the place was.

After the last round (3 unless the host says, as `5 rounds`), the most points wins, and `/endgame`
ends it early with the points as they stand. A player who joins plays at once. The start and the
place are a level and area, not a spot in it. If a player's game does not get to the place, as
when it is an area that stops their version of the game, the chat tells them its level alone,
as its area is what they are to find, and they seek from where they are.

Nothing is hidden: a program changed to read where the place is, which the server tells every
game for its trip, could go straight there, or stay where it was taken; staying scores nothing,
as only an arrival after being back at the start counts.

### Tag

The host starts a game of tag with `/tag` (the server owner with `tag` at the server's console),
which needs two players with a Mario in a level. One player is it: the one the host names, as
`/tag Luigi`, or one chosen at random among those in a level.

- **The head start.** For ten seconds the Mario of whoever is it is held still, and nothing
  tags.
- **Tagging.** Whoever is it passes it on by touching another player, decided by the server
  from where it has the two as in hide-and-seek, or by a punch or kick that lands on them. The
  player tagged may not tag back the one who tagged them for three seconds.
- **The end.** When time is up (3 minutes unless said, 1 to 30, as `5m`), whoever was it the
  longest in all loses, and the chat lists everyone's time as it, least first. Counting the
  whole game, not only who is it at the end, makes every minute matter.
- **Away.** Whoever is it and has no Mario in a level for ten seconds, at a menu or with their
  connection lost, has it passed to someone in a level at random; the time until then counts
  as theirs. Anyone else's time out of a level beyond 30 seconds in all counts as time it, so
  a menu is no place to hide. A player who joins plays at once, starting with the least time
  as it anyone has; a player back within two minutes keeps their time, and is still it if they
  were. One who leaves for good still counts: if they were it, it passes at once, and their
  time out of a level goes on counting, so the result can name them, marked as having left. One
  who comes back under the same name, as after starting their game again, takes up their time
  again. The game ends when fewer than two are left playing.

While a game runs, whoever is it wears orange and nobody else may, and warps are off for
everyone. No punch of whoever is it, or on them, lands during the head start. Nothing is hidden
in tag; a program changed not to hold its player still gains the head start's seconds.

## Bots

A program on your PC can play a game with you as a player: follow you about, chat, or map the
game's warps. Everything for bots is on the panel's **Bots** page:

- **Let a bot play your game** lets a bot connect to your own game while you are in a session.
- **Bot games** starts more games beside yours while you are in a session, from 1 to 8, each a
  player of its own for a bot to play. Each opens in a small window (640 by 480), is muted,
  ignores your controller, keeps its save in the panel's `bot-games/saves`, apart from yours,
  and costs about a tenth of a processor core and 600 MB of memory. With **Follow you**, their
  Marios get into the game and follow yours by themselves until a bot takes over. They close
  when you stop them or leave.

When a bot connects to a game, that game's player says so in the chat by itself, "A bot is
playing my game now.", so that everyone in the session knows. A session can have bots turned
off, by its server's settings, its server's owner or its host (`/forbid bots`): no bot can
then connect, one
playing is let go and told why, and bot games are not started, or leave.

A language model such as Claude can be the bot with no program written: `b3313-bridge mcp`,
beside the panel, is an MCP server that gives it the game as tools, to look around, see the
game's picture, take an area's exits and talk in the chat. The Bots page has the command that
tells Claude of it, ready to copy. What a model is shown of the game goes to its maker, and
its use is paid for as any other: BOTS.md says what that is, and how to run one safely among
other players.

[BOTS.md](BOTS.md) explains how to set that up and how to write a bot.

## What the panel changes in your emulator

When the panel starts the game, it changes a few RetroArch settings to keep everyone's games
in step. These changes apply only to that run. Your own settings file is never touched, and
games you start from Parallel Launcher work as they always have. To see the exact list for
your PC, open **Show what changes** under **Game** on the **Play** page.

| Change | Why |
|---|---|
| Sound is on, and the game keeps time by it | RetroArch paces the game by its sound. With sound off, the game runs at over twice its normal speed. You can still turn the volume down or mute it |
| Run-ahead, preemptive frames and rewind are off, and no saved state loads at startup | Each of these would put your game at a different moment from everyone else's |
| Hotkeys for loading states, rewinding, frame stepping, fast forward, slow motion, run-ahead and preemptive frames do nothing | A game that jumps in time or changes speed falls out of step with the others |
| The key that closes the emulator must be pressed twice | In Parallel Launcher's settings, that key is Escape, which also closes the chat line you're typing |
| Your hotkeys on keys you type with do nothing, and those on Escape but the one that closes the emulator | Otherwise typing a chat message would trigger them (for example, P pauses and ~ resets), and Escape, which closes the line, would open the menu or pause if those were on it. This applies only while typing in the game, or the minimap's key, is on in **Preferences** |
| RetroArch takes no commands over the network | It would accept them from any PC on your network |
| RetroArch doesn't save its settings when it closes | So none of these changes reaches your own settings |
| On a server that keeps the save its players play, the game is started with a save of that server's, kept in a folder of the panel's and begun empty, and the game is closed when you leave the session | Your own save is then never opened: nothing the server's players got is added to it, and nothing is taken from it. See [Your save file](#your-save-file) |
| On a Linux desktop with Wayland, the game opens as an X11 window, through XWayland | Wayland lets no program read the keys typed into another's window. Through XWayland, the panel can read the keys you type the chat with in the game |

If you start the emulator yourself instead, none of this is done, and you should chat from the
panel or move the emulator's hotkeys off the typing keys first.

## How it works

B3313 was made for one player, so this project adds three pieces around it:

- **The multiplayer ROM.** The panel patches your copy of B3313 with extra code that draws the
  other players' Marios and shares objects such as enemies and coins. The rest of the game is
  left exactly as it was.
- **The bridge,** which runs inside the panel, or on its own as `b3313-bridge`, which sets the
  game up, joins and hosts from a command line (`b3313-bridge --help`). It reads the game's
  memory in the emulator, sends
  your Mario's state and what happens around you to the server, and writes back what the other
  players are doing.
- **The server,** which passes everything between the players in a session and enforces the
  roles and rules. The panel can run one, or you can run `b3313-server` on its own, on Windows
  or as a Linux service ([HOSTING.md](HOSTING.md#running-a-server-without-the-panel)).

All traffic between players and the server is encrypted. Every server also has its own key,
which invites carry so that your panel connects to the right server and nobody else's.

## Known limits

This project is offered as it is, for anyone to try. There's no promise of support, fixes or
further development, and nobody is expected to report problems. You're free to use, change and
share it (see [License](#license)).

So far it has been tested mostly by programs that run two games side by side on one PC and
check what each one shows of the other, and played with other people only a little. Things that
haven't been tried include:

- **Playing with more than two people,** except with simulated players.
- **Most of the game, by people.** Two linked games that play themselves have been taken
  through the levels of all three versions, an area at a time, to see that neither stops
  and that each shows the other, as far as a warp reaches: some areas send Mario on to
  another level as he arrives, and what lies past them was not seen. That is not play.
  B3313 has traps of its own that stop the game on purpose, such as a 1-up in level 7: those
  stop it in a session as they do alone, and `/warp` refuses the areas known to stop the
  game as Mario arrives.
- **The 1.0.2 versions,** by people, beyond a little. They were added later, and their
  engine's source code isn't public.
- **Opening the port automatically over the internet.** Only a router that refuses has been
  tested. Forwarding the port by hand is the fallback (see [HOSTING.md](HOSTING.md)).
- **Non-US keyboards,** and the AltGr key, for typing in the game's chat.
- **Linux on a real desktop.** The panel, the bridge and the server have been run on Linux only
  inside a virtual display on Windows (WSL), where a Linux game and a Windows game shared a
  session and the Linux player typed in the chat. Wayland, the Flatpak of Parallel Launcher,
  and the panel's window on a real graphics card have not been tried.

Every game in a session must be the same version of B3313, built by the same version of this
program. The panel builds the game for you, and warns you if the game that's running is a
different one.

Your program and the server's must also be versions that play together. A release that says
in [CHANGELOG.md](CHANGELOG.md) that it does not play with the ones before needs everyone,
the server's owner too, to update. Until they do, the panel says which of the two is older.

## For developers

[BUILDING.md](BUILDING.md) explains how to build the programs and the multiplayer ROMs, run
the tests, and add support for another version of B3313. [CHANGELOG.md](CHANGELOG.md) lists
what changed in each release.

## License

This project's own code is under the BSD Zero Clause License ([LICENSE.txt](LICENSE.txt)): do
anything you like with it, with no warranty of any kind. [NOTICE.md](NOTICE.md) lists what it
is built from, including Troll Engine's license, which covers the multiplayer ROM patches.
