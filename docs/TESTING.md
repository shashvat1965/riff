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
| `type TEXT` | type into the focused text field (search, library filter, or a Settings field) |
| `wait MS` | sleep |
| `shot NAME` | screenshot to `<dir of RIFF_SHOT>/NAME.png` |
| `state` | log the playback state as JSON |

Coordinates are window points (screenshot pixels / 2). Script runs play muted.

Set `RIFF_BACKEND=librespot` to keep a test run from starting Soloist (only one
Soloist can run per data directory). It also stops the Settings window from
opening by itself on launch.

## Settings window

Avatar menu > Settings (about `click 1364 31`, then `click 1260 204`). It also
opens on launch whenever Soloist isn't set up (not installed, or not paired)
and `RIFF_BACKEND` isn't `librespot`; Escape or the x closes it.

Test it against a *copy* of the data dir, never the real one:

```bash
RIFF_DATA_DIR=/tmp/riff-test/data RIFF_SHOT=/tmp/riff-test/x.png \
  RIFF_SCRIPT=steps.txt ./riff
```

`RIFF_DATA_DIR` moves everything: login, `client_id`, and the whole
`soloist/` folder (binary, `api_key`, session). Copy only what the test needs
(tokens and `client_id`; for Soloist states a `soloist/` folder). Strip the
`refresh_token` from copied token files so a test can never rotate the real
one, and don't copy `soloist/data` (it holds a live session).

- Without `RIFF_DATA_DIR`, a `RIFF_SHOT` run refuses to save a client ID or
  key, install Soloist, or log out.
- `RIFF_SOLOIST_URL=<url>` (only with `RIFF_SHOT`) replaces Spotify's download
  URL. Serve a fake archive from localhost to watch the signature check
  refuse it (an archive holding an unsigned `soloist`), or a slow file to see
  the download progress.
- **Restart** is suppressed in shot runs (it only logs), so the script goes on.
- "Set up playback" really downloads and installs Soloist into the data dir.
  Pairing needs a phone: the test stops at "Open Spotify on your phone…"
  (Cancel or quitting kills the pairing process). To test the paired path,
  create `soloist/data/settings/<any file>` first; an unpaired Soloist leaves
  other files in `soloist/data` (`.device_id`, `cache`, ...), which don't count.
- A login that needs the browser never opens one in a shot run; the login
  screen shows the link instead.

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
