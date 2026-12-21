# hills

A 1v1 multiplayer micro-RTS: two players, 20 identical ranged units each,
fighting over rolling hills. Climbing is slow, but high ground hits harder.
It's inspired by cavalry archer fights in Age of Empires II.

Written in Rust on `wgpu` without a game engine. Multiplayer is
server-authoritative.

- [Game design](docs/DESIGN.md)
- [Architecture](docs/ARCHITECTURE.md)
- [Roadmap](docs/ROADMAP.md)

## Build

```sh
cargo run -p hills-client                # game (start menu)
cargo run -p hills-client -- --offline   # straight into a match against the AI
cargo run -p hills-client -- --battle    # the same, your army already charging
cargo run -p hills-client -- --host      # host a match on UDP port 47800
cargo run -p hills-client -- --join 192.168.1.20   # join one
cargo run -p hills-server -- --listen     # dedicated server on UDP port 47800
cargo run -p hills-server -- --battle    # headless 20v20, prints the result
cargo test --workspace

# Render a fixed scene to a PNG and exit (needs a GPU):
cargo run -p hills-client -- --screenshot out.png [--seed N] [--ticks N] \
    [--camera x,z,dist] [--select-all] [--paths] \
    [--ui menu|menu-notice|connecting|waiting|starting|over]
```

On Fedora the client needs Vulkan: `sudo dnf install vulkan-loader
mesa-vulkan-drivers`.

Controls:

- Arrow keys or screen edges to pan, scroll to zoom.
- Left-click or drag to select, shift to add, Esc to deselect.
- Right-click the ground to move, or an enemy to attack.
- `A` then left-click: attack-move. `S`: stop. `H`: hold position.
- Hover over an enemy with units selected to see your damage bonus or
  penalty from height.
- `F2`: live tuning window (offline only). With `--opponent none`, the
  debug panel can switch you to the red side.

## Playing over the network

One player hosts and the other joins, from the start menu or the command
line:

```sh
hills --host [port]        # you play blue; waits for the other player
hills --join <address>     # you play red; address is a name or IP, port optional
```

The match starts with a 3 s countdown once both players are in and ready.
It lasts at most 8 minutes; then the army with more health left wins. A
player who quits forfeits. A player whose connection drops has 30 s to
join again before forfeiting.

- The host's game shows the address to give the other player. Both
  computers must reach each other: the same LAN, a VPN, or a forwarded
  port on the host's router.
- The game uses one UDP port, 47800 unless you choose another. On Fedora
  the host has to open it in the firewall:

  ```sh
  sudo firewall-cmd --add-port=47800/udp               # until the next reboot
  sudo firewall-cmd --permanent --add-port=47800/udp   # for good
  ```

  The joining player needs no firewall change.
- `hills-server --listen [address|port]` runs a server with no player of
  its own: the first to join plays blue, the second red, and a new match
  is set up once a match is over and both have left.
- Connections are not encrypted or authenticated. That's fine on a LAN or
  between friends, not for a public server.
- The debug panel shows ping, packet loss and traffic. To see how the game
  holds up on a poor connection, join with `--bad-link
  delay_ms,jitter_ms,loss_pct`, for example `--bad-link 100,30,5`.

![The start menu](docs/screenshots/m4b-menu.png)

![Hosting, waiting for the other player](docs/screenshots/m4b-waiting.png)

## Status

M4 is built: matches against the AI or against another player over UDP.
Maps have a river with fords, trees, ruins, houses and towers, all drawn
with models built from Blender scripts ([assets](assets/README.md)), with
water and sun shadows. Units find slope-aware paths around obstacles.
Slope changes speed, height changes damage, and the match ends when a
side is wiped out or forfeits. Offline play runs against an embedded
server, against the AI by default (`--opponent none` for the sandbox,
where red only shoots what comes into range and the debug panel can
switch you to it). Offline, the debug panel can change the opponent at
restart and draw your selected units' paths. Watch AI against AI headless
with `cargo run -p hills-server -- --battle --ai a,b`.

![A fight at a ford](docs/screenshots/m3c-ford-fight.png)

![A whole map](docs/screenshots/m3c-overview.png)
