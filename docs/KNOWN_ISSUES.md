# Known issues

As of 2026-12-21, after M5 (master at `f129b9a`). Each item says what
happens, why, and what a fix would take where that's known. Nothing here
fails a test; CI is green.

## Not yet tried by a person

Everything below passed automated tests or a screenshot check, and no
more than that.

- **M5 at the window.** Clicking through the lobby (ready, another map,
  countdown), a full match, the result window, a rematch with sides
  swapped. Only "a host and a joiner both reach the lobby" was run in
  real windows.
- **The sounds.** Nobody has heard them. They are synthesized by
  `assets/src/sounds.py`, load in a test, and a battle ran with the audio
  device open at 2% volume without errors. Whether they sound right, and
  their levels against each other, is unknown.
- **Dropping out and rejoining for real** (pulling a cable, killing the
  game). Tested with headless clients on one machine only.
- **Two real computers.** Every network test so far is loopback, with or
  without the simulated bad link.
- **HUD layout and size**, control groups and double-click in a real
  fight.
- **Older checks still open:** the start menu with a mouse (M4b), the
  M3c playtest (map content, AI), click accuracy at 150% display scaling
  and a clean window close (M1).
- **Windows and macOS.** Never built or run there. The settings path
  falls back to `%APPDATA%` on Windows by reading of the code only.

## Network matches

- **A frozen player forfeits after about 40 s, not 30.** The 30 s grace
  period starts when the server notices the drop, and it notices after
  10 s of silence (`NetConfig::timeout`). Fix: shorten the timeout, or
  count the grace period from the last packet.
- **Rejoining within those first 10 s is refused as "the match is
  full"**, because the old connection still holds the seat. The game
  retries for 15 s, so it gets in, but the player sees "The match is
  full. Trying again" meanwhile. Fix: let a new connection from the same
  address replace a silent one.
- **A seat is kept by IP address only.** During a grace period anyone
  from the same address gets the seat: two players behind one router, or
  two windows on one machine, could take each other's. A real fix needs
  some identity (a token from the first welcome would do).
- **A killed game counts as a drop, not as quitting**, so the other
  player waits out the grace period. Only closing the game normally
  forfeits at once.
- **The game doesn't reconnect by itself.** When its connection drops it
  goes back to the menu with "The match ended"; the player has to click
  "Join" again within the grace period. After rejoining, selection and
  control groups are gone.
- **If the host drops, the match is over.** The server runs inside the
  host's game. The grace period only helps the joining player (or both
  players on a dedicated server).
- **Orders are accepted before the match starts.** A command sent in the
  lobby or during the countdown is applied to the sim, so units can have
  orders at tick 0. This was already so in M4. Decide whether it's a
  feature (queue an opening move during the countdown) or should be
  refused until `Playing`.
- **The dedicated server sends a lingering player away 30 s after a
  match ends**, even one who has asked for a rematch and is waiting for
  an answer.
- **The host has no latency** and the joiner has the network's. By
  design for now (M4 decision 9).
- **No encryption or authentication.** Anyone who can reach the port can
  join. Fine on a LAN, not on a public server (M4 decision 4).
- **The lobby shows sides, not names.** The game sends a fixed name
  ("player", "local 0") that nothing displays.

## Match rules and HUD

- **The HUD can show equal HP while the server names a winner.** At the
  time limit the server compares exact totals; the HUD shows whole
  numbers from snapshots, which carry HP in tenths. A win by less than
  half a point looks like a tie that someone won.
- **The time limit isn't in the tuning window.** It can only be changed
  in code (`MatchLimits::time_limit`). The sandbox (`--opponent none`)
  turns it off.
- **The AI is seeded from the server's first seed, not each match's.**
  After a rematch or a re-roll the map changes but the AI's random
  choices repeat (`make_ais` in `server.rs`).
- **Offline, "Play again" and "Restart" differ.** The result window's
  "Play again" goes to the next map; the debug panel's "Restart" replays
  the same one. In the sandbox "Play again" asks for both seats at once
  and sides don't swap.
- **The disconnect rules are provisional.** You accepted the forfeit
  rule in M4 "for now" and M5 added the grace period; what a drop should
  cost hasn't been revisited beyond that.

## Sound

- **The result sound comes about 100 ms before the last deaths** are
  seen and heard: the result arrives at once, the view runs behind by
  the interpolation delay.
- **In a volley most shots are silent on purpose**: at most three of one
  kind of battle sound start within 60 ms (`AudioParams`). The numbers
  are guesses.
- **The audio device is opened once, at startup.** Plugging in
  headphones later, or starting with no device and adding one, isn't
  followed until the game restarts.

## Tests and tooling

- **Tests that tick the server as fast as possible are sensitive to
  machine speed** where they also wait on real time. One such test
  failed CI on the M5a merge (fixed: its bots no longer fight in the
  background). `a_rematch_swaps_sides_on_the_next_seed` still needs each
  bot's first order to arrive within a 3 s (60 tick) match; it passed
  eleven runs pinned to two cores, but it's the one to suspect if CI
  flakes. Reproduce with `taskset -c 0,1 cargo test --workspace` in a
  loop.
- **`hills --screenshot --ui` has no test** (it needs a GPU, which CI
  lacks). It panicked on every UI screen on the M4b branch and nothing
  caught it; it was found by hand and fixed before the merge.
- **M3a's pathfinding target is unmet:** 40 repaths in under 5 ms.
  Re-measure on a quiet machine (`planning_cost`, an ignored test in
  `crates/sim/tests/pathing.rs`).
- **CI warns that `actions/checkout@v4` runs on a deprecated Node.js.**
  Harmless today; bump the action when a newer major is out.
- **Settings are saved only when you host, join or move the volume
  slider**, not on quit.
- **Docs leftovers:** `docs/screenshots/m4b-menu.png` and
  `m4b-waiting.png` are no longer linked; the roadmap table doesn't mark
  M1 to M5 as done.
