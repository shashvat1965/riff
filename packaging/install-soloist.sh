#!/usr/bin/env bash
# Install Spotify Soloist (Spotify's official headless player) for Riff, and
# pair it with your account. Run once; re-run every ~90 days when the Soloist
# build expires.
#
#   packaging/install-soloist.sh            # prompts for your Soloist API key
#   SOLOIST_API_KEY=spak_... packaging/install-soloist.sh
#
# Soloist is downloaded from Spotify's own CDN onto your machine; Riff does not
# redistribute it. Get an API key at https://developer.spotify.com/dashboard
# ("Spotify Soloist API Key"; needs a Premium account).
set -euo pipefail

URL="https://soloist-builds.spotifycdn.com/soloist_release_osx_arm64.tar.gz"
SPOTIFY_TEAM_ID="2FNC3A47ZF"
DIR="$HOME/Library/Application Support/riff/soloist"

if [[ "$(uname -s)" != "Darwin" || "$(uname -m)" != "arm64" ]]; then
  echo "Soloist ships for Apple Silicon Macs only." >&2
  exit 1
fi

key="${SOLOIST_API_KEY:-}"
if [[ -z "$key" && -f "$DIR/api_key" ]]; then
  key="$(cat "$DIR/api_key")"
  echo "Using the saved Soloist API key."
fi
if [[ -z "$key" ]]; then
  read -r -s -p "Soloist API key (from developer.spotify.com/dashboard): " key
  echo
fi
[[ "$key" == spak_* ]] || { echo "That doesn't look like a Soloist key (spak_...)." >&2; exit 1; }

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
echo "Downloading Soloist from Spotify..."
curl -fsSL -o "$tmp/soloist.tar.gz" "$URL"
mkdir "$tmp/x"
tar -xzf "$tmp/soloist.tar.gz" -C "$tmp/x"
bin="$tmp/x/soloist"
[[ -f "$bin" ]] || { echo "The download didn't contain a soloist binary." >&2; exit 1; }

# Only install a binary that Spotify signed and Apple notarized.
team="$(codesign -dv "$bin" 2>&1 | sed -n 's/^TeamIdentifier=//p')"
if [[ "$team" != "$SPOTIFY_TEAM_ID" ]] || ! codesign --verify --strict "$bin" 2>/dev/null; then
  echo "Signature check failed (team '$team'); not installing." >&2
  exit 1
fi

# Stop a running Soloist (it locks its data directory) before replacing it.
pkill -f "$DIR/soloist" 2>/dev/null || true
mkdir -p "$DIR/data"
install -m 755 "$bin" "$DIR/soloist"
umask 077
printf '%s' "$key" > "$DIR/api_key"
chmod 600 "$DIR/api_key"
echo "Installed: $("$DIR/soloist" --version)"

if [[ -n "$(ls -A "$DIR/data/settings" 2>/dev/null)" && "${1:-}" != "--pair" ]]; then
  echo "Already paired. (Run with --pair to pair again.) Done."
  exit 0
fi

cat <<'EOF'

Pairing (one time): open the Spotify app on your phone or another device on the
same Wi-Fi, tap the devices icon, and pick "Riff". This window continues once
it's connected.
EOF
"$DIR/soloist" --device-name "Riff" --api-key "$key" --data-dir "$DIR/data" --pair
echo "Paired. Start Riff and press play."
