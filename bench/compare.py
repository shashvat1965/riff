#!/usr/bin/env python3
"""Riff vs the Spotify desktop app, measured on this Mac.

Start both apps and leave them in the same state (both idle, or both playing),
then run:

    python3 bench/compare.py [--secs 60]

For each app it sums every process the app runs and reports:

- memory: physical footprint, the number Activity Monitor shows as "Memory"
  (read with /usr/bin/footprint)
- CPU: average % of one core over the sampling window (CPU time used / wall time)
- processes: how many processes the app runs
- size on disk of the .app bundle

Only reads process stats. Nothing is launched, stopped or played.
"""

import argparse
import os
import re
import subprocess
import sys
import time

APPS = {
    # Riff's UI process plus the Soloist audio engine it starts.
    "Riff": [r"/Riff\.app/Contents/MacOS/riff$", r"Application Support/riff/soloist"],
    # The Spotify app and all its Chromium helpers.
    "Spotify": [r"/Spotify\.app/Contents/"],
}
BUNDLES = {"Riff": "/Applications/Riff.app", "Spotify": "/Applications/Spotify.app"}


def processes():
    out = subprocess.run(["ps", "-axo", "pid=,command="], capture_output=True, text=True).stdout
    for line in out.splitlines():
        pid, _, cmd = line.strip().partition(" ")
        yield int(pid), cmd.strip()


def pids_for(patterns):
    me = os.getpid()
    return sorted(
        pid for pid, cmd in processes()
        if pid != me and any(re.search(p, cmd.split(" --")[0]) for p in patterns)
    )


UNITS = {"B": 1 / 2**20, "KB": 1 / 1024, "MB": 1, "GB": 1024}


def footprint_mb(pid):
    out = subprocess.run(["footprint", "-p", str(pid)], capture_output=True, text=True).stdout
    m = re.search(r"Footprint: ([\d.]+) (B|KB|MB|GB)", out)
    return float(m.group(1)) * UNITS[m.group(2)] if m else 0.0


def cpu_seconds(pids):
    if not pids:
        return 0.0
    out = subprocess.run(
        ["ps", "-o", "cputime=", "-p", ",".join(map(str, pids))], capture_output=True, text=True
    ).stdout
    total = 0.0
    for t in out.split():
        parts = [float(x) for x in t.replace("-", ":").split(":")]
        secs = 0.0
        for x in parts:
            secs = secs * 60 + x
        total += secs
    return total


def bundle_mb(path):
    if not os.path.isdir(path):
        return None
    out = subprocess.run(["du", "-sk", path], capture_output=True, text=True).stdout
    return int(out.split()[0]) / 1024


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--secs", type=float, default=60, help="CPU sampling window (default 60)")
    args = ap.parse_args()

    pids = {name: pids_for(pats) for name, pats in APPS.items()}
    for name, p in pids.items():
        if not p:
            sys.exit(f"{name} isn't running: start it and run again")

    print(f"Sampling CPU for {args.secs:.0f} s...", file=sys.stderr)
    before = {n: cpu_seconds(p) for n, p in pids.items()}
    t0 = time.monotonic()
    time.sleep(args.secs)
    wall = time.monotonic() - t0
    after = {n: cpu_seconds(pids_for(APPS[n])) for n in pids}

    rows = []
    for name in APPS:
        live = pids_for(APPS[name])
        mem = sum(footprint_mb(p) for p in live)
        cpu = max(0.0, after[name] - before[name]) / wall * 100
        rows.append((name, mem, cpu, len(live), bundle_mb(BUNDLES[name])))

    print("| | Memory | CPU (avg, % of a core) | Processes | App size |")
    print("|---|---|---|---|---|")
    for name, mem, cpu, n, size in rows:
        size_s = f"{size:,.0f} MB" if size is not None else "?"
        print(f"| {name} | {mem:,.0f} MB | {cpu:.1f}% | {n} | {size_s} |")


if __name__ == "__main__":
    main()
