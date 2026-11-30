#!/usr/bin/env bash
# Build Riff.app: release binary + icon + Info.plist, ad-hoc signed.
#   packaging/bundle.sh            -> dist/Riff.app
#   packaging/bundle.sh --install  -> also copies it to /Applications
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$(pwd)
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
BUILD=$(git rev-list --count HEAD 2>/dev/null || echo 1)

cargo build --release

APP="$ROOT/dist/Riff.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/riff "$APP/Contents/MacOS/riff"
sed -e "s/__VERSION__/$VERSION/" -e "s/__BUILD__/$BUILD/" packaging/Info.plist > "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"

# Icon: 1024 master -> iconset -> icns
ICONSET=$(mktemp -d)/Riff.iconset
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  sips -z $s $s packaging/icon-1024.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  d=$((s * 2))
  sips -z $d $d packaging/icon-1024.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/Riff.icns"

codesign --force --deep --sign - "$APP"
echo "built $APP ($VERSION, build $BUILD)"

if [[ "${1:-}" == "--install" ]]; then
  pkill -x riff 2>/dev/null || true
  rm -rf /Applications/Riff.app
  cp -R "$APP" /Applications/Riff.app
  # refresh Finder/Dock's icon cache for the new bundle
  /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f /Applications/Riff.app
  echo "installed /Applications/Riff.app"
fi
