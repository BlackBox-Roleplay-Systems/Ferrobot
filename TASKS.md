# Tasks

✅ done (verified on the grid when it depends on it) · 🟡 done, not yet verified on the grid ·
🔧 in progress · ⬜ to do. The plan behind them is [ROADMAP.md](ROADMAP.md).

## Phase 0 - Foundations

- ✅ Workspace, GPL-3.0-or-later, NOTICE.md
- ✅ `crates/llsd` and `crates/msg` from Aurora Viewer b8cf1f047
- ✅ Login (XML-RPC), from aurora-net/src/login.rs: same-server redirects only, device ids derived
  from the account, permanent refusals (password, ToS, 2FA) end with exit code 2
- ✅ Region session: UseCircuitCode, CompleteAgentMovement, AgentThrottle, RegionHandshakeReply
  (flags 0x7, as Aurora and LibreMetaverse), pings, AgentUpdate every second, seed capability,
  EventQueueGet
- 🟡 The UDP socket is waited on until writable before the first packet: tokio refuses a send
  ("would block") until its reactor has seen the new socket, so UseCircuitCode was dropped now
  and then and the login waited 5 s for its resend (Aurora's circuit has the same send)
- ✅ Chat and IMs received are logged
- ✅ SIGTERM / Ctrl-C log out; a lost connection or a kick logs in again after `FERRO_RELOG_DELAY`
- 🟡 Staying power, as Aurora's session: the region is lost after 100 s of silence (not 60), the
  arrival waits 240 s and logs out before giving up, a lost event queue ends the session (relog),
  a closed queue no longer spins the session loop, and any end during a logout counts as logged out

## Phase 1 - First login, and a test grid

- ✅ First login on the grid (human, 2026-11-12): login and arrival, the HTTP API answering a
  signed SimName, a master's teleport offer, chat and IMs in the log, the relog after a kick
  ("logged in from another location"), the logout on Ctrl-C
- ⬜ Docker image built and run; `docker stop` logs out; image size noted
- ✅ `crates/testgrid`: fake login server (`login_to_simulator`, wrong password refused)
- ✅ `crates/testgrid`: fake region (circuit, handshake, arrival, pings both ways, logout, kick,
  DisableSimulator, local chat and IMs)
- ✅ `crates/testgrid`: seed capability and the held event queue (events, 502 when idle, 404 closed)
- ✅ Tests (`crates/ferrobot/tests/testgrid.rs`, the real binary): login, arrival, chat, IM, events,
  pings, SIGTERM logout (exit 0), kick and closed circuit then relog, no relog (exit 1), wrong
  password (exit 2), start location, a closed event queue that neither ends the session nor spins
- ✅ Test grid: a region that goes silent (`TestGrid::silence_region`) is lost after
  FERRO_REGION_TIMEOUT, and an event queue that fails every poll (`fail_event_queue`) is given up
  after FERRO_EVENT_QUEUE_ERRORS; then the relog, or exit 1 without relog. Both settings keep the
  viewer's and Aurora's 100 s and 15 errors by default (`ferro_client::Timeouts`)
- 🟡 GitHub CI (`.github/workflows/ci.yml`): `check.sh`, the Docker image built and started, its
  size in the run summary; runs on the first PR
- 🟡 Published image (`.github/workflows/publish.yml`): `ghcr.io/blackbox-roleplay-systems/ferrobot`, amd64 and
  arm64, `latest` from main and versions from `v*` tags; runs on the first merge
- ⬜ Make the repository public (human)
- ✅ `scripts/check.sh`, `new-task.sh`, `end-task.sh`; AGENTS.md, ARCHITECTURE.md

## Phase 2 - The client becomes a library

Run on NGC (the local OpenSim server, 2026-11-12): login, arrival, event queue, an alert, a kick
then the relog, SIGTERM then the logout (exit 0), the health file; a region restart from NGC's
console (alert, "The simulator is going down.", the relog once it is back). Teleports not yet (one
region).
Run on NGC again (2026-11-12, feat/more-commands): the API answering SimName, BotStatus, Balance,
Nearme, Friendslist; the inventory tree fetched from the server; a folder created; a notecard
written (the server's "Notecard updated") and listed; both thrown away. OpenSim has no server-side
baking: the bot says so and goes on.

- ✅ `crates/client` (ferro-client): the protocol code moved out of the bot; `Client` (requests with
  replies and a timeout, a broadcast of events, the state) and `Network` (the network task, one
  session at a time); the bot's chat and IM log is now a service on the events
- ✅ Teleports (`Client::accept_lure`, `teleport_home`, `teleport_to`): TeleportLureRequest,
  TeleportLandmarkRequest, TeleportLocationRequest; TeleportFinish and CrossedRegion move the
  circuit and the event queue to the new region (Aurora's switch_region), TeleportFailed and
  TeleportLocal handled; tested on the test grid's two regions; a master's lure verified on the
  grid 2026-11-12
- ✅ Masters' teleport offers accepted (`FERRO_MASTERS`, now services/interactions.rs, SecondBot's
  BotTeleportOffer); others ignored; verified on the grid 2026-11-12
- ✅ Neighbour regions: not connected by default, like LibreMetaverse's bots (`MultipleSims =
  false`); a bot that stays put needs no child agents
- 🟡 Neighbour regions on request (`FERRO_NEIGHBOURS`, `Network::set_neighbours`,
  network/neighbours.rs): EnableSimulator (event queue) opens a circuit to the neighbour
  (UseCircuitCode, handshake answered, pings both ways, no CompleteAgentMovement); a crossing or
  teleport into it moves in over that circuit with CompleteAgentMovement alone, its handshake
  kept; the region left is kept as a neighbour until DisableSimulator or silence; the
  neighbours in `State::neighbours`. As the viewer's LLWorld and Aurora's session
  (add_sim/remove_sim/switch_region). Tested on the test grid (child agents, crossings,
  `TestGrid::enable_neighbour`, `cross`, `close_neighbour`) and on four NGC regions with
  ferro-probe (2026-11-18)
- 🟡 Neighbours' seed capabilities and event queues (EstablishAgentCommunication, with neighbours
  on): polled as the viewer polls every region's, the region left by a move too; what they carry is
  drained and left aside. Tested on the test grid and on four NGC regions (2026-11-18)
- 🟡 A teleport or crossing the new region never confirms (unreachable, failing) goes back to the
  region left instead of ending the session: its circuit is kept until the arrival, and its
  TeleportFailed (OpenSim's EntityTransferModule.Fail, about 30 s on Tranquillity), a
  DisableSimulator from the new region, or 60 s without arrival (`Timeouts::transit`) moves the bot
  back, its seed and event queue polled again. Tested on the test grid and on four NGC regions
  (2026-11-18, five bots)
- 🟡 Objects: a new box (`Client::add_box`, ObjectAdd), a move with its linkset
  (`Client::move_object`, MultipleObjectUpdate: past the edge, into the next region with whoever
  sits on it), a delete to the trash (`Client::delete_object`), as Aurora's build_cmds.rs; tested on
  the test grid and with ferro-probe's `sit-cross` on four NGC regions (2026-11-18)
- 🟡 Region restarts: notices read as Aurora's region_restart.rs (Second Life's named alerts,
  OpenSim's `/RESTART_X_…` texts, the cancellation); the bot goes home at once when home is in
  another region (services/restart.rs), else logs in again after the restart
- 🟡 The bot's state (`ferro_client::State`): online, region, position, home (login reply), active
  group (AgentDataUpdate, as LLAgent asks for it), groups (AgentGroupDataUpdate on the event queue
  or UDP, AgentDropGroup), as Aurora's session_social.rs; tested on the test grid
- 🟡 Names: key -> name (UUIDNameRequest) and name -> key (AvatarPickerRequest, a username meaning
  "<name> Resident" like SecondBot's Name2Key), cached; tested on the test grid
- 🟡 Display names (`Client::display_names`): the GetDisplayNames capability as Aurora's
  request_display_names and LLAvatarName::fromLLSD, cached an hour; legacy names where the grid
  has no People API (OpenSim); tested on the test grid
- 🟡 Health state in the client (`Client::health`: online, region, time since the last packet)
- ✅ Docker HEALTHCHECK: the bot writes a health file (`FERRO_HEALTH_FILE`), `ferrobot healthcheck`
  reads it (healthy while online, or offline under 10 min); tested against the test grid

## Phase 3 - Groups

- 🟡 The bot's groups and the active group (phase 2's state)
- 🟡 Roles and titles (`Client::group_roles`, `group_titles`), replies gathered over packets
- 🟡 Members (`group_members`): GroupMemberData capability, GroupMembersRequest without it; on
  demand, cached a minute (SecondBot keeps the login's list)
- 🟡 Role members (`group_role_members`: every role / member pair)
- 🟡 Invite with a role, eject (answered by EjectGroupMemberReply), give and take a role
- 🟡 Is someone a member (`is_group_member`)
- 🟡 Answer a group invitation (`answer_group_invite`); from crates/client/src/groups.rs, a port
  of Aurora's groups.rs, and network/groups.rs as its session_groups.rs. Tested on the test grid
- 🟡 Group invitations accepted from masters (now services/interactions.rs, SecondBot's
  BotGroupInviteOffer at level "Owner"), others left unanswered; deliberate difference: never one
  with a membership fee
- 🟡 Group chat sessions (`group_chat_join`, `group_chat_send`, `group_chat_leave`;
  `Event::GroupChat`): IM_SESSION_GROUP_START and ChatterBoxSessionStartReply, IM_SESSION_SEND,
  ChatterBoxInvitation accepted through ChatSessionRequest, as Aurora and the viewer's LLIMMgr;
  logged by the chat log

## Phase 4 - SecondBot's HTTP API

- ✅ `/api/Run` (src/api, axum): form fields, sha1 signature, 35 s window, `{Key, Value}` answers,
  the plain-text refusals, "Unknown command", the argument count, `{"Message":"Error"}` elsewhere;
  as SecondBot's HttpService and CommandsService. Off without a shared secret (deliberate)
- 🟡 BB's commands (src/commands): SimName, Name, Name2Key, GetGroupList, GetGroupRoles,
  GetGroupMembers, GetGroupRoleMembers, IsGroupMember, GroupInvite, GroupEject, GroupAddRole,
  GroupRemoveRole; replies, failures and args as SecondBot's Commands/Group.cs, Info.cs,
  Avatars.cs; tested through the API against the test grid. Deliberate differences: lists are
  fetched when asked, "Updating" instead of an empty list when the grid does not answer;
  GroupEject waits for the grid ("Not in group", "Missing group Eject power"); GroupAddRole
  refuses an unknown avatar; Name2Key asks the grid at once
- ✅ SecondBot setting names accepted next to FERRO_* (basic_*, commands_*, http_*)
- 🟡 SecondBot's other group commands: Groupnotice, GroupnoticeWithAttachment, GetGroupBanList,
  GroupBan (GroupAPIv1), GetGroupTitles, GroupActiveTitle, GroupActiveGroup, GroupJoin,
  GroupLeave, GetGroupMemberRoles, ForceLoadGroups; tested through the API on the test grid.
  GroupCreate: see phase 7
- 🟡 GroupBan / GetGroupBanList against the grid's real answers: a ban whose POST answers 200 with
  a body that isn't LLSD, or an error though the list changed, read the list after and report
  what it says (the viewer's postGroupBanRequestCoro reads only the status); a reply without
  `ban_list` is an empty list; 18 s for GroupAPIv1 (BAN_TIMEOUT) instead of 10 s; "Missing group
  GroupBanAccess power" only for the grid's 403, other failures say what went wrong. Seen on the
  grid: bans landed while the bot answered "Missing group GroupBanAccess power". Test grid:
  BanReply::Empty / ErrorAfterApplying
- 🟡 SecondBot's Hello, Version, UnixTimeNow, GetPosition, GoHome, Logoff, GetLastCommands,
  ReadKeyValue, SetKeyValue, ClearKeyValue. Deliberate differences: SetKeyValue and ClearKeyValue
  work (SecondBot's check is inverted), GetLastCommands gives the newest five
- 🟡 SecondBot's `/json` endpoint (src/api/mod.rs, as its HttpService.JsonInput): the body in
  SignedCommand's JSON or text form (now unpacked as SignedCommand does, in api/signing.rs, for IM
  and Discord too: the time as a string, wrong field types refused, the text not trimmed), its
  reply target, "No bot connected yet", "No body sent", "Command request rejected", every answer
  a JSON string as EmbedIO's SendDataAsync writes it (Swan's escapes); the rate limit and the 90 s
  deadline as `/api/Run`; tested on the test grid. Deliberate difference: the signature always
  carries the time and the 35 s window applies (SecondBot follows EnforceTimeWindow, off by
  default, which lets a signed body be sent again forever). Not a difference: an empty argument
  in `/api/Run`'s form is dropped before the signature is checked, as SecondBot's Run does
- 🟡 Behind a Cloudflare Tunnel: 90 s command deadline (Cloudflare waits 100 s), `GET /health`,
  `deploy/compose.yaml` with cloudflared, README section; to verify through a real tunnel (human)
- ✅ BB's bot tests pass against Ferrobot on the test grid (2026-11-12): BB's own SlBot.php,
  unchanged, through the checks of the harness that built the SL group sync, 23 of 23
  (`cargo run -p ferro-testgrid --example serve` runs the test grid by itself)
- ⬜ BB dev site runs its SL group sync on Ferrobot (human)

## Phase 5 - Talking and listening

- 🟡 Send chat, IMs, group chat; history commands (`Client::chat`, `im`; src/history.rs as
  SecondBot's DataStoreService; its Chat and Groupchat commands: LocalChatHistory, Say, Shout,
  Whisper, IM, chatwindows, listwithunread, haveunreadims, getimchat, Groupchat,
  GroupchatHistory, GroupchatListAllUnreadGroups, GroupchatGroupHasUnread, GroupchatAnyUnread,
  GroupchatClearAll); tested through the API against the test grid
- 🟡 Masters and interactions (services/interactions.rs, SecondBot's InteractionService): teleport
  offers and requests, group invitations, inventory offers, friendship offers; a switch and a
  level (Owner, Friends, Anyone) for each; the friends from the login's buddy list
- 🟡 SecondBot's one-time "next accept" list and its JSON interaction events (src/grants.rs,
  services/interactions.rs; SecondBot's DataStoreService accept-next store, its Avatars commands
  AcceptNext and IsOnAcceptNext, InteractionService's JsonOuput, JsonOuputCleaner and
  BotInventoryAdd): the list checked last, as ProcessRequest, and used up; the events
  (FERRO_INTERACTION_EVENTS, FERRO_INTERACTION_EVENTS_TARGET, or interaction_EnableJsonOutputEvents,
  interaction_JsonOutputEventsTarget) sent as SmartCommandReply sends them; tested on the test grid.
  Deliberate differences: an avatar at level Friends that is not a friend is told "rejected
  request" (SecondBot says "on friends list"); a group invitation's grant is found by the group's
  key or the inviter's name; an offer's "itemname" is the name the offer gives (no fetch);
  "InventoryAdd" comes from BulkUpdateInventory, not from every item a fetch shows
- ⬜ Interactions: SecondBot's interaction_Enabled (every offer left unanswered),
  interaction_EnableDebug and interaction_HideStatusOutput
- 🟡 Commands by IM (services/im_commands.rs, SecondBot's BotImMessage and SignedCommand): from
  masters unsigned, from objects signed (FERRO_OBJECT_MASTER_OPTOUT), the text and JSON forms,
  the reply target (channel, avatar, HTTP POST; e-mail with the SMTP service, phase 7). Deliberate difference: a master is
  recognised by key, not by the name an IM carries (also for teleport offers)
- 🟡 Script dialogs (src/dialogs.rs, SecondBot's DialogService and Dialogs commands): numbered,
  440 s, relayed as its JSON to channels, avatars and HTTP (signed); DialogResponce,
  DialogRelayChatTarget, DialogRelayAvatarTarget, DialogRelayHttpTarget. Deliberate difference:
  expired dialogs are cleaned, not the live ones
- 🟡 Relays (services/relays.rs, SecondBot's RelayService): local chat, avatar and object IMs,
  group chat, to local chat, an avatar, a group, HTTP (signed) or a webhook (Discord's format);
  SecondBot's relay settings and the short form; tested on the test grid
- 🟡 Discord (crates/ferrobot/src/discord/, SecondBot's DiscordService, on twilight's gateway and
  REST client): the `bot`, `im` and `group` categories and their channels, made when missing;
  local chat, object IMs, an avatar's IMs and a group's chat posted there, the bot's state in
  `status` and its region as its activity; back from Discord masters: local chat, IMs (`!close`,
  `!offertp`, `!clear`), group chat (`!notice`, `!eject`, `!invite`, `!ban`, `!clear`), the
  `commands` channel (the signed text form, as by IM), the interaction (a signed post to an
  address); SecondBot's Discord_* commands. Tested against a stand-in Discord on localhost
  (crates/testgrid/src/discord.rs). Deliberate differences: only Discord masters
  (FERRO_DISCORD_MASTERS) speak through the bot or command it (SecondBot takes anyone on the
  server), the `commands` channel follows FERRO_DISCORD_COMMANDS (SecondBot never reads its
  AllowDiscordCommands), the lists answer as JSON (SecondBot prints C# type names), the inverted id
  checks of four commands fixed, no voice (no audio library in the container)
- ⬜ Discord: to try on a real server (human)
- ✅ Test grid: a login sometimes took 5 s (seen in any test, Discord or not): the dropped first
  UseCircuitCode and its 5 s resend, fixed by waiting for the UDP socket (PR #4). Five runs of the
  test-grid suite: 245 logins, none over 0.12 s; with the wait taken out, 46 of 145 took 5.1 s
- 🟡 RabbitMQ (src/rabbit/, on amqprs; SecondBot's RabbitService, RabbitConfig and its
  SendMessageToQ command): the relays' `rabbit` target and SendMessageToQ publish to a queue by
  name (declared durable first, as SecondBot); the notecards, commands, ims and groupims queues
  are read (a notecard given, any command, IM, Groupchat); SecondBot's rabbit_* settings, plus a
  virtual host and amqps (rustls, the platform's certificates). Off unless on; the broker down
  never blocks the bot: publishing fails at once ("Connection is not open") and the connection is
  tried again, 1 s doubled up to a minute. Tested with an in-memory stand-in for the connection,
  and the real bot on the test grid with its broker down. Deliberate differences: every message
  read must be signed with the shared secret (SecondBot runs them unsigned) and the queues are not
  read without one; messages are acknowledged as taken, at most 16 at a time (SecondBot's autoAck
  takes all); SecondBot connects once per login and gives up when that fails
- ⬜ RabbitMQ: to try with a real broker (human): publishing, the four queues, a broker restart
- 🟡 Homebound (services/homebound.rs, SecondBot's HomeboundService): home sim after
  FERRO_HOME_AFTER minutes away, backup sim when home fails, evacuation on a restart, the spot at
  home, paused by a master's teleport until the next login; regions by name (MapNameRequest, as
  Aurora's teleport by name)
- 🟡 Homebound sits on its seat at home (FERRO_HOME_SIT / homebound_AtHomeAutoSitUuid), asking
  again every 30 s while not seated, not seeking the spot while seated; a Stand command stops it
  until the next login (SecondBot's MarkStandup lasts until it restarts); tested on the test grid
- 🟡 ChatGPT replies (services/chatgpt.rs, SecondBot's ChatGptService and ChatGptConfig, text only): an
  OpenAI-compatible chat completions API (OpenAI, or another provider's address, its model by
  name) answers local chat said by avatars, IMs (friends only if asked) and one group's chat, each
  switched on by itself; SecondBot's system line, "<name> says …" lines, 3 to 10 kept, forgotten
  after FERRO_CHATGPT_HISTORY_TIMEOUT minutes; SecondBot's cooldowns; the typing wait and
  animation; the reply only said back, never run as a command; the key never logged (even quoted
  in an error); SecondBot's chatgpt_* settings. Tested on the test grid with a stand-in API.
  Deliberate differences: no voice (no audio library) and no Redis store; the group reply works
  (SecondBot's AllowGroupReplys check is inverted and its reply goes to the sender's key, not the
  group), one conversation and cooldown per group (SecondBot's is per member, mixed with their
  IMs); history size and cooldowns clamped as SecondBot meant (its InRange's swapped arguments
  make them always 10); quiet conversations forgotten as they age (SecondBot's only when its
  status is asked); an IM that is a bot command is not sent to the API; at most 100
  conversations and 4 requests at once, replies cut to 2046 bytes, 60 s a request, no
  redirects; errors always logged (SecondBot's only with ShowDebug); FERRO_CHATGPT on with
  OpenAI and no key refuses to start; no EnableAndStartService / StopService for it
- ⬜ ChatGPT: try with a real API key (human)

## Phase 6 - Appearance and inventory

- ✅ Server-side baking: once per login the region is asked to bake the current outfit
  (UpdateAvatarAppearance, the version it expects asked again, as Aurora's
  request_server_appearance); RebakeAppearance; verified on the grid 2026-11-12 (never a cloud)
- 🟡 Hover height (HoverHeight, the AgentPreferences capability, as the viewer's
  LLVOAvatarSelf::sendHoverHeight); tested on the test grid
- ⬜ Changing the outfit (wear, take off)
- 🟡 Inventory (crates/client/src/inventory.rs from Aurora's inventory.rs; FetchInventoryDescendents2,
  FetchInventory2; MoveInventoryItem, MoveInventoryFolder, CreateInventoryFolder; gifts as
  give_inventory): SecondBot's InventoryFolders, InventoryFoldersLimited, InventoryContents,
  SendItem, SendFolder, GetRealUUID, CreateInventoryFolder, RenameInventory, DeleteInventoryItem,
  DeleteInventoryFolder, MoveInventoryItem, MoveInventoryFolder; accepting offers is the
  interaction rules'. Deliberate difference: deleting moves to the Trash
- 🟡 Inventory by path and direct: SecondBot's SendItemByPath, SendFolderByPath (a folder fetched
  per part, exact names, as its FindObjectByPath), SendItemDirect (its AssetType names, and the
  viewer's short ones its hints give); tested on the test grid. Deliberate difference: empty parts
  of a path are skipped ("/Stuff/Sub/" is "Stuff/Sub")
- 🟡 AsyncSendItem, AsyncSendItemByPath, AsyncInventoryContents: a request id at once, SecondBot's
  InventoryAsyncReply to the reply target; tested on the test grid
- ⬜ Inventory: rezzing, attaching, outfits, AsyncRez…, transfers to objects
- 🟡 Inventory extras: SecondBot's InventoryPurgeNotecards (RemoveInventoryItem, for good, as
  SecondBot), InventoryContentsCatched, InventoryPreloadCount, InventoryPreloadDone,
  SetInventoryUpdate (BulkUpdateInventory on UDP and the event queue, as Aurora's
  inventory_updates.rs, told as SecondBot's EventsService does: IM, signed POST, channel),
  SetPermFlag, ListSculptys (PARAMS_SCULPT in full and compressed updates, as LibreMetaverse's
  PrimType.Sculpt), FetchNextNotecard (StreamAdmin); tested on the test grid. Deliberate
  differences: no inventory cache or preload (the tree is fetched when asked, the preload is
  always "Ready", the count is what fetches have shown); the update watch list is always on, and
  takes the viewer's short type names too; InventoryPurgeNotecards fails when the folder is
  missing (SecondBot's check is inverted); SetPermFlag's effect is its own line below
- 🟡 SetPermFlag with an effect (src/grants.rs; SecondBot's is a "@todo" that only answers): for
  an avatar, once (sticky false) or until the bot stops (sticky true), "friend", "group",
  "teleport", "inventory" through the interaction rules, "animation" through the ScriptQuestion
  answer (PERMISSION_TRIGGER_ANIMATION only, as AddToAllowAnimations, now a lasting grant), and
  "command": that avatar's IMs run as commands without a signature (services/im_commands.rs);
  state false takes a grant back (a lasting one with any one-time one); the answers are
  SecondBot's; tested on the test grid. Deliberate differences: it has an effect; "command" never
  reaches SetPermFlag, AcceptNext or AddToAllowAnimations (a grant cannot grow or pass itself
  on), its one-time grant is used by the next known command only (plain talk keeps it), and the
  avatar's objects still sign their commands
- 🟡 Notecards: created (CreateInventoryItem, UpdateNotecardAgentInventory's uploader, the
  "Linden text version 2" asset, as Aurora) and sent; SecondBot's NotecardAdd, NotecardClear,
  NotecardSend, NotecardDirectSend; tested on the test grid
- 🟡 NotecardRead: the asset over UDP as the viewer reads a protected one (TransferRequest from
  the inventory, crates/client/src/transfer.rs from Aurora's inventory_preview.rs), its text to the
  reply target (SmartCommandReply, now shared with the commands by IM); tested on the test grid,
  and on NGC (a notecard the bot wrote, read back by HTTP reply).
  Deliberate difference: "[ATTACHMENT]" stands where each embedded item is (SecondBot's loop
  drops the text before the last one)

## Phase 7 - The rest of SecondBot

- 🟡 Teleports by command (Teleport, TeleportSLURL, SendTeleportLure, RequestTeleport), names
  (Key2Name, GetDisplayName), avatars nearby (Nearme, from CoarseLocationUpdate), friends
  (Friendslist with who is online, FriendRequest, FriendFullPerms), funds (Balance, PayAvatar,
  PayObject; off unless FERRO_ALLOW_FUNDS, as SecondBot's AllowFundsCommands); tested on the test
  grid. Deliberate difference: Key2Name works (SecondBot's looks up the nil key)
- 🟡 Movement (commands/movement.rs; control flags in the agent update, AgentRequestSit then
  AgentSit, SetAlwaysRun, the "autopilot" GenericMessage in global coordinates, as the viewer's
  LLAgent): SecondBot's Fly, SetAlwaysRun, Sit (an object or the ground), Stand, AutoPilot (turns
  toward the target first, as its TurnToward), AutoPilotStop, RotateTo, RotateToFace (the avatar's
  coarse location), RotateToFaceVector, HoverHeight; tested on the test grid. Deliberate difference: RotateTo works (SecondBot's check is inverted, it refuses
  every number); the heading is in degrees clockwise from north
- 🟡 The bot's own place follows its avatar's object updates (crates/client/src/objects.rs, from
  Aurora's objects.rs: full, compressed and terse updates; seated, the seat's place plus the
  offset, as SecondBot's AvatarPositions). Tried on NGC: flying, landing and the autopilot moved
  it, and GetPosition matched the region's own position
- 🟡 Movement: walking by keys and following an avatar (crates/client/src/walking.rs,
  commands/movement.rs). SecondBot has no such commands: Ferrobot's own `Walk` (forward, back,
  left, right, for up to 60 s), `WalkStop`, `Turn` (left or right, degrees), `Follow` (an avatar,
  0.5 to 20 m behind, Aurora's FollowSettings bounds) and `FollowStop`, answered in SecondBot's
  manner. A held key is its AGENT_CONTROL_ flag and its FAST_ flag (Aurora's agent.rs), sent ten
  times a second while held; a change of the flags is confirmed by one more update (Aurora's
  agent_update.rs). Following re-sends the region's autopilot toward the avatar as it moves
  (LibreMetaverse's FollowCommand), stops near it, and ends when it is out of sight 5 s, on
  FollowStop or AutoPilotStop, a new walk, a seat, a teleport, the logout or a relog. Fixed on the
  way: AGENT_CONTROL_AWAY was sent as TURN_LEFT's bit. Tested on the test grid (residents that
  walk and leave)
- 🟡 SecondBot's NearmeWithDetails (the avatars' object updates, seated ones on their seats; every
  avatar's place is kept now), FriendsGetLocation (FindAgent, as LLAvatarTracker::findAgent),
  GetSimGlobalPos and GetSimTexture (the world map), GetMuteList (asked at each login, downloaded
  by xfer as Aurora's session_social.rs), SetAway (the viewer's setAFK: the away animation and
  AGENT_CONTROL_AWAY); tested on the test grid. Deliberate difference: FriendsGetLocation waits up
  to 3 s for the map's first answer (SecondBot fails the first call and answers the next)
- 🟡 The parcel the bot stands on (crates/client/src/parcels.rs from Aurora's land.rs:
  ParcelProperties with sequence 0, asked for with ParcelPropertiesRequest when missing; its
  dwell by ParcelDwellRequest, its global key by RemoteParcelRequest): SecondBot's
  GetCurrentParcelId, GetCurrentParcelUUID, GetCurrentParcelSize, GetParcelDesc, GetParcelFlags,
  GetParcelPrimCounts, GetParcelSaleDetails, GetParcelTraffic; tested on the test grid.
  Deliberate difference: GetParcelTraffic asks the region (SecondBot prints 0 until something did)
  Tried on NGC: every getter answered from the region's own data, and the ban list round trip
- 🟡 Parcel changes (the ParcelPropertiesUpdate capability, the whole parcel with what changed,
  as LLParcel::packMessage): SecondBot's SetParcelName, SetParcelDesc, SetParcelLandingZone,
  SetParcelMusic, SetParcelSale, CancelParcelSale, SetParcelSnapshot, SetParcelAudioControls,
  SetParcelFlag, ParcelSetMedia; tested on the test grid. Deliberate differences: SetParcelFlag
  skips a value that is not true or false (SecondBot's throws), ParcelSetMedia keeps sizes in
  256..1024 (SecondBot's check lets any through)
- 🟡 Parcel access (EjectUser, FreezeUser, ParcelAccessListRequest/Update as the viewer's
  sendParcelAccessListUpdate, ParcelObjectOwnersRequest then ParcelReturnObjects, ParcelDeedToGroup,
  ParcelRelease, ParcelBuy, ParcelReclaim; the estate manager flag from RegionHandshake):
  SecondBot's ParcelEject, ParcelFreeze, ParcelBan, ParcelUnBan, GetParcelBanlist,
  ResetParcelAcccessLists, ReturnAllObjectsOnParcel, ReturnAllObjectsOnParcelByOwner,
  ParcelDeedToGroup, AbandonLand, ParcelBuy, EstateParcelReclaim; tested on the test grid.
  Deliberate differences: ReturnAllObjectsOnParcelByOwner returns that owner's objects (SecondBot's
  returns everyone else's), bans never end (SecondBot's end time overflows), ParcelBuy is off
  unless FERRO_ALLOW_FUNDS (it spends money)
- 🟡 The estate (crates/client/src/estate.rs from Aurora's estate.rs: EstateOwnerMessage with its
  invoice, `getinfo` answered by `estateupdateinfo`, the EstateAccess, DispatchRegionInfo and
  EstateChangeInfo capabilities with the viewer's EstateOwnerMessage fallbacks, the covenant by
  EstateCovenantRequest and a transfer from the estate): SecondBot's EstateKickUser,
  EstateTeleportHomeUser, AddEstateManager, RemoveEstateManager, UpdateEstateBanlist,
  GetEstateBanList, SimRestart, SimMessage, SetEstateCovenant, GetEstateCovenant,
  SetExtendedRegionInfo, SetRegionFlags, SetEstateConfig; tested on the test grid. Deliberate
  differences: SetEstateConfig keeps the estate's other flags and sends the sun hour to the
  capability as the viewer does. Tried on NGC as a resident: GetEstateCovenant read the estate,
  EstateAccess refused (401) as it should for one who does not manage it; the changes need an
  estate manager (human)
- 🟡 The region's parcels, as LibreMetaverse's RequestAllSimParcels (the parcel of a 4 m cell no
  parcel known covers yet, then the cells its bitmap covers, until the map is whole; given up after
  three cells unanswered in a row): SecondBot's UpdateListOfParcels, GetListOfParcels,
  GetParcelListSnapshots, GetSimParcelLayers; ParcelName, GetCurrentRegionType (RegionHandshake's
  ProductName); QueryLandSaleData (DirLandQuery, StartLandSearch's flags); tested on the test grid.
  Deliberate differences: GetSimParcelLayers colours a parcel by its id (SecondBot at random) and
  escapes its name; QueryLandSaleData checks the area (SecondBot checks the price twice)
- 🟡 SetEstateTerrainRaw (crates/client/src/terrain.rs from the upload half of Aurora's
  session/terrain_raw.rs: `terrain` "upload filename" as the viewer's
  LLPanelRegionTerrainInfo::onUploadRawFilepickerCB, then the region's RequestXfer for that name
  answered packet by packet, SendXferPacket and ConfirmXferPacket, resends and timeouts as
  Aurora's; crates/ferrobot/src/download.rs for the file, http(s) only): SecondBot's
  SetEstateTerrainRaw, its checks and replies; tested on the test grid (a 256 m file of 851,968
  bytes, 852 packets, checked byte for byte). Deliberate differences: the file must be a RAW
  file's size (13 bytes a point, a square of 256 m sides; SecondBot sends anything), the download
  is bounded (64 MiB, 60 s), the region is told a `.raw` name (the URL's last part, else
  "terrain.raw"; OpenSim reads the file by its extension), one upload at a time. Needs an estate
  manager on the grid (human)
- 🟡 Objects (every object the region tells of kept by key, crates/client/src/objects.rs; RezObject
  as LLToolDragAndDrop::dropObject and Aurora's inventory/rez.rs, with the item's CRC; a click as
  LLToolGrab's; DeRezObject; UpdateTaskInventory and RezScript as dropInventory): SecondBot's
  RezObject, RezObjectOnPos, RezObjectParcelCenter and their Async… forms, ClickObject, UnRezObject,
  GetObjectsInParcel, TransferInventoryToObject and its Async… form; tested on the test grid.
  Deliberate differences: ClickObject answers "ok" or fails when it cannot see the object
  (SecondBot prints a C# pair), GetObjectsInParcel lists ID, LocalID, OwnerID and Position of each
  root object by the parcel's x and y (SecondBot serialises LibreMetaverse's whole Primitive and
  also compares the height with the parcel's 0, so finds nothing). Tried on NGC: GetObjectsInParcel
  listed the region's objects
- 🟡 Objects' owners and names (crates/client/src/objects.rs): an object update names its owner
  only for an object with a sound, so the root objects a listing needs are selected then at once
  deselected, and their ObjectProperties kept (ObjectPropertiesFamily too), at the pace of Aurora's
  Area Search (app/area_search.rs, after FSAreaSearch: 254 per packet, three packets unanswered,
  a round every 500 ms, asked again after 30 s); a listing waits up to 5 s for them.
  GetObjectsInParcel's OwnerID is the properties' owner and its Properties (null while unknown)
  carries ObjectID, CreatorID, OwnerID, GroupID, LastOwnerID, Name and Description; ListSculptys
  takes the root's owner and name from them too; tested on the test grid. Deliberate differences:
  SecondBot never asks (its OwnerID is nil without a sound, its Properties null, its ListSculptys
  name "?" without name values)
- 🟡 What the bot wears, through the Current Outfit Folder (crates/client/src/outfit.rs, as
  LibreMetaverse's AppearanceManager and CurrentOutfitFolder: LinkInventoryItem and
  RemoveInventoryItem for its links, RezSingleAttachmentFromInv to add an object,
  DetachAttachmentIntoInv; what is worn from the attachments' object updates, their point and
  AttachItemID): SecondBot's Attach, Detach (a key, a point's name, or "*"), SwapOutfit,
  SwapOutfitByPath, Outfit; an outfit's clothing replaces all, its body parts those of their types,
  its objects the objects worn (one request at a time), then a rebake; tested on the test grid.
  Deliberate difference: Detach "*" takes off everything (SecondBot's skips all)
- 🟡 Animations and gestures: PlayGesture and PlayGestureDirect (the asset by ViewerAsset, decoded
  as Aurora's gesture.rs, its steps played as LLGestureMgr: animations, sounds by SoundTrigger,
  chat with its channel, waits; its animations stopped at its end), ResetAnimations (what
  AvatarAnimation says the bot plays; Stand does it too, as SecondBot's), PointAt (the point
  animation, LLHUDEffectPointAt and a beam), AddToAllowAnimations (ScriptQuestion: that avatar's
  objects get PERMISSION_TRIGGER_ANIMATION, nothing more); tested on the test grid. Deliberate
  differences: AddToAllowAnimations works (SecondBot's answers "@todo"), PointAt finds the avatar
  (SecondBot's reads the key before looking it up)
- 🟡 Profiles (the AgentProfile capability, GET and PUT, else AvatarPropertiesRequest and the
  whole profile in AvatarPropertiesUpdate, as Aurora's session for OpenSim): SecondBot's
  GetProfileAbout, GetProfileImage, SetProfileAbout, SetProfileImage; tested on the test grid (NGC
  has its profile service off: no viewer sees profiles there either)
- 🟡 SecondBot's GetProfilePicks (the AgentProfile capability's picks, else the GenericMessage
  "avatarpicksrequest" answered by AvatarPicksReply, as Aurora's session), GroupCreate
  (CreateGroupRequest / CreateGroupReply as LLGroupMgr and Aurora's create_group_message; the
  balance asked of the grid first, the group list after) and UploadMediaWave
  (crates/client/src/upload.rs from Aurora's inventory/upload.rs: NewFileAgentInventory, its price
  check and its uploader; crates/client/src/sound.rs: an Ogg Vorbis file's pages, CRCs and Vorbis
  headers checked, never decoded); their checks, replies and args as SecondBot's; tested on the
  test grid (picks by UDP and by the capability, a group created, a sound uploaded paid and free).
  GroupCreate is a Funds command (FERRO_ALLOW_FUNDS), UploadMediaWave too unless the login's
  `account_level_benefits` say sounds are free; both are under the rate limit. Deliberate
  differences: GroupCreate asks the grid for the balance (SecondBot reads the last one it heard);
  UploadMediaWave cannot encode audio (no audio library in the container), so it takes an Ogg
  Vorbis sound (mono, 44100 Hz, 30 s at most, 2 MiB at most) from an http(s) URL where SecondBot
  encodes a WAV file from a path on its own disk, it refuses a name of more than 63 bytes, a WAV
  file, and a file the viewer would not have made, it fails when the upload fails (SecondBot
  answers "ok" whatever happens), and it needs the NewFileAgentInventory capability (no UDP
  upload). To verify on the grid (human)
- ⬜ UploadMediaWave from a WAV file: would need a Vorbis encoder in the container (an audio
  library, ruled out for now)
- 🟡 Custom commands (commands/custom.rs, SecondBot's CustomCommandsService and
  CustomCommandsConfig): FERRO_CUSTOM_COMMAND_<n>_TRIGGER, _ARGS, _STEP_<m>, or SecondBot's
  customcommands_*; a trigger asked for by the API, IM or Discord runs its steps (SignedCommand's
  text or JSON form) with `[C_ARG_n]` replaced, each through the dispatcher with its own argument
  count, rate limit and the caller's rights (commands::Caller: a command grant never reaches a
  granting command through one); SecondBot's replies ("Incorrect number of args", "<trigger>: ran
  with N commands issued", "all custom commands have failed for: …", "Custom command chaining is
  not allowed"), a step's own reply target; tested on the test grid. Deliberate differences: an
  argument fills one field of a step read at start-up (SecondBot substitutes into the text, so
  `~#~` or `#|#` in an argument added arguments or a reply target, and `[C_ARG_2]` in the first
  argument was replaced again); a missing trigger or step, a duplicate or built-in trigger stop
  the bot (SecondBot runs `Logoff` for a missing step); no default "exitplease"; the answer's Key
  is true when a step ran (SecondBot's is always false); the caller's reply target gets the
  summary
- 🟡 SecondBot's EventsService (services/events.rs, event_output.rs; its EventsService.cs and
  EventsConfig.cs, its settings under their names and FERRO_EVENTS_*): GroupMembership (a group's
  members compared every 120 s), GuestTracking (the region's avatars every 30 s while the bot is on
  the parcel named), ChangedSim, ChangedParcel, AlertMessage, StatusMessage, MoneyEvent, as its
  OnEvent JSON and hash, to a channel, an avatar and a signed POST to `<address>/Event/Service`;
  the inventory updates now send through the same code. The client reports every AlertMessage
  and AgentAlertMessage with its notification's name (LibreMetaverse's AlertMessage) and every
  MoneyBalanceReply with its transaction (Aurora's MoneyTransaction), and finds the parcel at a
  place (`Client::parcel_at`). Tested on the test grid (alerts, payments, members joining and
  leaving added to it). Deliberate differences: `lastsim` is the region left (SecondBot's lags one
  change behind), the parcel is followed with ChangeParcel off, StatusMessage tells Ferrobot's
  state ("In world: …", "Disconnected: …") rather than SecondBot's list of services
- 🟡 SecondBot's TriggerOnEventService (on_event.rs, services/on_event.rs; its
  TriggerOnEventService.cs and OnEventConfig.cs, onevent_* and FERRO_ON_EVENT_*): AvatarIm,
  SimAlert, BalanceUpdate, GroupMemberJoin/Leave, ChangeSim, GuestJoins/Leaves, Clock; Monitor,
  Where conditions and their operators, the values, lockouts, WaitSecsToStart, DebugMe; the
  actions run through the commands' dispatcher under the rate limit; tested on the test grid.
  Deliberate differences: an event's values fill only the arguments they stand in (SecondBot
  replaces in the whole action before reading it: an IM's `~#~` or `#|#` added arguments or a
  reply target) and go in one pass; the command's name never takes a value; IS_UUID, IS_EVEN and
  DIVISIBLE work (SecondBot's list misspells or omits them); a condition without an operator
  leaves its event out (SecondBot drops the condition); an AvatarIm Monitor that is a key watches
  that avatar (SecondBot refuses keys and watches everyone); botx/boty/botz are the bot's (the
  avatar's in SecondBot); GuestLeaves places the avatar where it was last seen (SecondBot's never
  matches); the clock is UTC
