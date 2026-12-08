#!/usr/bin/env bash
# Riff startup timings: launches the release build headless N times (window
# parked off-screen, never focused, no audio) and reports the median time to
# each launch milestone Riff logs ("timing: <label> at <ms> ms").
#
#   bash bench/startup.sh [runs=5]
#
# Runs use the librespot backend so they don't start a second Soloist, and
# never write state or snapshot files. Each run logs in to Spotify, so keep
# the run count small (Spotify rate-limits bursts of logins).
set -euo pipefail
cd "$(dirname "$0")/.."
RUNS=${1:-5}
OUT=$(mktemp -d)
trap 'rm -rf "${OUT:?}"' EXIT

cargo build --release --quiet
for i in $(seq 1 "$RUNS"); do
  RIFF_SHOT="$OUT/run$i.png" RIFF_ROUTE=home RIFF_SHOT_DELAY=3000 \
    RIFF_BACKEND=librespot RUST_LOG=riff=info \
    ./target/release/riff >"$OUT/run$i.log" 2>&1 || true
  sleep 2
done

python3 - "$OUT" "$RUNS" <<'EOF'
import re, statistics, sys, pathlib
out, runs = pathlib.Path(sys.argv[1]), int(sys.argv[2])
labels = [
    ("first render", "First frame drawn"),
    ("window opened", "Window on screen"),
    ("snapshot loaded", "Library and home shown (from the local cache)"),
    ("first image from disk cache", "First cover art shown"),
    ("network refresh done", "Library and home refreshed from Spotify"),
]
seen = {k: [] for k, _ in labels}
for log in sorted(out.glob("run*.log")):
    for line in log.read_text(errors="ignore").splitlines():
        m = re.search(r"timing: (.+?) at (\d+) ms", line)
        if m and m.group(1) in seen:
            seen[m.group(1)].append(int(m.group(2)))
print(f"| Milestone (median of {runs} runs) | Time after launch |")
print("|---|---|")
for key, name in labels:
    v = seen[key]
    if v:
        print(f"| {name} | {statistics.median(v):,.0f} ms |")
EOF
