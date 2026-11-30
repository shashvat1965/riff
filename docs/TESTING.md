# Testing Riff

Riff has a headless test mode so UI and playback changes can be checked
without a window ever appearing on screen.

## Screenshots: `RIFF_SHOT`

```bash
cargo build
RIFF_SHOT=/tmp/riff/home.png RIFF_ROUTE=home RIFF_SHOT_DELAY=4000 ./target/debug/riff
```

The window opens unfocused and parked off-screen, navigates, captures itself
(an app may capture its own window without screen-recording permission) and
quits. Shot runs never write `state.json` or `snapshot.json`.

- `RIFF_ROUTE`: `home` | `liked` | `search` | `search:<query>` | `lib:<n>` (n-th
  library item; 0 = Liked Songs) | `playlist:<id>` | `album:<id>` | `artist:<id>`
- `RIFF_SHOT_DELAY`: ms to wait after navigating (images load async)
- `RIFF_SHOT_W` / `RIFF_SHOT_H`: window size in points (default 1400x900)
- Output is a 2x (Retina) PNG.

## Click scripts: `RIFF_SCRIPT`

```bash
RIFF_SHOT=/tmp/riff/x.png RIFF_SCRIPT=steps.txt ./target/debug/riff
```

Drives the hidden window with real input: mouse events are delivered as
native `NSEvent`s straight to gpui's view (so AppKit never activates the app
or moves your cursor), keys go through `Window::dispatch_keystroke`, and text
through the text field's input handler. One step per line:

| Step | Meaning |
|---|---|
| `click X Y [n]` | left click (n = 2 for a double click) |
| `rclick X Y` | secondary click (sent as control-click) |
| `move X Y` | hover |
| `drag X1 Y1 X2 Y2` | press, move, release |
| `key KEYSTROKE` | e.g. `space`, `escape`, `cmd-k`, `cmd-right` |
| `type TEXT` | type into the focused text field |
| `wait MS` | sleep |
| `shot NAME` | screenshot to `<dir of RIFF_SHOT>/NAME.png` |
| `state` | log the playback state as JSON |

Coordinates are window points (screenshot pixels / 2). Script runs play muted.

Set `RIFF_BACKEND=librespot` to keep a test run from starting Soloist (only one
Soloist can run per data directory).

## Driving the real app: control socket

The running app listens on `~/Library/Application Support/riff/control.sock`
(mode 0600):

```bash
echo state | nc -U ~/Library/Application\ Support/riff/control.sock
echo 'play lib:1' | nc -U ~/Library/Application\ Support/riff/control.sock
```

Commands: `state`, `play <home|liked|lib:N|playlist:ID|album:ID|artist:ID>`,
`pause`, `resume`, `toggle`, `next`, `prev`, `seek <ms>`, `volume <0-1>`.

## Timing

`RUST_LOG=riff=info` prints `timing: <milestone> at <ms> ms` lines
(`crate::mark`). `RIFF_NO_SNAPSHOT=1` ignores the snapshot, page and image
caches for a cold-start measurement without deleting them.

## Rules for automated test runs

- Never run the binary without `RIFF_SHOT` from automation: a visible window
  lands on top of whatever the user is doing.
- Never edit or delete `~/Library/Application Support/riff/` (login and cache).
- Liking a song that is already liked and re-liking it moves it to the top of
  Liked Songs; test likes on songs that aren't liked.