- ⬜ Events and commands on events: to check on the grid (human); events_HideStatusOutput and
  onevent_HideStatusOutput are not read (Ferrobot has no status page)
- 🟡 RLV (src/rlv/, services/rlv.rs; SecondBot's RLVService and RlvConfig, FERRO_RLV or
  rlv_Enabled, off by default): an object's OwnerSay "@" line; restrictions kept and lifted
  (`=n`/`=add`, `=y`/`=rem`, `@clear`), its cases: version, versionnew, versionnum, getgroup,
  setgroup, getpath, getpathnew, getsitid, getstatus, getstatusall, sit, unsit (the Sit and Stand
  commands), setrot, tpto (global or region), getoutfit, getattach, remattach, detach, detachall,
  detachallthis, remoutfit, attach, attachoverorreplace, attachover, attachall, attachallover,
  getinv, getinvworn, findfolder, findfolders; the shared folder #RLV fetched when asked; an
  attachment's @detach=n kept by RLV's own detaches (AllowDetach); homebound off while RLV is on;
  the client's add_to_outfit and remove_from_outfit (LibreMetaverse's AddToOutfit and
  RemoveFromOutfit). Tested on the test grid (an attachment's, a master's and a stranger's
  OwnerSay). Deliberate differences: only objects owned by the bot or a master are heard; the
  version answers name Ferrobot; Aurora's RLVa bounds and no answer on DEBUG_CHANNEL; names of
  points, layers and groups without case; getpath and getpathnew answer the folder's path
  (SecondBot adds the item's name, and "getpathnew: " before it); findfolder(s) match words within
  folder names and answer paths, as the viewer; detachallthis only within #RLV; the restrictions
  of objects gone are dropped every 2 minutes (SecondBot's timer is never started)
- ⬜ RLV: the restrictions the bot keeps but does not obey (sendchat, tplure, fly…; SecondBot
  obeys only detach), accepttp (SecondBot's AutoAcceptTP is never called), `@clear=<part>`,
  getpath by point or layer, rlv_HideStatusOutput (no status page)
- 🟡 E-mail (services/smtp.rs on lettre, SecondBot's SmtpService and SmtpConfig): SendEmail
  (Self.cs: its checks, "sending", "Send was rejected because: …"), an e-mail address as a
  command's reply target (SmartCommandReply, .NET's EmailAddressAttribute test, subject
  "<command>##commandreply"), the grid's alerts and region restarts and the login mailed to
  SendAlertsAndLoginsTo; the reply address, the allowed list (UseAllowedRecivers,
  AllowedReciversCSV); SecondBot's smtp_* settings and FERRO_SMTP_*; 20 s a step, 60 s a message;
  SendEmail under the rate limit; the password and the addresses never logged. Tested against a
  stand-in SMTP server (crates/testgrid/src/smtp.rs), alone and through the bot on the test grid.
  Deliberate differences: STARTTLS required unless FERRO_SMTP_TLS=none (MailKit falls back to
  clear text), the login notice follows AllowSendLoginNotice (SecondBot reads
  AllowSendAlertStatus for both), the allowed list ignores spaces and case, the sender is named
  "<address> via Ferrobot", HideStatusOutput ignored (BotStatus counts the mails)
- ⬜ E-mail: to try with a real SMTP server (human): STARTTLS on 587, TLS on 465, a refused login
- 🟡 Service control (services/control.rs, commands/services.rs; SecondBot's Commands/Services.cs
  and BotServices): EnableAndStartService, StopService, RestartService, ChangeConfigValue, off
  unless FERRO_ALLOW_SERVICE_CONTROL (commands_AllowServiceControl), under the rate limit, out of
  a command grant's reach. RelayService, HomeboundService, InteractionService, DialogService,
  DiscordService and Ferrobot's ChatLogService, by SecondBot's names and settings; a changed
  setting wins over the environment and takes effect at the next (re)start; the settings are
  read through config::Source. Tested on the test grid. Deliberate differences: BotClientService
  and HttpService answer "Unable to manage selected service" (SecondBot stops them and locks the
  operator out); CommandsService (masters, shared secret) stays unknown, as in SecondBot;
  ChangeConfigValue refuses secrets, settings the service does not read and values it cannot
  read (SecondBot keeps anything); names in any case; DialogService's start sets the relay
  targets from the settings (SecondBot reads them once); a command by IM is logged by its name
  alone (its arguments may hold a value)
- 🟡 Events for several websites (services/events.rs, Ferrobot's own): `FERRO_EVENTS_GROUPS`
  (`all` or group keys) follows the members of many groups, each `GroupMembership` naming its
  `group`; `FERRO_EVENTS_HTTP` takes several addresses. For Black Box, whose sims share one bot.
  Tested on the test grid (a join in a second group, posted to two addresses)
- ⬜ Service control for the services still to come (EventsService, TriggerOnEventService,
  RLVService, ChatGptService, SmtpService, RabbitService…): a `spec()` each, registered in main.rs

## Phase 8 - Running it for real

- 🟡 Status and metrics: `GET /health`, the BotStatus command (in world, region, logins, uptime,
  commands run and failed), one log line per command
- 🟡 Rate limit on the commands that change things (FERRO_RATE_LIMIT, 60 a minute, bursts of 20;
  they wait their turn up to a minute, then "Too many commands [Retry later]")
- 🟡 Published image with versioned tags (done in phase 1, see there)
- 🟡 Second Life guard (`ferro_client::grid`, `sl_guard.rs`): one place decides the grid's kind
  (`GridKind`: OpenSim, Unknown, SecondLife) from the login address before the login (hosts under
  lindenlab.com, secondlife.com, secondlife.io; look-alikes and addresses that do not parse are
  guarded too), made stricter afterwards by the seed capability's host and the simulator's
  version. No setting turns it off. On a guarded grid: the client puts in no faults and drops the
  test timeouts (FERRO_REGION_TIMEOUT, FERRO_EVENT_QUEUE_ERRORS) for the viewer's; ferro-probe
  refuses to run, whatever the scenario, before any traffic; a command listed in
  `sl_guard::OFF_COMMANDS` answers "Unavailable on this grid" (none listed: every command is
  SecondBot's, meant for Second Life); the log says once at the login that the guard is on.
  Tested on the test grid with a simulator calling itself "Second Life Server"
- 🟡 Second Life guard, the human's decisions (2026-12-10): FERRO_RELOG_DELAY is at least 10 s
  on Second Life (0 included); FERRO_RATE_LIMIT at most 60 a minute, the shipped default (0, no
  limit, and looser values get 60; lowered at the first command when the grid is found to be
  Second Life only after the login); UpdateListOfParcels at most 128 cell requests 250 ms apart
  (`parcels::ParcelSweep`; a caller may be stricter, never looser), what is known kept as
  incomplete. Decided, no change: the ChatGPT service stays on; the mass group commands have no
  limit beyond the rate limit. The login's log line lists what the guard changes

## Test platform

Ferrobot as a test platform for regions: what the Tranquillity teleport rig did with a
LibreMetaverse client, in Rust, on the same client as the bot.

- 🟡 `crates/probe` (ferro-probe): scenarios of teleports and crossings (local, near, far, cross,
  bounce, lost-crossing, unreachable, restart, sit-cross, land, land-guard, land-faults,
  abandoned-login, vanish), one
  fresh login a round, each step judged by where the
  avatar ends up (the rig's rules: right region, within 2 m, still there 1.5 s later, no jump back
  toward the start), JSON lines and a table. Run on four NGC regions (2026-11-18): every step of
  `all` right; on Tranquillity's develop build it shows the snap back after a local teleport
  while falling, and the avatar stuck at the border after a lost CrossedRegion
- 🟡 Faults (`ferro-client` feature `faults`, `Client::faults`): the next events or UDP messages
  of a name dropped, as a network that loses them; tested on the test grid
- 🟡 `unreachable`: the teleport fails and the bot stays where it was, online (the client goes back
  to the region left, see Regions)
- 🟡 `ais`: AIS v3 driven as the viewer drives it (`ferro_client::ais`: the AISAPI requests, the
  viewer's model as AISUpdate keeps it, its background fetch, thumbnail uploads) through
  Tranquillity's AIS checklist (checks 1 to 20; 18, the IAR round trip, skipped), its limits and
  tid retries, after a relog and a region restart; the test grid has a small AIS (fetch, create,
  PATCH, DELETE, purge, tid receipts). Run on Tranquillity 1.2 RC (84f37a0ee7, 2026-12-10, three
  runs alike): the region drops the query string of every AIS request (no tid, depth or children),
  so the viewer's background fetch never versions the folders and tid retries apply twice, and the
  thumbnail upload cap answers 404 to its first POST; the other checks pass, and again after a
  relog and a region restart
- ⬜ `ais` on the test grid: the slam, COPY from the library, FetchCOF, links and orphans are not
  served by its AIS yet
- 🟡 `restart` (OpenSim's RemoteAdmin, `--remote-admin-password-file`): the neighbour's circuit
  closes and opens again; the home region's notice, the end of the session ("The simulator is going
  down."), a new login once it is back. Run on four NGC regions (2026-11-18)
- 🟡 `sit-cross`: a box moved over the border and back with the bot sitting on it. Run on four NGC
  regions (2026-11-18, five bots)
- 🟡 `--bots N` (accounts made through RemoteAdmin), `--stagger`: five bots on four NGC regions
  (2026-11-18). Found on Tranquillity's develop: logins at the same moment fail ("Error generating
  Login Response": `UserAccountService.MakeUserAccount`, KeyNotFoundException 'Created', SQLite
  standalone); LogoutReply often lost (queued in the Task throttle, then the agent closed:
  `LLUDPClient.Shutdown` clears the queues)
- 🟡 Each bot its own landing spot (`spread.rs`; `--same-spot` for the old behaviour): with 16–32
  bots on one spot they pushed each other metres aside, and ~95% of the failures of a soak were
  "DRIFTED" (2026-12-09, Tranquillity 1.2 candidate)
- 🟡 `land` (an account that owns the land): a 16 m square divided off, another at the region's
  east edge, both joined back; the overlay's property lines; the owner's ban list in and out;
  the ground raised, lowered and reverted, judged by the region's own LayerData patches. Run on
  four NGC regions (2026-11-18): every step right on Tranquillity's develop
- 🟡 `land-guard` (an account that does not own it): dividing, joining, terraforming it and a ban
  list change in the owner's name (`Faults::claim_agent`) all refused. Run on four NGC regions
  (2026-11-18): all refused; OpenSim's LLUDPServer drops a packet whose AgentData is not the
  circuit's (`Packet.ValidIDs`)
- 🟡 `land-faults` (what a viewer never sends; may leave the region damaged): found on
  Tranquillity's develop (2026-11-18): a divide of no land makes a parcel of no land, kept and
  stored; a ModifyLand kept to a parcel that does not exist leaves `TerrainModule`'s lock held
  (`Monitor.Exit` after the `finally`): nobody can terraform again and new arrivals get no ground
  patches until the region restarts
- 🟡 `abandoned-login` (a login whose viewer never connects, then `--login-wait` and a login) and
  `vanish` (no logout, nothing sent, a login 75 s later). Found on Tranquillity's develop
  (2026-11-18): the region kept the abandoned login and the user online, and refused the next
  login as "already logged in"; vanish right (timed out after 60 s). With Tranquillity's
  fix/login-logout both right, and five logins at once all work (`--bots 5 --stagger 0`; 4 of 5
  failed before: a SQLite store's column list read while it was being filled)
- 🟡 `hypergrid` (`--hg-region host:port:Region`, `--hg-near`): to another grid's region, a teleport
  and a crossing there as a visitor, home again, then the home grid's own teleports. For two
  Tranquillity Hypergrid standalones on one host; not yet: instant messages and friends across
  grids, the visitor's inventory and attachments
- 🟡 `hg-content` (`--hg-region`): content made on another grid used at home, a taken box rezzed and
  a notecard written there read back. Run on two Tranquillity Hypergrid standalones on one host on
  21 November 2026: both fail with `OutboundPermission` at Tranquillity's default (false; the items
  reach the home inventory, their assets stay on the other grid), both pass with it set to true
- 🟡 `hg-social` (`--hg-region`, `--hg-partner`, `--hg-login-uri`): a Hypergrid visitor's chat, IMs
  and friendship with a resident of the other grid, IMs between the grids once home, the friendship
  in both grids' buddy lists and online status, its end. Run on two Tranquillity Hypergrid
  standalones on PostgreSQL on 10 December 2026: all right but the end, which reaches only the
  side that ended it (HGFriendsModule.Delete reads the friend's last name as its grid's address)
- 🟡 `kick`: the region console's `kick user`, plain and with `--force`, through RemoteAdmin's
  `admin_console_command`; the agent must be in the home region and the neighbour first, then the
  bot must be told the operator's message, both regions must let the agent go
  (`admin_get_agents`), and the next login must work. Found on Tranquillity's develop: `--force`
  put its own text into the message ("--force Probe kick-force, round 1")
- 🟡 `groups`: one resident's use of a group (create, roles, owner, title, active group, chat, notice,
  leave, join), for Tranquillity's groups rebuild. Not yet: group land and group-owned objects; a large seeded group
- 🟡 `group-admin`: running a group with a second avatar (a closed group's join refused, an
  invitation accepted, a plain member unable to eject or promote, a role given and taken back, an
  ejection). Found on Tranquillity's develop: a plain member's ejection of the owner was answered
  as done (the owner stayed a member, but was told of the ejection); an officer could change
  neither the charter nor a role's title (both needed Change Actions). Not yet: an officer
  inviting and ejecting, declined invitations, notices to a member who turned them off
- 🟡 `group-admin` on a grid (`--partner-home` a region of another region server): the owner's
  region must show the partner's acceptance, and the partner's region the role the owner gave,
  within 5 s (each region caches Robust's answers up to 30 s); then a ban through GroupAPIv1 (on the
  list, no invitation reaches the banned avatar) and its lifting. Found on Tranquillity's develop:
  a member ejected through another region server kept the group in their viewer
- 🟡 The client's group settings: `group_profile` (GroupProfileRequest), `group_update`
  (UpdateGroupInfo), `group_role_update` (GroupRoleUpdate, the whole role)
- 🟡 `objects`: a box made, moved, taken (Objects folder), rezzed again, deleted (a copy in the
  Trash), worn (left hand, the region's choice) and taken off, and a box kept through a restart of
  the home region. Run on the Tranquillity 1.2 RC rig (2026-11-23): every step right
- 🟡 `inventory`: system folders, a folder made, renamed and moved, notecards moved, renamed, thrown
  away and brought back, a texture uploaded and fetched back, all checked after a new login. Run on
  the 1.2 RC rig (2026-11-23): right once the client renamed items as the viewer does (OpenSim
  drops a MoveInventoryItem's new name); "My Outfits" is missing from a new account
  (Tranquillity adds it since OpenSim-NGC/OpenSim-Tranquillity#537)
- 🟡 `social`: chat, IMs, a friendship (offered, accepted, ended), an IM sent offline, a teleport
  offer from the neighbour, a notecard given. Run on the 1.2 RC rig (2026-11-23): right but the
  offline IM, which the rig's region does not keep (no offline message module configured; on SQLite
  Tranquillity can keep them since OpenSim-NGC/OpenSim-Tranquillity#533)
- 🟡 The client renames items with UpdateInventoryItem and folders with UpdateInventoryFolder (Aurora's
  inventory_udp.rs), asks whether a new friend is online once a friendship it offered is accepted
  (the viewer's "requestonlinenotification"), drops a friend who ended the friendship
  (TerminateFriendship), and asks for offline IMs (RetrieveInstantMessages, Aurora's
  session_offline.rs; not yet the ReadOfflineMsgs capability); tested on the test grid
- 🟡 `scripts`: a script saved in the inventory and put into a box, read back from the box's contents,
  run, touched, a dialog answered, stopped, started, reset, saved again inside the box, a compile
  error reported. Run on the 1.2 RC rig (2026-11-23): every step right, the engine InWorldz.Phlox
- 🟡 `walk` and `walk-slow`: jumps (standing, walking, running) and low steps of 1 to 50 cm, solid
  and hollow, on a course the bot builds, measured by a script in the region; the client holds the
  jump key (`Move::Jump`) and walks slowly (`Move::Slow`). Run on Tranquillity's develop with
  ubODE, BulletSim and Jolt (2026-12-28): jumps of 0 to 7.3 m, ubODE throws the avatar up at 10 to
  40 cm and stops it at 50 cm, BulletSim stops a slow avatar at a hollow block of 1 cm. Every step
  right with OpenSim-NGC/OpenSim-Tranquillity#868,
  OpenSim-NGC/OpenSim-Tranquillity#869 and OpenSim-NGC/OpenSim-Tranquillity#870
- ⬜ `walk` on moving objects, linksets, stairs, ramps and under a low ceiling
- 🟡 `combat` and `combat-worn`: Second Life's Combat 2.0 with scripted boxes the bot makes, and with
  a slow on_damage script the bot wears, while a drifting box measures the region's physics. Run on
  Tranquillity's Combat 2.0 pull requests with Phlox and YEngine (2026-12-31): without
  OpenSim-NGC/OpenSim-Tranquillity#920 physics stood still for 150 to 241 ms, and without
  OpenSim-NGC/OpenSim-Tranquillity#921 llAdjustDamage did nothing in YEngine with one worker thread.
  Every step right with both
- ⬜ `combat-worn` with several avatars shooting at each other, on vehicles, and over a region border
- 🟡 The client's scripts (`scripts.rs`, Aurora's scripts.rs and task_inventory.rs): `create_script`,
  `save_script` (UpdateScriptAgent), `save_task_script` (UpdateScriptTask, the compile result),
  `task_inventory` (RequestTaskInventory, the file by xfer; not yet the RequestTaskInventory
  capability), `script_running` (with the engine Tranquillity names), `set_script_running`,
  `reset_script`; tested on the test grid. Not yet: SecondBot commands on them
- ⬜ The client sometimes reads a packet seconds late in the first seconds after a login: a
  KickUser the region sent at once ended the session 8 s later. Find what holds the session loop
- ⬜ More land: a terraform kept to a parcel with a selection off the 4 m grid (it edits the next
  parcel's edge), the region's Block Terraform and Allow Land Join/Divide flags, a single raised
  point on a patch's last row (sent flat)
- ⬜ More scenarios: a teleport while a crossing is under way, a seated crossing into a region
  that refuses the object
- ⬜ Run the probe in CI against a Tranquillity region: build the region server, four regions on
  localhost with RemoteAdmin, the probe against them
- 🟡 Grid survey (`ferro-probe survey`, `src/survey/`): a read-only scorecard of an OpenSim grid
  for its owner. Tier 0, no login: grid info (XML and JSON), the login address, the Hypergrid
  helo, link_region and get_region on the grid's gatekeeper and on gatekeepers named with
  `--hg`, the certificate on https (valid, dates, self-signed) and http/https mixed. Tier 1,
  one ordinary login with the owner's or a visitor's account: the reply's fields, the seed asked
  for the viewer's capability names, SimulatorFeatures, the region handshake, the simulator's
  version, RequestRegionInfo, then the logout. A closed list of HTTP operations and UDP
  messages, paced (`--interval-ms`), stopped at the first refusal; Second Life refused before
  any traffic and left when the grid info or the simulator says it. Versions judged against
  `crates/probe/data/releases.json` (dated; Tranquillity from its release notes, OpenSim from its
  tags) in neutral words. Markdown and JSON per grid, a summary page across grids (`--grids`)
- ⬜ Grid survey: keep `data/releases.json` up to date at each Tranquillity and OpenSim release
  (its `updated` date shows in every scorecard)
- ⬜ Grid survey tier 2, functional checks (rez, a script, an upload, a teleport between two
  regions): only with the grid owner's written permission and on a region the owner names for
  it; the extension point is beside `tier0.rs` and `tier1.rs`, behind an option that names the
  permission. Not started
