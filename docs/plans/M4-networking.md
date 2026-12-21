# M4 — Networking

**Branch:** `m4-networking` (planning) · **Status:** decisions signed off
2026-12-20; M4a done and merged; M4b built on `m4b-net-client`, not yet merged (see the note at the end)

M4 ships in two parts. The first is headless, like M1a, M2a and M3a/b:

| Part | Branch | Phases | Nature |
|---|---|---|---|
| **M4a** | `m4a-net-headless` | 1–5 | New `hills-net` crate: message encoding, UDP transport for the server, a client connection, a simulated bad link for tests. Dedicated server that listens. Minimal match start and disconnect rules. Two headless clients play a full match over real UDP sockets in tests and CI. |
| **M4b** | `m4b-net-client` | 6–9 | `client`: one connection type for offline, host and join; `--host` / `--join` and a small start menu; a network readout; interpolation that copes with jitter and loss; the joining player's view. |

## Goal

Two people play a match on two computers. One hosts from the game, or both
join a dedicated `hills-server`. The game stays server-authoritative with
snapshot interpolation, exactly as offline play already works; M4 swaps
the in-process channel for UDP and deals with what a real network adds:
delay, jitter, loss, a peer that vanishes.

## Done when

### M4a (headless)

1. `ClientMsg` and `ServerMsg` have a compact binary encoding with a
   round-trip test for every variant, and decoding rejects garbage without
   panicking.
2. A snapshot of a full 20v20 fight fits in one UDP packet (at most
   1100 bytes), measured in a test. Bandwidth per client is measured and
   written down here.
3. `hills-server --listen <addr>` accepts two clients, gives them the two
   seats, and starts the match when both are in. A third client is turned
   away with a reason.
4. A client with the wrong protocol version or a different game build is
   refused with a readable reason, not silently ignored.
5. If a player disconnects or times out mid-match, the other player is
   told and wins. The server then waits for two new players.
6. A test plays a whole match between two headless clients (AI-driven)
   over real UDP sockets on 127.0.0.1, and again through a simulated bad
   link (100 ms delay, ±30 ms jitter, 5% loss). Both must end, and both
   clients must see the same result as the server. CI runs both.
7. The sim, the AI and offline play are untouched: every existing test
   passes, and mirrored battles are still exact.

### M4b (client)

1. `hills --host [port]` runs a match as blue with the server in-process
   and waits for a joiner; `hills --join <addr>` joins as red. With no
   flags a small start menu offers: play the AI, host, join (address box).
2. Offline, host and join share one code path in the client: the game
   talks to a `Connection`, whatever is behind it.
3. While waiting for the opponent, connecting, or after a disconnect, the
   game shows a plain status line and a way back to the menu. It never
   hangs or panics on a dead server.
4. The joining player starts with the camera on their own army, and "my
   units" / "enemy units" are right for both sides (selection, hover
   readout, win/lose banner).
5. A network readout in the debug panel: ping, packet loss, bytes per
   second in and out, snapshot buffer depth.
6. Movement stays smooth at 100 ms delay with ±30 ms jitter and 5% loss
   (checked with the simulated bad link, in a test for the interpolation
   buffer and by eye in a two-window run on one machine).
7. `README.md` explains hosting, joining and the firewall port. CI is
   green.

## Out of scope for M4

NAT hole punching, a relay or a master server (direct IP only: LAN, or a
forwarded port). Accounts, matchmaking, encryption (see decision 4).
Reconnecting to a match in progress. Spectators and more than two
players. Client-side prediction and lag compensation (commands are
RTS-style: latency shows as a short delay before units react). Delta
compression. Replays. A lobby with chat, map choice or ready buttons: M5's
match flow.

## Decisions (signed off 2026-12-20)

1. **`renet` 2 over UDP, with `renet_netcode`**, as ARCHITECTURE.md
   already says. It gives connection handshakes, timeouts, and reliable
   and unreliable channels, with no async runtime. Alternative: plain
   `std::net::UdpSocket` with our own reliability, which is more code and
   more bugs for no gain here. Phase 1 starts by checking that its
   versions build on our Rust version.
