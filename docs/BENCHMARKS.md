# Benchmarks

Riff next to the official Spotify desktop app, on the same Mac, with both apps
open at the same time.

**Machine:** MacBook Pro, Apple M4 Pro, 48 GB RAM, macOS 26.3.1
**Versions:** Riff 0.1.19 (release build), Spotify 1.3.12.2781
**Date:** 2026-12-08

## Resources while idle

Both apps open with music paused, sampled over 60 s
(`python3 bench/compare.py`):

| | Memory | CPU (avg, % of a core) | Processes | App size |
|---|---|---|---|---|
| Spotify desktop app | 1,092 MB | 0.5% | 7 | 428 MB |
| **Riff** (UI + Soloist audio) | **157 MB** | 0.6% | 3 | **34 MB** |

Riff uses about **one seventh of the memory** and its app is about
**one twelfth the size**. Idle CPU is the same for both, close to zero.

While playing music, the README's earlier measurement was about 1,290 MB for
Spotify against about 300 MB for Riff. The scripts never play audio, so to
compare while playing, start the same song in both apps and run
`compare.py` yourself.

- **Memory** is each process's physical footprint, the figure Activity Monitor
  shows as *Memory*, summed over every process the app runs. Spotify runs a
  Chromium shell with GPU, network, renderer and crash-reporter helpers; Riff
  runs its UI process plus Spotify's headless Soloist audio engine.
- **CPU** is the CPU time all of the app's processes used during the window,
  divided by wall time.

## Startup

Riff's release build launched headless five times, with the window off screen
and its caches warm from an earlier session (`bash bench/startup.sh 5`):

| Milestone (median of 5 runs) | Time after launch |
|---|---|
| First frame drawn | 97 ms |
| Window on screen | 104 ms |
| Library and home shown (from the local cache) | 122 ms |
| First cover art shown | 139 ms |
| Library and home refreshed from Spotify | 2,119 ms |

Riff draws last session's library and home from disk right away, then swaps
in fresh data from Spotify when the network calls return, about 2 s later.
The startup script doesn't measure Spotify: its launch has no comparable
milestones to log.

## Running them yourself

```bash
# Start Riff and Spotify, leave both in the same state, then:
python3 bench/compare.py --secs 60

# Riff startup (builds release first; each run logs in, so keep runs few):
bash bench/startup.sh 5
```

`compare.py` only reads process stats: it doesn't launch, stop or play
anything. `startup.sh` runs with `RIFF_BACKEND=librespot`, so it won't start a
second Soloist next to a Riff you already have open.
