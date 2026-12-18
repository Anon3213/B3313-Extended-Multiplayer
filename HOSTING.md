# Hosting a B3313 Extended Multiplayer server

This page is for whoever runs a server. To get started quickly, follow "Or host your own" in
the [README](README.md#3-or-host-your-own). This page covers the rest: letting players in over
the internet, your server's key, running a server without the panel, and moderating a session.

## Hosting from the panel

The panel runs the server inside itself, so there's nothing else to install.

1. On **Server settings**, choose the session's settings. The most useful ones are
   **Password** (empty lets anyone join; traffic is encrypted either way) and
   **Player limit** (up to 16, for each version of the game: see
   [A session for each version](#a-session-for-each-version)). You can save them to a file and
   open that file again later.
2. On **Overview**, set **Listen address**:
   - `127.0.0.1:41313` lets in games on this PC only. It's the default, so nobody else can
     join by accident.
   - `0.0.0.0:41313` lets in other machines, on your network and over the internet.
3. Select **Start server**.
4. Under **Invite players**, copy one of the following and send it to your players:
   - **Full invite:** the address, the password and short instructions.
   - **Address + password:** just those two.
   - **Address:** only the address, if you'd rather give out the password some other way.

   What you copy also carries your server's key (see [Your server's key](#your-servers-key)).
5. On **Play**, select **This PC's server**, which fills in your own server, and join it. Your
   player becomes the host automatically.

**Restart** restarts the server with new settings. Players' games carry on alone and
reconnect by themselves. **Stop server** ends the session for everyone, as does `/end` from
the host, unless players of another version are on the server too: then it ends only the
host's own session.

## Letting players in over the internet

When the server listens on your home network (on `0.0.0.0`, or on this PC's own address there),
the panel asks your router to open the server's port
(UPnP) and puts your public address in the invite. **Overview** tells you whether that worked.
`b3313-server` does the same unless its `open_port` setting is `no`, and says in its log
whether it worked.

If your router refuses, you have two options:

- Forward the server's **UDP** port (41313 unless you changed it) to your PC in your router's
  settings.
- Run `b3313-server` on a machine that players can reach, such as a rented server (see
  [Running a server without the panel](#running-a-server-without-the-panel)).

Players who join can see the server's IP address.

The server keeps out password guessers: five wrong passwords from one address, each within a
minute of the last, keep that address out for a minute, and for IPv6 its whole network of 64
bits. Meanwhile even the right password from there is refused, and the player is told their
password is wrong or was tried wrong too often from their network. A join with the right
password clears the count.

### If your address changes

Most home internet connections get a new address from time to time. When yours changes, send
your players a new invite. Their panels recognize your server by its key, so it simply
replaces the old entry in their recent servers.

If you have a domain name that follows your address (dynamic DNS, which many routers can keep
up to date), type it under **Name for invites** on **Overview**, or as `invite_address` in
`b3313-server`'s settings. Invites then use that name in
place of the address and keep working when the address changes. Players already in a session
find the server again by themselves. The name must point to your public address, and your
router must still let the server's port in.

## Your server's key

Every server has a key of its own, made the first time it runs. An invite carries it after a
`#` at the end of the server's address. With it, a player's panel connects only to your server
and refuses anything else that answers at that address. The password alone can't do that,
because every player knows it.

- The key is kept in a file called `server.key`. The panel keeps it in
  `%APPDATA%\B3313 Extended Multiplayer` on Windows and
  `~/.local/share/b3313-extended-multiplayer` on Linux. `b3313-server` keeps it beside its
  settings file, or
  in the folder it was started from; installed as a service on Linux, in
  `/var/lib/b3313-server`. The **Key file** setting, under **Advanced** in **Server settings**,
  chooses another place.
- **Keep this file** to stay the same server. To move your server to another PC, copy the file
  there.
- **Show it to nobody.** Whoever has it can pretend to be your server.
- If it's lost, the server makes a new key, and your players will need a new invite.

## Running a server without the panel

`b3313-server` does everything the panel's hosting does, from a terminal or as a service: the
same settings, commands, bans, key and invites. The players' downloads include it,
`b3313-server.exe` on Windows and `b3313-server` on Linux. Each release also has Linux versions
of it alone for a machine players can reach, such as a rented server:
`b3313-server-v<version>-linux-x64.tar.gz`, and `-linux-arm64.tar.gz` for ARM servers. They are
built to run on any distribution.

Players need a version of the program that plays with the server's. When a release says in
the changelog that it does not play with the ones before, update the server with it: a player
whose program is newer or older than the server's is told which, and cannot join.

### On a Linux server, as a service

With systemd, which most distributions have, the download sets itself up as a service that
starts when the machine does:

```
tar -xzf b3313-server-v<version>-linux-x64.tar.gz
cd b3313-server-v<version>-linux-x64
sudo ./install.sh
```

Then:

1. Set a **password** (and a **host password**, if a player should be the host) in
   `/etc/b3313-server/server.conf`. Apply the changes with `sudo systemctl reload b3313-server`,
   which restarts the session; players' games join again by themselves.
2. Let the server's port through the firewall, for example `sudo ufw allow 41313/udp`.
3. Give players the join code, which the log shows: `journalctl -u b3313-server -f`.

To moderate, open the server's console with `sudo b3313-server-console`. It shows the log and
takes the commands below until Ctrl+D. Or give a single command: `sudo b3313-server-console
status`. As a service, the server starts a fresh session after `end`, or a host's `/end`; `sudo
systemctl stop b3313-server` stops it.

The key and the ban list are kept in `/var/lib/b3313-server`. Running `install.sh` from a newer
download upgrades the server and keeps your settings, key and bans. To remove the server, run
`sudo systemctl disable --now b3313-server.socket b3313-server`, then delete
`/usr/local/bin/b3313-server*`, `/etc/systemd/system/b3313-server.*`, `/etc/b3313-server`,
`/var/lib/b3313-server`, `/var/log/b3313-server` and `/usr/local/share/doc/b3313-server`, and
remove its user with `sudo userdel b3313`.

### From a terminal

Write a settings file, edit it, then start the server with it:

```
b3313-server --init server.conf
b3313-server --config server.conf
```

`server.example.conf`, which comes with the server (and is in this repository at
[`server/server.example.conf`](server/server.example.conf)), lists every setting with its
default and allowed range. A few are read by `b3313-server` alone; the panel keeps its own for
them:

| Setting | What it does |
|---|---|
| `listen` | The address and port to listen on. `127.0.0.1:41313` (the default) lets in games on this machine only; `0.0.0.0:41313` lets in others. An address given on the command line takes its place. |
| `invite_address` | Where players reach the server, for the join code: a domain name that follows your address, or the machine's public address. Left empty, the server finds one. |
| `open_port` | `yes` asks your router to open the port, as the panel does; `no` leaves it to you. A server on a public address doesn't ask. |
| `log_file` | A file every line of the log is added to, with its date and time. |
| `reports` | `yes` adds each player's link and the server's tick times to the log every 10 seconds; `list` and `status` show the latest whenever you ask. |

`b3313-server --check --config server.conf` checks a settings file without starting the server.
When the server starts, it says who can join and prints the join code (your address, `#`, and
the key) to give your players; `invite` prints it again.

Ctrl+C, or a stop from a service manager (SIGTERM), ends the session for everyone. To keep a
server running after you close the terminal, run it in `tmux` or `screen`, or as a service. On
Linux, closing the terminal ends the session as Ctrl+C does, and SIGHUP to a server whose input
is not a terminal, such as a service, restarts it with its settings read again, as `restart`
does.

A server run this way has no host until you name one with `host <player>`, or a player joins
with its `host_password`: they open **Advanced** on the panel's **Play** page and type it
under **Host password**, or give it to the command-line bridge as `B3313_HOST_PASSWORD`. A
host password is at most 64 plain characters (letters, digits, punctuation and spaces): the
server refuses another in its settings, and a player's program refuses it before it starts
the game.

### Hosting and playing from one command line

`b3313-bridge host` hosts a session inside the bridge and joins it as its host, as the panel
does when you host and play: `b3313-bridge host 0.0.0.0:41313 --config server.conf`. Like
`b3313-server`, it asks your router to open the port unless `open_port` is `no`, and prints the
join code to give your players, naming `invite_address` if you set one. Lines you type after a
`!` are the server's console
commands, such as `!status`; other lines go to the chat. `b3313-bridge --help` lists its other
options. It keeps the server's key where the panel does, not beside the settings file as
`b3313-server` does, unless the settings name a `key_file`: to host the same server with
either, set `key_file` to the same file.

## A session for each version

B3313's versions have different levels, so their players can't share a session. A server
therefore has a session for each version, all at once, and puts each player who joins into the
one for their game. Each is made when its first player joins.

- Every session has its own players, player numbers, host and chat. Two players in two
  sessions can both be player 3.
- **Player limit** is each session's: with the three versions and a limit of 16, up to 48
  players.
- The password, the host password, the bans and the server's key are the whole server's. A
  ban keeps an address out of every session. So a host or moderator can't `/ban` a player
  whose address a player of another version also plays from, or lost their connection from
  a moment ago and may come back to: they are told so, and can `/kick` them, and you can
  still ban the address.
- A game whose version the server doesn't know (a version added in a newer release) joins one
  more session, shared by all such games, which plays one of them at a time.

In the log, a line about one session begins with the word for its version: `a2ae` for
Unabandoned A2 Anniversary Edition, `v102h3` for 1.0.2 hotfix 3, `v102h3ua` for 1.0.2 hotfix 3
with Unabandoned tweaks, and `other` for a version the server doesn't know.

```
a2ae: Player 3 joined from 203.0.113.7:50211
v102h3: Player 0 left
```

The panel's **Players** page lists the players of every session together, and marks each
with its version's word while players of more than one version are there.

### Shared progress

What a session's players collect together (stars, keys, switches and doors) is shared: given
to everyone in the session, and to whoever joins. You choose what becomes of it under
**Shared progress** on the panel's **Server settings**, or with `progress` in
`b3313-server`'s settings:

| Panel | `progress =` | Where it lives | What players' own saves get |
|---|---|---|---|
| **Forgotten when the server stops** | `forget` | In the server's memory, until it stops | Everything shared, added for good |
| **Kept by the server** | `keep` | Also in a file beside the server's key, so it is still given out after the server stops and starts | Everything shared, added for good |
| **The server's own save** | `own` | Only in that file: the server's save is the one played | Nothing: they are never opened |

The first is how a server always worked, and is the default. It suits a group that plays
together and wants to keep what it collects.

**Kept by the server** suits the same group across many evenings. The files are
`progress-a2ae.save`, `progress-v102h3.save` and `progress-v102h3ua.save`, one for each
version. A save the server cannot write, as while another program holds it, is tried again
every few seconds; the log says so when it begins, once a minute while it lasts, and when the
save is written again.

Beside each save the server keeps `stars-<version>.txt`, the stars players' games have shown
it, which [races and hunts](#games) go by: each star a player collected, and each star an
area placed as a player arrived. It also keeps there each level and area a player's warp
reached, which "Where am I?" takes its rounds to. The server cannot read which stars a save
holds from the save itself, so this list begins when players of this version first play
there. It is kept where the save is, and under `forget` only until the server stops. A file
the server cannot read is left as it is and said in the log, and the list is then kept only
until the server stops. One it cannot write is tried again every few seconds, and the log
says so.

The list holds at most 32 stars an area and 1024 a version. Once full, a new star takes the
place of the one seen longest ago that nobody collected, so stars a changed program made up
cannot keep real ones out; a star someone collected stays. To empty the list alone, keeping
the shared progress and the session, type `reset stars` at the console or after a `/` in the
**Server chat**, or a version's word first for one alone, as `a2ae reset stars`.

**The server's own save** suits a public server that strangers drop into: a visitor's own
save is left exactly as it was. With it:

- Each player's program asks the server before it starts the game, and starts it with a save
  of the server's that begins empty. The server fills it in as they join.
- What players collect is the server's alone. It is in nobody's own save, and does not follow
  a player to another server.
- A player's game is closed when they leave the session, and one already running when they
  join must be closed first, as it was started with another save.

To empty the shared progress:

- In the panel, select **Empty shared progress…** under those buttons. It empties every
  version's, whether the server is running or not.
- At `b3313-server`'s console, or after a `/` in the panel's **Server chat**, type `reset` for
  every version, or a version's word first for one alone, as `v102h3 reset`.

Emptying ends the session for whoever is in it, and they can join again straight away. It has
to: a game left in the session would hand the old progress back. It empties the list of stars
too. If the save file cannot be emptied, as while another program holds it, nothing is
emptied and the session plays on; the log says why, and you can try again.

- Where players play their own saves (`forget` and `keep`), it takes nothing from them:
  players who were there keep what they collected, but it is no longer given to others.
- Where the save is the server's (`own`), everyone starts from nothing. A game still open
  from before the save was emptied is not let back in until it is started again.

## Moderating a session

There are two roles in charge of a session, and they're easy to confuse:

- The **server owner** runs the server and can do everything, from outside the game. They
  don't need to be playing. Their chat messages are marked `[Server]`.
- The **host** is one of the players, marked with a gold crown. They can appoint moderators,
  remove players, hand the host role on, turn the session's rules off or on, start and end
  games, start, stop and reset the timer, and end the session, all from the chat.

When you host from the panel and join your own server, you are both: you speak as `[Server]`
in the panel's **Server chat**, and as yourself, wearing the crown, on **Play** and in the
game.

Players can move their own Mario anywhere with `/warp`, `/goto` and `/follow`, and a player may
let a bot play their game (see [BOTS.md](BOTS.md)). Each player's own program carries these out;
a bot is a player like any other, and can be kicked or banned like one. Players can also
punch, kick and trip each other.

### Warps, bots and hits

A session allows all three unless you or its host say otherwise:

- **In the settings,** `allow_warps = no`, `allow_bots = no` and `allow_hits = no` (on the
  panel's **Server settings** page, **Warps** and **Bots** under **Session**, and **Hits between
  players** under **Combat**) turn them off in every session from its start.
- **During a session,** the host types `/forbid warps`, `/forbid bots` or `/forbid hits` in
  the chat, and `/allow warps`, `/allow bots` or `/allow hits` to allow them again; you type
  the same without the slash at the console (`forbid bots`, or `a2ae forbid bots` for one
  version's session). Without a version's word it is for every session, and for those begun
  later until the server stops; the settings file is not changed. `status` says what each
  session allows, and anyone can type `/rules` in the chat.

### How the game plays

As sm64coopdx's host settings, five settings change how each player's game plays in a session.
Each is as the game plays alone unless you or its host say otherwise:

- `bumping` (yes): players push each other.
- `knockback` (normal): how hard a player's hit throws another, `weak`, `normal` or `strong`.
- `on_star` (leave): `stay` keeps a player in the level after a star, with the dance the game
  plays for a star that leaves no level; a grand star still ends the game.
- `pause_anywhere` (no): `yes` lets Start pause while Mario cannot be touched or a warp fades;
  never in a dialog.
- `nametags` (yes): names drawn over the other players.

Set them in the settings file, or on the panel's **Server settings** page under **Game
settings**, for every session from its start. During a session the host types
`/setting knockback strong` in the chat, and you type `setting knockback strong` at the console
(or `a2ae setting knockback strong` for one version's session); `/settings` lists them. Each
player's own game plays by them, so a game changed to ignore them can; players of a version of
this project that does not know them play as the game plays alone.

### Mods

The recompiled game runs Lua mods made for sm64coopdx, and the server shares what each mod
keeps (its sync tables) and the messages it sends between the games that run the same mod.
The server only keeps and passes on what the games write, in one order for everyone, so every
game running a mod holds the same tables. Two rules, set and changed as those above, decide it:

- `allow_mods` (**Mods' shared data** under **Mods**; `/forbid mods`): turned off, the server
  shares nothing of any mod, and each game plays its mods alone.
- `allow_modwrites` (**Who writes a mod's tables**; `/forbid modwrites`): turned off, the server
  takes a game's writes to its own player's table alone, and to a mod's global table only from
  the game that is the mod's authority, the one longest in it. So no player's game can change
  another's state. sm64coopdx lets any game write any table, which is the default here too.

The server enforces both itself, so no player's program can get around them.

A server can also offer mods to the players who lack them. Set `mods_folder` (**Mods
offered** under **Advanced** on the panel's **Server settings**) to a folder laid out as the
game's `lua-mods`: each mod a `.lua` file or a folder with a `main.lua`, and a `disabled.txt`
naming those not to offer, a line each. Only mods made of Lua files alone are offered, at most
32 of them, 1 MB each and 4 MB in all; the log says which were passed over and why. The folder
is read as the server starts, so restart it after changing its mods. Each player chooses which
to take, as their game joins: a mod taken runs in their recompiled game for that session, in
place of their own of the same name, and their own mods and saves are never changed. Players
in the emulator get none. Nothing obliges a player to take a mod to join.

Everyone in the session is told in the chat when one changes, and a player who joins is told
if any is turned off. With warps turned off, `/warp`, `/goto` and `/follow` are refused and
one under way stops, and so are a bot's `warp`, `goto`, `follow`, `exit` and `teleport`; a bot
may still walk Mario, press his buttons and heal him. With bots turned off, no bot can connect
to any player's game, one playing is let go and told why, and the panel's bot games are not
started, or leave.

The server cannot enforce the rules on warps and bots: it sees where each player's Mario is,
and a warp looks like a painting or a door to it. Each player's own copy of this program obeys the rules it is sent, so
they hold for everyone who plays with the program as released. A program changed to ignore them
could, as a cheat could move Mario anywhere before; the movement checks still flag a jump
within an area, and a player who breaks the agreement can be kicked or banned.

Hits are different, as every hit passes through the server, which already checks each one's
reach and rate. With hits turned off the server itself refuses them, so even a changed program
cannot hit anyone, and they are not written in the log. Only the hits a game being played
counts still land, so that the game can be played: a hunter's on a runner in a hunt, a seeker's
on a hider while seeking in hide-and-seek, and a hit of whoever is it in tag. Every other hit
is refused during those games too, such as one between two hunters or a hider's on a seeker.
Players still bump into each other, which each player's own game does without the server.

### Games

A session can play a game of hide-and-seek, which the host starts with `/hide` and ends with
`/endgame` (the [README](README.md#hide-and-seek) has its rules). You do the same at the
console with `hide` and `endgame`: `hide Luigi 45s 8m` has Luigi among the first seekers, with 45 seconds
to hide and 8 minutes to seek; the rest of them, or all with no player named, are chosen at
random among the players in a level. While
a game runs, warps are off in that session whatever you or the host chose, and are as last
chosen once it ends; a `forbid` or `allow` meanwhile is kept for then. What the game says in the
chat goes to the log too, marked `Game:`, among the **Gameplay** lines.

The server decides who is found, from where it has each player, and sends a seeker where a
hider is only while the two are in the same area and the seekers seek. A seeker's program
hides the rest, the names, the minimap's marks and the player list's names, as each player's own
program obeys the rules: one changed could show a hider in its own area, though never one
elsewhere.

A session can also race to one star, which the host starts with `/race` (the
[README](README.md#a-race-to-one-star) has its rules), and you with `race` at the console:
`race 15m` lasts 15 minutes (2 to 30, 10 unless given), `race new` is for a star seen and
never collected, and `race many` races to one star after another, the most stars winning.
The race is for one of the stars in the list kept beside the save (see
[Shared progress](#shared-progress)); with none of the kind asked for, it says so. The chat,
and so the log, tells only hints until the race is over, and then where the star was.

A player's program tells the server when their Mario takes a star. It counts, for the race and
for the list, only if the server has that player's Mario in the star's area, running, and beside
where the star is; one that does not is logged among the **Flags**. So a program changed to
claim the star must still get its Mario there, which with warps it ignores is quick once it
knows the area. It can also list stars that are not there, in the area it is in: a race for
one would end with nobody winning, and `reset stars` empties the list. A collection a game refused,
as away from where the star is, does not move the star in the list.

A session can also play a hunt, which the host starts with `/hunt` (the
[README](README.md#a-hunt) has its rules), and you with `hunt` at the console:
`hunt Luigi, Peach 5 stars 0 lives 30m` has Luigi and Peach run until they have collected five
stars between them, with no life to spare, for 30 minutes at most. The stars count by the same
check as a race's, judged by the list as it was when the hunt began: a star the server did
not know of then counts where the runner's program says it was, beside their Mario, but only
one such star in each area.

A session can also play "Where am I?", which the host starts with `/whereami` (the
[README](README.md#where-am-i) has its rules), and you with `whereami` at the console, from
where the first player listed in a place a warp has reached stands: `whereami 5 rounds 20s
6m` plays five rounds, each showing a place for 20 seconds and leaving six minutes to find
it. Its places are the levels
and areas a player's warp has reached, which the server keeps with its stars (below): until it
has some, `whereami` asks players to `/warp` to a few places first.

A session can also play tag, which the host starts with `/tag` (the
[README](README.md#tag) has its rules), and you with `tag` at the console: `tag Luigi 5m` has
Luigi be it first, in a game of five minutes, and whoever was it the longest loses. Touches are
judged by the server from where it has the two players, as hide-and-seek's finds are.

### Commands for the server owner

Type these into `b3313-server`'s console, or after a `/` in the panel's **Server chat** (on
the **Players** page). The panel's **Players** and **Bans** pages do the same with buttons.

| Command | What it does |
|---|---|
| `list` | Lists who is in the session: numbers, names, roles, addresses, how long they've been in, and their connection |
| `status` | Sums the session up: players, the host, the game, tick times, traffic, password, bans, and which rules are allowed |
| `kick <player>` | Removes a player |
| `ban <player or IP>` | Removes a player and keeps their IP address out; nothing is kept for anyone whose connection dropped there |
| `unban <IP>` | Lets a banned IP address in again |
| `bans` | Lists the banned IP addresses |
| `mod <player>`, `unmod <player>` | Makes a player a moderator, or an ordinary player again |
| `host <player>` | Makes a player the host |
| `forbid <rule>`, `allow <rule>` | Turns a rule off, or allows it again: `warps`, `bots`, `hits` (see [Warps, bots and hits](#warps-bots-and-hits)), `mods` or `modwrites` (see [Mods](#mods)) |
| `settings` | Says how the game plays in the session: bumping, knockback, what a star does, pausing anywhere and nametags |
| `setting <name> <value>` | Changes one of those, as the host's `/setting` does: `bumping`, `knockback`, `on_star`, `pause_anywhere` or `nametags` (see [How the game plays](#how-the-game-plays)) |
| `hide [player] [30s] [3m]`, `race [10m] [new] [many]`, `hunt [players] [2 runners] [3 stars] [1 life] [20m]`, `whereami [3 rounds] [15s] [4m]`, `tag [player] [3m]`, `endgame` | Starts a game of hide-and-seek, a race to one star, a hunt, "Where am I?" or tag, or ends the one being played (see [Games](#games)) |
| `timer [start \| stop \| reset]` | Says what the session's timer reads and each player's stars since it was reset, or starts it, stops it, or sets it back to 0:00, running, with stars counted afresh |
| `say <message>` | Sends a message to everyone as `[Server]` |
| `reset` | Empties the shared progress, kept or not, and the list of stars found, and ends the session for whoever is in it (see [Shared progress](#shared-progress)) |
| `reset stars` | Empties the list of stars found and places reached alone; the session and the shared progress go on |
| `invite` | Shows who can join and the join code to give players (in the panel, the Overview's **Invite players** does this) |
| `restart` | Reads the settings file again and restarts the server with them; players' games join again by themselves. The server keeps running as it was if the settings have a mistake |
| `end` | Ends every session and stops the server (installed as a Linux service, the service starts it afresh) |

`<player>` is a number from `list`, or a name. A name nobody has, or a number nobody holds, makes
the command fail and say so. A number is given to the next player who joins after its holder
leaves, so look at `list` again before acting on an old one. Bans last until the server stops, unless
the **Ban file** setting names a file to keep them in.

A ban of an IPv6 address keeps out its whole network of 64 bits (`2001:db8:0:7::/64` for
`2001:db8:0:7::5`), since one machine is commonly given all of it and can join from any of its
addresses. `bans` shows each such network beside its address, and `unban` with any address of
it lets the network in again.

To mean one version's session, begin the command with that version's word: `a2ae kick 3`,
`v102h3 list`, `v102h3ua say back in five`, `a2ae end`.

- Without a word, `list`, `status`, `say`, `reset`, `reset stars`, `allow`, `forbid` and
  `setting` are for every session.
- A command that names a player by number needs the word only while players of more than one
  version are there, since each session has its own numbers. The server then asks for it. A
  player named by name is found in whichever session they are in. `hide`, `race`, `hunt`,
  `whereami`, `tag`, `endgame` and `timer` need the word as a command naming a player by
  number does.
- With a word, `end` ends that one session: its players are told, and the next to join that
  version begins it afresh. The server goes on running.

A host's `/end` in the chat ends their own session. The server stops with it only if nobody is
playing in any other session.

The players' own chat commands are listed in the
[README](README.md#roles-and-chat-commands).

### How the host is chosen

A session has one host at a time.

- The first player to join with the server's host password becomes the host and keeps the
  role. Anyone who joins with the same password later is an ordinary player, and both they and
  the server owner are told about it. (When you host from the panel, it makes up a host
  password for you and uses it when you join, so you don't need to set one.)
- The host can hand the role to another player with `/host <player>`, and is then an ordinary
  player.
- If the host's connection drops, the role is kept for them for two minutes, the time their
  game tries to reconnect, and they have it back when it does, whatever their address is by
  then. Nobody else can take it meanwhile, even with the host password, unless you name
  someone with `host <player>`, or ban the IP address the host's connection dropped from.
- If the host leaves, or the two minutes pass, the role goes to the player longest in the
  session who joined with the host password, if one did. Otherwise the session has no host
  until the server owner names one, or a player joins with the host password.

Moderators keep their role until they leave the session, and, like the host, get it back if
their connection drops and their game reconnects within two minutes. The same goes for every
name a player chose: nobody else can take it while its player may still come back. After a
server restart nothing is kept: everyone joins it as new.

A player whose game or panel was restarted in those two minutes has lost what proved who they
were. They get their name back by joining from the same IP address as before, and the host's
role only by joining with the host password, as anyone would; a moderator is an ordinary
player until someone makes them one again. Someone else playing from that address could take
the name the same way, which is why nothing more comes back like this.
