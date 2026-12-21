# Hills — Technical Architecture

## Goals

- Native desktop only (Linux first, Windows/macOS should "just work").
- Rust, with no general-purpose game engine. A small hand-written renderer on
  `wgpu`.
- Server-authoritative multiplayer. Supports dedicated servers **and** listen
  servers (a player hosts).
- Game rules are testable headless.

## Crate layout

```
crates/
  sim/     hills-sim     Pure game rules. No rendering, networking, threads, clocks.
  proto/   hills-proto   Message types (commands, snapshots, lobby) + encoding.
  net/     hills-net     UDP: the server's and the client's end of a connection
                         (renet), and a simulated bad link for tests.
  ai/      hills-ai      Computer opponent: reads the sim, returns player commands.
  server/  hills-server  lib: tick loop, command validation, snapshotting.
                         bin: headless dedicated server.
  client/  hills-client  bin `hills`: window, renderer, input, UI, interpolation.
                         Embeds hills-server for offline / host play.
assets/                  models/*.glb, built from the Blender scripts in src/
docs/                    design, architecture, roadmap, milestone plans
```

### Dependency rules

```
client ──► server ──► sim
   │          │  ├──► ai ──► sim (read-only)
   │          │  └──► net ──► proto
   └──► proto ◄┘        proto may depend on sim for plain data types (ids, enums)
   └──► sim (read-only: constants, terrain height/slope queries)
```

- Only `net` may depend on `renet`. It knows connections and messages,
  not seats or matches: `server` decides who plays (`NetTransport` there
  maps connections to seats).

- `sim` depends on no other workspace crate and no I/O, windowing or GPU
  crates. Allowed: `glam`, `serde`, a seeded RNG, `pathfinding`.
- `ai` reads `&Sim` and returns `Command`s; the server applies them with the
  same validation as a client's. AI seats run in the server (the embedded
  one too), never in the client. All AIs think about the same state before
  any of their commands apply, so mirrored AI battles stay exact mirrors.
- The client **never** mutates simulation state. It uses `sim` only for
  shared constants and terrain lookups (for example, picking on the
  heightmap).
- Only `client` may depend on `wgpu`, `winit`, `egui`, or audio crates.

## Simulation

- Fixed timestep: `TICK_HZ = 20` (50 ms). The server steps `sim` exactly once
  per tick.
- `Sim::step(&mut self, commands: &[PlayerCommand])` is the only mutation
  entry point.
- Seeded RNG owned by the `Sim`. No `rand::thread_rng`, no `Instant::now()`.
  The game doesn't need cross-machine determinism (we aren't using lockstep),
  but same-seed reproducibility makes tests and bug reports much easier.
- Data layout: plain `Vec<Unit>` with generational ids. 40 units and a few
  hundred projectiles don't need an ECS.

### Coordinates and units

