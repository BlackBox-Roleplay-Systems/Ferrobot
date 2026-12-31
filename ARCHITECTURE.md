# Architecture

Ferrobot is a Cargo workspace: the Second Life client is a library (`ferro-client`), and the bot
(`ferrobot`) is its settings, its relog loop and its services on top of it.

## Today

```
crates/
  llsd/       ferro-llsd   LLSD values: XML, binary and notation codecs (from Aurora Viewer)
  msg/        ferro-msg    UDP message system: packet framing, zerocoding, typed messages generated
                           at build time from message_template.msg (from Aurora Viewer)
  client/     ferro-client the Second Life client, as a library: no settings, no HTTP API
    src/lib.rs             Client: requests with replies, events, state; Network: the network task
    src/login.rs           XML-RPC login (login_to_simulator), the home location
    src/grid.rs            what kind of grid this is (GridKind: OpenSim, Unknown, SecondLife), for
                           the Second Life guard: from the login address, then stricter from the grid
    src/xmlrpc.rs          the XML-RPC codec of the login
    src/circuit.rs         reliable UDP circuit: sequence numbers, acks, resends, duplicates
    src/caps.rs            the seed capability and the EventQueueGet long poll
    src/network/mod.rs     one session in one region: connect sequence, keep-alive, incoming
                           messages, requests, teleports, logout
    src/network/neighbours.rs  circuits to neighbour regions (child agents), when asked for:
                           EnableSimulator, their event queues, crossings over an open circuit
                           (from Aurora's session); the region a move left, kept until the arrival
                           to go back to when the new region never confirms it
    src/network/groups.rs  group requests and replies (from Aurora's session_groups.rs)
    src/groups.rs          group data: roles, members, pairs, titles (from Aurora's groups.rs)
    src/group_api.rs       the client's group requests, the member list cache
    src/inventory.rs       inventory data, fetch bodies and answers (from Aurora's inventory.rs)
    src/inventory_api.rs   folders, items, gifts, moves; network/inventory.rs sends them
    src/ais.rs             AIS v3 as the viewer's llaisapi.cpp: requests shaped as AISAPI's, and
                           the viewer's model of the inventory that AISUpdate's parse keeps
    src/ais_api.rs         AIS over HTTP: a request sent and applied, the viewer's background
                           fetch, thumbnail uploads (InventoryThumbnailUpload)
    src/events.rs          what the client reports (Event, chat, IMs)
    src/faults.rs          messages dropped on purpose, for tests (the `faults` feature)
    src/state.rs           what it keeps: who and where the bot is, its groups, its health
    src/names.rs           key <-> name cache
    src/region_restart.rs  region restart notices (from Aurora)
    src/objects.rs         where objects and the bot stand, from the object updates; their owners
                           and names, from ObjectProperties, asked at Area Search's pace (from Aurora)
    src/transfer.rs        protected asset downloads (TransferRequest) and notecard text (from Aurora)
    src/mutes.rs           the mute list: its download by xfer and its file (from Aurora)
    src/scripts.rs         scripts: sources saved and compiled (UpdateScriptAgent, UpdateScriptTask),
                           an object's contents, a script's running state (from Aurora);
                           network/scripts.rs sends and reads them
    src/parcels.rs         a parcel's record (ParcelProperties) and its update (from Aurora)
    src/estate.rs          the estate's info, access lists and changes (from Aurora)
    src/terrain.rs         a terrain RAW file and its upload by xfer (from Aurora)
    src/land.rs            the ground's height (LayerData patches, from Aurora) and the parcel overlay
    src/gesture.rs         gesture assets (from Aurora) and their playing
    src/profile.rs         avatar profiles and picks (AgentProfile, AvatarPropertiesReply)
    src/upload.rs          asset uploads through NewFileAgentInventory (from Aurora)
    src/sound.rs           an Ogg Vorbis sound's pages and headers checked, never decoded
    src/outfit.rs          attachments and outfits, by the Current Outfit Folder's links
    src/walking.rs         keys held in the agent updates, following an avatar by the autopilot
  ferrobot/   ferrobot     the bot
    src/main.rs            settings, signals, the login / relog loop, exit codes
    src/config.rs          FERRO_* environment variables
    src/api/               SecondBot's HTTP API: POST /api/Run and /json, signatures (axum)
    src/commands/          SecondBot's commands, one module per area (info, avatars, groups, chat, movement…);
                           custom.rs: the operator's custom commands, their steps run through the
                           dispatcher with the caller's rights (commands::Caller)
    src/masters.rs         who the masters are, by name or by key
    src/grants.rs          what avatars were granted beyond the settings: AcceptNext, SetPermFlag
    src/dialogs.rs         script dialogs: kept, relayed, answered (SecondBot's DialogService)
    src/store.rs           key-value store, command history, counts, rate limit
    src/sl_guard.rs        the Second Life guard in the bot: what is off there, the floors of the
                           relog delay and the rate limit, the login's log line
    src/history.rs         what the bot heard: local chat, IM and group windows (SecondBot's store)
    src/smart_reply.rs     where a command's answer goes when it names a reply target
    src/inventory_updates.rs  items that come into the inventory, told to SetInventoryUpdate's targets
    src/event_output.rs    where SecondBot's events go (IM, channel, signed POST), its OnEvent JSON
    src/on_event.rs        commands on events: their settings, conditions, values, actions
    src/download.rs        files the commands fetch from a URL: http(s) only, bounded in size and time
    src/rlv/               RLV: "@" commands read, restrictions kept (mod.rs); the shared folder #RLV
                           (folders.rs); services/rlv.rs hears and does them (SecondBot's RLVService)
    src/discord/           the bot on a Discord server (twilight): its channels, both ways
    src/rabbit/            RabbitMQ (amqprs): the connection task, publishing, the signed queues read
    src/services/          one service per job, on the client's events (chat_log, chatgpt, events, health, homebound, im_commands, interactions, on_event, relays, restart, rlv, script_permissions, smtp)
    src/services/smtp.rs   e-mail through an SMTP server (lettre): SendEmail, e-mail reply targets,
                           alert and login mails (SecondBot's SmtpService)
    src/services/control.rs  the services that can be stopped, started and changed by name (SecondBot's service control)
    tests/testgrid.rs      the real bot, run as a process against the test grid
  probe/      ferro-probe  the test platform: teleports, crossings and land against real regions
    src/main.rs            the bots and their rounds, the exit code
    src/options.rs         the command line
    src/scenarios.rs       the scenarios: login, teleports, crossings, faults put in, restarts,
                           a seated crossing
    src/scenarios/land.rs  the land scenarios: divide, join, terraform, as owner, as visitor, faults
    src/scenarios/hg_content.rs  content made on another grid (Hypergrid), used back home
    src/scenarios/objects.rs  the bot's objects: made, moved, taken, rezzed, deleted, worn, kept
                           through a restart
    src/scenarios/inventory.rs  folders and items made and changed, a texture, a new login
    src/scenarios/ais.rs   AIS v3 through Tranquillity's operator checklist (checks 1 to 20), its
                           limits and tid retries, a relog and a region restart
    src/scenarios/social.rs  two avatars: chat, IMs, friendship, a teleport offer, a gift
    src/scenarios/scripts.rs  a script saved, put in a box, run, touched, a dialog, stop, start,
                           reset, a compile error
    src/scenarios/walk.rs  jumps and low steps, on a course the bot builds, measured by a script
    src/scenarios/combat.rs  Combat 2.0: damage to a box and the bot, a seat, the combat log, a death
    src/scenarios/combat_worn.rs  the same with a slow on_damage script worn: does the region go on?
    src/admin.rs           OpenSim's RemoteAdmin: accounts for the bots, region restarts
    src/survey/            `ferro-probe survey`, a read-only scorecard of a grid for its owner:
                           mod.rs (options, grids file, the run), wire.rs (the closed list of
                           HTTP reads, paced), tier0.rs (grid info, helo, Hypergrid links, TLS),
                           tier1.rs (one login: seed, SimulatorFeatures, handshake, logout, on a
                           closed list of UDP messages), tls.rs (a certificate's dates),
                           viewer.rs (the viewer's login options and capability names),
                           releases.rs and data/releases.json (the dated release table),
                           scorecard.rs (the verdicts, Markdown and JSON)
    src/judge.rs           a teleport's verdict, from where the avatar is afterwards
    src/report.rs          one JSON line per step, the table
  testgrid/   ferro-testgrid  a fake grid on localhost, for tests (ROADMAP phase 1)
    src/lib.rs             TestGrid: start, what the bot was seen doing, what the grid does to it
    src/login.rs           login_to_simulator, answered or refused as the grid does
    src/region.rs          the region's UDP side: circuits, handshake, arrival, pings, logout, kicks
    src/caps.rs            the seed capability and the held EventQueueGet poll
    src/ais.rs             a small AIS v3 (InventoryAPIv3), when GridConfig::ais is set
    src/http.rs, xmlrpc.rs a minimal HTTP/1.1 server (and files to download), the grid's side of
                           XML-RPC
    src/sound.rs           Ogg Vorbis files for the tests to serve
```

