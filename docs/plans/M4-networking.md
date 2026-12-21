# M4 — Networking

**Branch:** `m4-networking` (planning) · **Status:** decisions signed off
2026-12-20; M4a in progress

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

- [ ] `Transport` grows `events()` (seat joined, seat left) so the server
  can react; `LocalTransport` reports its seats as joined at start.
- [ ] A transport that combines a local seat and remote seats (for
  hosting).
- [ ] `hills-server --listen <addr>`: seats in order of arrival, a third
  client refused, a version mismatch refused with a reason
  (`ServerMsg::Refused`).

### Phase 4 — match start and forfeit

- [ ] The server's match state: waiting for players → countdown →
  playing → over, sent to clients (`ServerMsg::Match`). The sim doesn't
  step until playing.
- [ ] Forfeit on disconnect or timeout; after a match ends and both seats
  are empty, a new match with a new seed.
- [ ] Offline play skips waiting and countdown, so nothing changes there.

### Phase 5 — end-to-end tests and finish

- [ ] A headless client (AI picks its commands from snapshots it
  receives, not from the server's sim) and the two full-match tests of
  done-when 6.
- [ ] Tests for: third client refused, wrong version refused, forfeit on
  drop, forfeit on timeout.
- [ ] CI runs them. Measure bandwidth and note it here. Update
  ARCHITECTURE.md.

## M4b tasks (branch `m4b-net-client`)

### Phase 6 — one connection type

- [ ] `Connection` in the client: local channel or `NetClient` behind one
  interface. `Game` uses it everywhere `LocalConnection` is used now.
- [ ] `--host [port]` and `--join <addr>`.
- [ ] The game follows the server's match state: waiting, countdown,
  playing, over, disconnected.

### Phase 7 — the joining player

- [ ] Camera starts on the player's own army; the win/lose banner, hover
  readout and selection use the player's team throughout (audit for
  places that assume blue).
- [ ] Restart and tuning controls hide in network matches (decision 10).

### Phase 8 — menu and readout

- [ ] Start menu: play the AI, host (port), join (address), quit.
  Returning to the menu from a finished or dropped match.
- [ ] Network readout in the debug panel (done-when 5).

### Phase 9 — bad networks and finish

- [ ] Adaptive interpolation delay (decision 12), tested against recorded
  arrival times from the simulated bad link.
- [ ] A `--bad-link delay,jitter,loss` debug flag on `--join` to try it
  by eye in a two-window run.
- [ ] README: hosting, joining, the firewall line. Screenshots of the
  menu. CI green.