- Meters and seconds everywhere.
- World is **Y-up, right-handed** (matches glTF / Blender's glTF exporter).
- The simulation works on the ground plane: positions are `Vec2(x, z)`, and
  height is always `terrain.height_at(x, z)`. Units don't jump or fly.
  Projectiles carry a 3D position.
- Terrain is a regular heightmap grid (start: 1 m cells, ~256×256 m map) with
  bilinear `height_at` and `gradient_at`.
- **The world origin is the map center**: the map spans `-128..128` m on x
  and z. The map's 180° rotation is then `p → -p`, which is exact in
  floating point. Rules are written so that negating the inputs negates the
  result bit for bit (symmetric terrain lookups, order-independent
  separation sums), so a mirrored battle stays an exact mirror; a test
  checks this.

### Movement and pathing

- Grid A* over the terrain grid, with edge costs weighted by slope (consistent
  with the speed formula in DESIGN.md) and blocked cells for obstacles.
- Steering: follow path waypoints, plus simple separation between units. No
  physics engine.

## Networking

**Server-authoritative snapshots with client-side interpolation.**

```
Client ──(PlayerCommand: move/attack/stop, tagged with client seq)──► Server
Server ──(Snapshot: tick, unit states, projectiles, events)──────────► Client
```

- The server sends a whole snapshot every tick (20 Hz), unreliably: a
  lost one is simply replaced by the next. On the wire positions are whole
  centimeters, facing 1/256 turns, health tenths (`hills-proto::wire`).
  Measured: 839 B at most, 304 B on average in a 20v20 fight (about
  6 kB/s per client), so a snapshot always fits one packet. No delta
  compression.
- Events (shots, hits, deaths) ride in snapshots. Each snapshot repeats
  the last 4 ticks' events with their ticks, and the client acts on each
  once, so events survive up to three lost snapshots in a row.
- Everything else (commands, welcome, refusal, match state) is reliable
  and ordered.
- The client renders roughly 100 ms (2 ticks) in the past, interpolating
  between the two snapshots that bracket render time. In a network match
  the delay adapts (`ClockParams::networked` in the client's `net.rs`): it
  grows, up to 250 ms, while snapshots arrive late or go missing, and
  shrinks back to 100 ms on a clean link. It changes slowly (10% of real
  time growing, 2% shrinking) so the change in speed on screen isn't
  noticeable. On a simulated link with 100 ms delay, ±30 ms jitter and 5%
  loss it settles near 170 ms.
- No client-side prediction of unit movement at first. RTS commands tolerate
  latency. Immediate feedback comes from local effects such as the move-order
  marker, selection and the command acknowledgement sound.
- The server validates commands: a player may only command their own units,
  and ids must exist.
- Connections are unencrypted and unauthenticated (`renet_netcode`'s
  unsecure mode). Fine for a LAN or friends; must change before a public
  server.
- A client with another `PROTOCOL_VERSION`, or one that arrives when the
  seats are taken, is told why (`ServerMsg::Refused`) and disconnected.
  `ClientMsg::Hello`'s layout must never change, so any version's hello
  can be read and refused.

### Match flow

The server runs a match through `MatchState`: `Waiting` (a seat is empty)
→ `Lobby` (everyone is here, not everyone is ready) → `Starting` (a
countdown) → `Playing` → `Over` (with the outcome and an `EndReason`:
wiped out, time up, forfeit). The sim stands still until `Playing`.
Clients are told on every change, and get a `Roster` (who holds each
seat, who is ready, who wants a rematch, who dropped out) whenever that
changes.

`MatchRules` in `ServerConfig` holds the rules. Offline play starts at
once. A network match waits for both players to be ready and counts down
3 s. A player who quits forfeits; one whose connection drops (10 s of
silence, `NetConfig::timeout`, or a failed connection) has a grace period
of 30 s to come back, counted from the last packet heard from them (so
20 s remain after a timeout). Play goes on meanwhile and the transport
keeps the seat for them.

The transport knows a player by their `PlayerKey`: a random number each
game installation makes up once (`player_key.txt` beside the settings)
and sends in the connection handshake's user data. A kept seat goes only
to a connection with its last holder's key. A connection whose key
matches a seat's current holder takes that seat over at once if the
holder has been silent for 2 s (`NetConfig::replace_after`): the player
restarted the game before the old connection timed out, and the server
above the transport never sees them leave. The key is not a secret from
anyone who can read the traffic; see the note on encryption above.

`ServerMsg::Welcome` means "a match has been set up": it is the reply to
hello, and it is sent again for a re-rolled map and for a rematch. A
rematch (asked for by every player) is the next seed with sides swapped.
The swap lives in the server alone: transports keep their seats and
`Server::line` translates between a transport's seat and the player on
it. The dedicated server also sets up a new match once a match is over
and the players have left (stragglers are sent away after 30 s).

The time limit is a sim rule (`SimConfig::limits`), so it holds offline
too; snapshots carry the ticks left on the clock.

### Transports

One `Transport` trait in `hills-server` with two implementations:

| Transport | Used for | Implementation |
|---|---|---|
| `LocalTransport` | offline play, the host's own client in listen-server mode | `std::sync::mpsc` channels; messages passed as values (no encoding) |
| `NetTransport` | remote clients (dedicated server, or the joining player in listen-server mode) | `renet` over UDP; messages encoded with `postcard` |
| `HostTransport` | a listen server | the host's seat on a `LocalTransport`, the other on a `NetTransport` |

The client's side of these is `Connection` (`conn.rs`): a
`LocalConnection` to a server in the same process, or a `NetClient` over
UDP. The game sends and receives through it without knowing which, so
offline, host and join take the same code path. Offline mode is a server
with two local seats (or one local seat and an AI seat).

### Server modes

| Mode | Where the server runs | Seats |
|---|---|---|
| Offline / sandbox | thread inside the client | local + local/AI |
| Host (listen server) | thread inside host's client | local + remote |
| Dedicated | `hills-server` binary | remote + remote |

## Client

- `winit` event loop, `wgpu` renderer, `egui` for UI and debug panels.
- The window (`app.rs`) shows one of three things: the start menu, a
  connecting screen while a join is in progress (`PendingJoin`, polled
  each frame so the window never blocks on the network; a join told the
  match is full is retried for 15 s), or a match (a
  `Session`: the `Game`, its renderer and, when offline or hosting, the
  embedded server). `--offline`, `--host` and `--join` skip the menu.
- `Game` (`game.rs`) holds everything about a match that doesn't need a
  window: the `Connection`, the snapshot buffer, camera and selection.
  It takes "my team" from the server's latest `Welcome`, never assuming
  blue, and follows the server's `MatchState` and `Roster`. A `Welcome`
  in the middle of a connection (another map, a rematch) starts the game
  over: new map, snapshot buffer, camera, selection and groups;
  `Game::map_version` tells the window to rebuild the renderer. A lost connection comes back from `Game::poll`
  as an error with a reason fit to show, and the window returns to the
  menu with it.
- `match_ui.rs` draws what a match shows over the field: the HUD (each
  army's units and HP, the clock, the selection count), the lobby before
  a network match and the result after any match. They return what the
  player clicked; the window sends it.
- Sound (`audio.rs`, `kira`): `Game` queues a `Cue` for each thing worth
  hearing (events in the view as render time passes them, orders sent,
  the countdown, the result) and the window plays them once a frame.
  Battle sounds are placed by the camera: quieter the farther it is from
  them, panned by where they are across the view; at most three of one
  kind start within 60 ms, so a volley isn't twenty copies of one sound.
  The numbers are in `AudioParams`. No audio device, no sound; nothing
  else changes. Headless paths (tests, `--screenshot`) never open one.
- Control groups (`selection.rs`) exist only in the client. The server
  sees ordinary commands.
- `settings.rs` keeps the menu's last address, port and volume in a small text
  file in the user's config directory.
- Tuning, restart, path drawing and seat switching are debug tools for
  offline play. They are hidden in network matches, where the server
  ignores them anyway (`ServerConfig::allow_debug`).
- `hills --screenshot` renders a scene or a UI screen (`--ui`) to a PNG
  without a window, for checking visuals from scripts.
- Renderer, kept small on purpose:
  - Terrain: one heightmap mesh, vertex normals, slope/elevation tinting and
    contour lines in the fragment shader.
  - Meshes: `.glb` loaded with `gltf`, drawn with GPU instancing (one draw
    call per mesh type).
  - One directional light with a single shadow map.
  - Overlays: selection circles, health bars, drag box, move markers.
- Camera: perspective RTS camera with a fixed pitch, panning and zoom.
- Picking: cast a ray from the cursor against the heightmap for ground clicks,
  and against unit bounding circles for unit clicks.

## Dependencies (planned)

Versions are pinned so they work together. `egui-wgpu` decides which `wgpu`
and `winit` we can use.

| Crate | Version | Used by |
|---|---|---|
| `glam` | 0.34 | sim, client |
| `serde` | 1 | sim, proto |
| `postcard` | 1.x (stable) | proto |
| `renet`, `renet_netcode` | 2 | net |
| `wgpu` | 30 (what egui-wgpu 0.38 requires) | client |
| `winit` | 0.30 (what egui-winit 0.38 requires) | client |
| `egui`, `egui-wgpu`, `egui-winit` | 0.38 | client |
| `gltf` | 1.4 | client |
| `bytemuck` | 1 | client |
| `pollster` | 1 | client |
| `renet` | 2 | server, client |
| `pathfinding` | 4 | sim |
| `kira` | 0.12 (`cpal`, `wav`, `pcm` features only) | client |
| `log` + `env_logger` | | all binaries |
| `anyhow` | 1 | binaries only (libraries use typed errors) |