One tokio runtime. `Network::session` owns the UDP socket and the circuit, and `select!`s over the
socket, a 100 ms tick, the client's requests, the event queue's channel and the shutdown signal.

## Target (ROADMAP phase 2 onwards)

```
crates/
  llsd/        ferro-llsd      unchanged
  msg/         ferro-msg       unchanged
  client/      ferro-client    the Second Life client, as a library, no settings or HTTP:
    login, circuit, caps        (moved from ferrobot)
    network.rs                  the network task: socket, circuits per region, event queues
    region.rs                   regions: handshake, neighbours, crossings, teleports
    agent.rs                    the bot's own state: position, groups, appearance
    names.rs                    key <-> name, display names, cached
    groups.rs                   groups, roles, members, invites, ejects, role changes, group chat
    chat.rs, im.rs              local chat, IMs, group sessions
    friends.rs, inventory.rs, appearance.rs, parcels.rs, estate.rs …
    events.rs                   everything the client reports (a broadcast channel)
  testgrid/    ferro-testgrid  a fake grid on localhost, for tests (each feature adds its replies)
  ferrobot/    ferrobot        the bot: settings, services, the HTTP API
    api/                        /api/Run, SecondBot-compatible signed commands
    commands/                   one module per command area, like SecondBot's Commands/
    services/                   masters and interactions, homebound, relays, health
```