2. **A new crate, `hills-net`**, holds everything that touches `renet`:
   the channel setup, the server-side `NetTransport`, the client-side
   `NetClient`, and the simulated bad link. `server` and `client` depend
   on it; `sim`, `ai` and `proto` don't. This keeps `renet` out of the
   crates that don't need it and lets headless tests use the client side
   without the game binary.
3. **Encoding with `postcard` 1.x** (ARCHITECTURE.md), in `hills-proto`.
   Three channels: commands and lobby messages reliable and ordered;
   snapshots unreliable, where only the newest matters.
4. **No accounts and no encryption yet.** `renet_netcode`'s unsecure mode:
   anyone who can reach the port can join. Fine for LAN and friends;
   revisit before any public server.
5. **Snapshots are whole, sent every tick, and must fit one packet.**
   Positions and health are packed into small integers (centimeters,
   whole HP) inside `hills-proto`. No delta compression: 20 packets a
   second of about 1 KB is roughly 20 KB/s per client.
6. **Effects survive packet loss by repetition.** Hits, deaths and shots
   fired ride in snapshots today. Each snapshot will carry the events of
   the last 4 ticks, tagged with their tick, and the client ignores the
   ones it has seen. The state itself is never wrong after a loss, since
   every snapshot is complete.
7. **Minimal match start.** The server holds the sim still until both
   human seats are filled, then counts down 3 seconds and starts. Seats
   go in order of arrival: first is blue (team A), second is red. The
   full lobby is M5.
8. **A disconnect is a forfeit.** If a player's connection drops or times
   out (10 s without a packet), the other player wins. No rejoining in
   M4. *The user accepted this for now and wants the disconnect
   rules rebalanced later (grace period, rejoining, what a drop costs),
   so keep the timeout and the forfeit rule in config and in one place.*
9. **Hosting is a server thread inside the game**, as offline play is
   now: the host's own seat stays on the in-process channel (no encoding,
   no delay), the joiner's seat is on UDP. The host has a small
   advantage: zero latency.
10. **Debug messages stay off for network matches** (live tuning, restart,
    path overlay). The server's tuning is sent in `Welcome`, as now.
11. **Default port 47800/UDP.** Fedora's firewall blocks incoming UDP by
    default, so the host has to open it; the README will give the
    `firewall-cmd` line. The game prints the address to share.
12. **The interpolation delay adapts.** It starts at 100 ms and grows
    (up to 250 ms) when snapshots arrive late, then shrinks back slowly.
    Offline play keeps the fixed 100 ms.
13. **Testing without two computers.** Automated: loopback sockets and
    the simulated bad link, in CI. By hand: two windows on one machine,
    `hills --host` and `hills --join 127.0.0.1`. A two-machine run is
    for the user when convenient, and isn't needed to finish M4.

## Crate changes

```
client ──► server ──► sim
   │          │  └──► ai
   │          └──► net ──► proto ──► sim
   └──► net
   └──► proto
```

