# Hill-climbing Riff (UI + speed)

## Headless screenshots (never shows a window)
```bash
cargo build
RIFF_SHOT=/tmp/out.png RIFF_ROUTE=home RIFF_SHOT_DELAY=4000 ./target/debug/riff
```
The window opens unfocused and parked off-screen, navigates, captures itself and quits.
Never run Riff without RIFF_SHOT (that opens a real window over the user's work), never
use synthetic clicks, and never move the window on screen.

- `RIFF_ROUTE`: `home` | `liked` | `search` | `search:<query>` | `lib:<n>` (n-th library item;
  0 = Liked Songs, then playlists, albums, artists) | `playlist:<id>` | `album:<id>` | `artist:<id>`
- `RIFF_SHOT_DELAY` ms after navigating (images load async; 4000-6000 is safe)
- `RIFF_SHOT_W` / `RIFF_SHOT_H` window size in points (default 1400x900; also try 1100x700 and 1800x1100)
- Output is 2x retina PNG. View it with the Read tool and compare against the Spotify desktop client.
- Shot runs don't write state.json / snapshot.json. They use the user's real login (cached tokens), so
  they never need a browser. If a run ever logs `waiting for Spotify login`, stop and report it.

## Timing
`RUST_LOG=riff=info` prints `timing: <milestone> at <ms> ms` lines (see `crate::mark`). Add marks
for anything you optimise and report before/after numbers. A cold start = move
`~/Library/Application Support/riff/snapshot.json` aside **in your own copy only**? No: don't touch the
user's data dir. Measure warm start, and measure network paths by logging durations around API calls.