### How the pieces talk

- **The network task** owns the UDP socket, one circuit per region, and the event queues. Nothing
  else touches them.
- **Requests** go to it on an `mpsc` channel; each carries a `oneshot` for its answer. A command
  such as "the members of this role" sends the request and awaits the reply with a timeout: the
  network task matches the grid's answer (by request id) to the waiting caller.
- **Events** (chat, IMs, invites, region changes, disconnections) go out on a `broadcast` channel.
  Services subscribe to what they need.
- **State** the client keeps (groups, names, regions) lives in the client, behind small read
  methods, so that the API answers from memory when it can, like SecondBot's data store.

### Services under control

The optional services (relays, homebound, interactions, dialogs, Discord, the chat log) are
registered in `main.rs` with `services/control.rs`, which starts them before the login and stops,
starts and restarts them by name for SecondBot's EnableAndStartService, StopService and
RestartService (`commands/services.rs`). Each one gives a `Spec`, from a `spec()` function next to
its code:

- its name: SecondBot's (`RelayService`), or Ferrobot's own in the same style when SecondBot has
  no such service;
- the prefix of its settings (SecondBot's config file name: `relay` for `relay_count`) and the
  settings ChangeConfigValue may change (`<n>_` stands for a number). Never a setting that holds
  a secret: the control refuses those by their name anyway;
- `read`: its settings from a `config::Source` (the environment, under the values changed at
  runtime), an error for a wrong one. The functions of `config.rs` take that source;
- `run`: spawns its tasks with those settings (subscribing to the client's events now, not when
  the task first runs) and returns their handles, none when the settings leave it off.

Stopping aborts the tasks and waits until they are dropped; what a service must undo when it
stops (homebound's home, Discord's connection in `Ctx`) is held by a guard that its task owns. A
new service joins with its `spec()` and one line in `main.rs`'s list. What the operator reaches the
bot through (the login, the HTTP API, the commands and the commands by IM) is not registered: it
cannot be stopped.

### The HTTP API

`POST /api/Run` with `commandName`, `args` (joined with `~#~`), `unixtime`, `signing` =
sha1(command + args + unixtime + shared secret), refused when older than 35 s. Replies as SecondBot
does: `{"Key": bool, "Value": "<JSON text>"}`, the inner JSON being
`{command, args, reply, status, whyfailed}`. A refused request gets plain text.

`POST /json` takes one command in SignedCommand's own form (a JSON object or the text form of
commands by IM, unpacked by `api/signing.rs` for both), signed with the time; it answers the same
texts, each sent as a JSON string as SecondBot's EmbedIO module does.

### The container and the tunnel

`deploy/compose.yaml`: the bot and cloudflared on one network, the API published through a
Cloudflare Tunnel, no port on the host. `GET /health` for checks from outside.

### The image

Multi-stage `Dockerfile`: built on `rust:*-slim`, run on `debian:*-slim` as a non-root user, with
only `ca-certificates`. Settings by environment. `docker stop` (SIGTERM) logs the bot out.