`hills-net` is new (decision 2). `hills-proto` gains the encoding.
`hills-server` gains seat assignment for remote clients, the match-start
hold, and the forfeit rule. `hills-sim` and `hills-ai` don't change,
except one new `Outcome` reason if needed for forfeits (to be decided in
phase 4: it may live in the server's messages instead).

## M4a tasks (branch `m4a-net-headless`)

### Phase 1 — encoding

- [x] `postcard` 1.2 added to `[workspace.dependencies]` (it needs Rust
  1.88; we're on 1.95). *The `renet` check moved to phase 2, where it's
  first used.*
- [x] `hills-proto`: `ClientMsg::encode` / `decode` and the same for
  `ServerMsg` (`wire.rs`). `Snapshot` has a compact wire form: positions
  in whole centimeters (clamped to ±327 m), facing in 1/256 turns, health
  and damage in tenths (a living unit never rounds to 0). In-process
  messages skip encoding and keep full precision. Tests: a round trip of
  every variant; random bytes, truncations and flipped bytes never panic;
  a decoded snapshot is within rounding of the original and re-encodes to
  the same bytes. *Measured over five 20v20 fights: **largest snapshot
  839 B, mean 304 B, about 6.1 kB/s per client** at 20 Hz (limit 1100 B).*
- [x] Snapshots carry the last 4 ticks' events with their ticks
  (`TimedEvent`, `EVENT_HISTORY_TICKS`); the client's snapshot buffer
  hands each out once, tested with lost snapshots. `PROTOCOL_VERSION` 6.

### Phase 2 — `hills-net`

- [x] `renet` 2.0 and `renet_netcode` 2.0 build on our Rust version and
  are in `[workspace.dependencies]`. Two reliable channels (one each way)
  and an unreliable one for snapshots. `DEFAULT_PORT` 47800.
- [x] `NetServer`: binds a socket, reports connections, messages and
  disconnections with a reason (left, timed out, kicked, failed), sends,
  and can `kick` a connection after a grace period so a message saying
  why still reaches it. *Seats are not its business: `hills-server` maps
  connections to seats in phase 3, because the `Transport` trait lives
  there and `hills-net` must not depend on the server.*
- [x] `NetClient`: connect, send, poll, a state with a reason fit to show
  the player ("no answer from the server", "the server stopped
  responding", "the server closed the connection"), and ping, loss and
  bytes per second. Snapshots that overtake the welcome are dropped, so
  the welcome is always first.
- [x] `BadLink`: a UDP relay on localhost that delays, jitters and drops
  packets from a seed. It relays datagrams, so the whole real stack runs
  through it.
- [x] Loopback tests over real sockets (8): messages both ways, a closed
  client noticed at once, silent client and silent or missing server
  time out, a dropped server tells its clients, a kicked client gets its
  message first, stray packets ignored, and through a bad link (50 ms,
  ±20 ms, 10% loss) every reliable message arrives in order.

*Found while reading `renet_netcode`:*

- *Its handshake drops a client with a different protocol id without an
  answer, so the id is a constant and the version check is ours (a
  refusal message in phase 3).*
- *Unsecure mode has a fixed 15 s timeout. Ours (`NetConfig::timeout`,
  10 s) runs on top and is the one that fires; it can be changed in one
  place but not raised past 15 s without secure mode.*
- *Unsecure mode doesn't check the address a client used, so a host
  behind a forwarded port works without knowing its public address.*

### Phase 3 — the server listens

- [x] `Transport` grew `poll_left` (seats whose client went away),
  `close` (end a seat's connection once what was sent has arrived) and
  `flush`. *No "joined" event: a seat counts once its client says hello,
  as before.*
- [x] `NetTransport` (in `hills-server`): gives its seats to connections
  in order of arrival and reports departures. `HostTransport` combines a
  local seat with remote ones.
- [x] `hills-server --listen [addr|port]`: default `0.0.0.0:47800`. A
  client that arrives when the seats are taken is refused ("the match is
  full"), and one with another protocol version is refused with which
  side is older (`ServerMsg::Refused`); its seat is free again at once.
  With `--ai b`, one remote player plays the server's AI.
  *"A different game build" is covered by the protocol version and by
  the map hash the client already checks; there is no separate build
  tag.*

### Phase 4 — match start and forfeit

- [x] `MatchState` (waiting → starting → playing → over), sent to clients
  as `ServerMsg::Match` after the welcome and on every change. The sim
  doesn't step until playing. While waiting, a newcomer gets one snapshot
  so it can show the field.
- [x] `MatchRules` in `ServerConfig`: wait for players, countdown,
  forfeit on leave, rematch, linger time. Leaving or timing out
  mid-match forfeits (`Over { forfeit: true }`; the sim's own outcome
  stays undecided). Leaving during the countdown goes back to waiting.
  With `rematch` (the dedicated server), once a match is over and the
  players are gone, or 30 s have passed, a fresh match is set up on the
  next seed. *The forfeit is the server's ruling, not a sim outcome, so
  `hills-sim` is untouched.*
- [x] Offline play uses `MatchRules::offline()` (the default): playing
  from the first tick, as before.

### Phase 5 — end-to-end tests and finish

- [x] Headless clients (`Bot` in `crates/server/tests/net.rs`) that know
  only what the network sends them: they check the map hash like the
  game does and attack-move at the enemy's centroid once a second.
  *Not `hills-ai`: it reads orders, cooldowns and projectile targets
  that snapshots don't carry.* Two full matches: over plain loopback as
  fast as it goes, and at the real 20 Hz through `BadLink` (100 ms,
  ±30 ms, 5% loss each way; damage ×4 so it takes about 30 s). Both end,
  both clients agree with the server on the result, and each client saw
  every death the server recorded.
- [x] Tests for: waiting and countdown (and leaving during it), third
  client refused, other version refused and its seat freed, forfeit on
  leaving, forfeit on timeout, rematch on the next seed, one player
  against the server's AI, and a host in-process against a UDP client.
- [x] CI runs them (`cargo test --workspace`) and starts
  `hills-server --listen`. ARCHITECTURE.md, DESIGN.md and README updated.
  *Bandwidth through the bad link, for a bot polling far faster than a
  game would: about 3.6 kB/s down. Up is acknowledgements, one small
  packet per poll, so it scales with the client's frame rate; M4b's
  readout will show the real figure.*

*M4a done-when: 1–7 all met. For 7: the sim and AI are unchanged, all
their tests pass, and offline play takes the same path as before.*

## M4b tasks (branch `m4b-net-client`)

### Phase 6 — one connection type

- [x] `Connection` in the client: local channel or `NetClient` behind one
  interface. `Game` uses it everywhere `LocalConnection` is used now.
- [x] `--host [port]` and `--join <addr>`.
- [x] The game follows the server's match state: waiting, countdown,
  playing, over, disconnected.

### Phase 7 — the joining player

- [x] Camera starts on the player's own army; the win/lose banner, hover
  readout and selection use the player's team throughout (audit for
  places that assume blue).
- [x] Restart and tuning controls hide in network matches (decision 10).

### Phase 8 — menu and readout

- [x] Start menu: play the AI, host (port), join (address), quit.
  Returning to the menu from a finished or dropped match.
- [x] Network readout in the debug panel (done-when 5).

### Phase 9 — bad networks and finish

- [x] Adaptive interpolation delay (decision 12), tested against recorded
  arrival times from the simulated bad link.
- [x] A `--bad-link delay,jitter,loss` debug flag on `--join` to try it
  by eye in a two-window run.
- [x] README: hosting, joining, the firewall line. Screenshots of the
  menu. CI green.

### M4b progress (finished 2026-12-20, branch `m4b-net-client`)

Built and tested:

- Phase 6: `Connection` (local or UDP) in `conn.rs`; `Game` follows
  `MatchState` and reports a lost connection with its reason; `--host
  [port]`, `--join <addr>`, `--offline`. `spawn_host` in `hills-server`.
- Phase 7: the camera starts over the player's own army; selection, the
  hover readout and the banner go by the player's team (a test joins two
  games over UDP and checks both sides). Tuning, restart, paths and seat
  switching are hidden in network matches.
- Phase 8: start menu (play the AI, host, join, quit), a connecting
  screen, waiting / countdown / match-over banners with "Back to menu",
  and ping, loss and kB/s in the debug panel.
- Phase 9: adaptive interpolation delay (`ClockParams::networked`): in a
  simulated bad minute (100 ms ± 30 ms, 5% loss) 18 underruns with the
  fixed delay, 0 adaptive, settling at 172 ms and back to 100 ms on a
  clean link. `--bad-link delay_ms,jitter_ms,loss_pct` on `--join`.
- `hills --screenshot out.png --ui menu|menu-notice|connecting|waiting|
  starting|over` renders the UI screens without a window.
- Tried for real on one machine: `hills --host` and `hills --join
  127.0.0.1 --bad-link 100,30,5` in two windows: waiting, countdown,
  play at about 58 FPS each, forfeit by timeout when the joiner was
  killed.

README (hosting, joining, the `firewall-cmd` line), ARCHITECTURE (client
section) and menu screenshots are done. Along the way `--screenshot
--ui` turned out to panic (egui 0.38 refuses to drop unapplied texture
updates); fixed in `screenshot.rs`.

Not yet tried by a person: the menu with a mouse, leaving a match from
the banner, two real computers.
