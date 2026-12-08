<div align="center">
  <img src="packaging/icon-1024.png" width="128" height="128" alt="Riff icon" />
  <h1>Riff</h1>
  <p><strong>A fast, native Spotify client for macOS, built with <a href="https://www.gpui.rs">GPUI</a>.</strong></p>
  <p>The Spotify desktop layout you know, at a quarter of the memory.</p>
</div>

![Riff playing an album](docs/screenshots/album.png)

## Why

The official Spotify desktop app is a web app in a Chromium shell. Riff is a
Rust app drawn on the GPU with [GPUI](https://www.gpui.rs) (the UI framework
behind the Zed editor), and plays audio through Spotify's own official headless
player.

Measured on the same Mac while playing music (Activity Monitor's *Memory*,
all processes of each app):

| | Memory | Processes |
|---|---|---|
| Spotify desktop app | ~1,290 MB | 7 |
| **Riff** (UI + Soloist audio) | **~300 MB** | 3 |

Library and home render from a local cache in about 0.12 s after launch;
opening Liked Songs with 3,000+ tracks takes about 0.2 s. Idle, Riff uses
157 MB against Spotify's 1,092 MB, and the app is 34 MB against 428 MB. See
[Benchmarks](docs/BENCHMARKS.md) for the full numbers and the scripts to
measure them yourself.

## Features

- Spotify's desktop layout: library sidebar, home, playlist / album / artist
  pages, search, player bar, Now Playing and Queue panels
- Real playback through **Spotify Soloist**, Spotify's official headless
  client (see [How it works](#how-it-works))
- Your library: playlists, saved albums, followed artists, Liked Songs, with
  filters, in-library search, sorting and a collapsible cover rail
- Search with Top result, Songs, Artists, Albums and Playlists, plus Browse all
- Queue: add to queue, Next in queue, Next from: <context>
- Right-click menus on tracks; like / unlike; go to artist or album; copy links
- Shuffle, repeat (context / one), seek, volume, media keys and the macOS Now
  Playing widget
- Spotify Connect: Riff is a device your phone can send music to, and the
  device picker hands playback to your other devices
- Follow artists, create playlists, and the "…", "+" and account menus
- Remembers your queue, position, volume and panels between launches
- Keyboard shortcuts (below)

| | |
|---|---|
| ![Artist page](docs/screenshots/artist.png) | ![Search](docs/screenshots/search.png) |
| ![Queue](docs/screenshots/queue.png) | ![Track menu](docs/screenshots/menu.png) |

## Requirements

- An **Apple Silicon** Mac on **macOS 13** or newer (Soloist ships for Apple
  Silicon only)
- **Spotify Premium**
- A free **Soloist API key** from the
  [Spotify for Developers dashboard](https://developer.spotify.com/dashboard)
  ("Spotify Soloist API Key")

## Install

1. Download `Riff.zip` from the [latest release](https://github.com/shashvat1965/riff/releases/latest),
   unzip it and move `Riff.app` to `/Applications`.

   Riff isn't notarized, so the first launch is blocked by Gatekeeper. Either
   right-click the app and choose **Open**, or run:

   ```bash
   xattr -dr com.apple.quarantine /Applications/Riff.app
   ```

2. Open Riff. The first launch opens a Spotify consent page in your browser
   (library access); approve it and you're in.

3. Set up playback (once) in **Settings**. Riff opens it by itself when Soloist
   isn't set up; you can also reach it any time from the avatar menu (top
   right) > **Settings**.

   - Paste your **Soloist API key** (it starts with `spak_`; get one from the
     [dashboard](https://developer.spotify.com/dashboard)) and click
     **Set up playback**.
   - Riff downloads Soloist from Spotify's CDN, checks it is signed by Spotify
     (it refuses anything else) and installs it.
   - Then it pairs: open the Spotify app on your phone (same Wi-Fi), tap the
     devices icon and pick **Riff**. You never need the phone again after that.
     Playback starts working as soon as pairing finishes.

   Prefer the terminal? `packaging/install-soloist.sh` does the same steps:

   ```bash
   curl -fsSLO https://raw.githubusercontent.com/shashvat1965/riff/main/packaging/install-soloist.sh
   bash install-soloist.sh
   ```

   (Then restart Riff.)

Soloist builds expire 90 days after Spotify builds them. When playback stops
working, open **Settings** and click **Set up playback** again to fetch a fresh
build (or run `install-soloist.sh` again).

### Recommended: use your own client ID

Out of the box, Riff's library login uses a public client ID shared with other
open-source Spotify clients, so it shares their rate limit and busy moments get
slow. Give Riff its own quota in a minute:

1. In the [Spotify for Developers dashboard](https://developer.spotify.com/dashboard),
   create an app with the redirect URI `http://127.0.0.1:8989/login` and the
   *Web API* enabled.
2. Copy its **Client ID** into **Settings** > **Spotify client ID** and click
   **Save** (the window has a **Copy** button for the redirect URI). Leave it
   empty to use the shared ID.
3. Click **Restart** when Settings asks, and approve the login page once.

(Settings writes the ID to `~/Library/Application Support/riff/client_id`; you
can also create that file yourself, or set `RIFF_CLIENT_ID`.)

## How it works

```
┌───────────── Riff (Rust, GPUI) ──────────────┐
│ UI ─ library, search, queue, player state    │
│  │                                           │
│  ├── Spotify Web API (HTTPS) ── library, search, artwork, likes
│  │                                           │
│  └── Soloist control (local WebSocket) ──┐   │
└──────────────────────────────────────────│───┘
                                           ▼
                     Spotify Soloist (official headless client)
                     decrypts and plays audio via Core Audio
```

- **UI**: GPUI renders everything on the GPU. Pages render from a disk cache
  first and refresh in the background; covers are cached on disk.
- **Library and search**: the Spotify Web API, logged in with OAuth PKCE in
  your browser.
- **Audio**: Riff starts Soloist in the background, talks to it over its local
  WebSocket API, and stops it when Riff quits.

### Why not librespot?

Earlier versions played audio with [librespot](https://github.com/librespot-org/librespot),
like most third-party Spotify clients. In 2025-26 Spotify started refusing
librespot's audio-key requests on many accounts
([librespot#1649](https://github.com/librespot-org/librespot/issues/1649)):
every track fails with `audio key error 0 1`, and there is no client-side fix.
Soloist is Spotify's officially supported way to play audio from your own
software, so Riff uses it. librespot remains as a fallback
(`RIFF_BACKEND=librespot`) for accounts it still works on.

## Keyboard shortcuts

| Action | Keys |
|---|---|
| Play / pause | `Space` |
| Next / previous | `⌘→` / `⌘←` |
| Volume up / down | `⌘↑` / `⌘↓` |
| Shuffle / repeat | `⌘S` / `⌘R` |
| Search | `⌘K` or `⌘L` |
| Back / forward | `⌘[` / `⌘]` |

## Build from source

```bash
git clone https://github.com/shashvat1965/riff
cd riff
cargo run                         # debug build
./packaging/bundle.sh --install   # release Riff.app into /Applications
```

Rust 1.85+ is required. GPUI compiles its Metal shaders at runtime, so full
Xcode isn't needed.

Testing (headless screenshots, scripted clicks, a control socket for the running
app) is described in [docs/TESTING.md](docs/TESTING.md).

## Known limitations

- Riff isn't notarized; see the Gatekeeper note above.
- Without your own client ID, the shared one can get rate-limited (requests
  pause and retry automatically). See [above](#recommended-use-your-own-client-id).
- Soloist has to be re-installed about every 90 days (Settings > **Set up playback**, or `install-soloist.sh`).
- Podcasts and audiobooks aren't supported yet.

## Disclaimer

Riff is an independent project. It is not affiliated with, endorsed by or
sponsored by Spotify AB. "Spotify" is a trademark of Spotify AB. Riff uses the
Spotify Web API and Spotify Soloist; using them is subject to
[Spotify's terms](https://www.spotify.com/legal/end-user-agreement/). Riff does
not redistribute Soloist; the install script downloads it from Spotify.

## License

[MIT](LICENSE)
