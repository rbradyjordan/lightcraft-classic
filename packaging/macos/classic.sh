#!/usr/bin/env bash
# LightCraft Classic: assembles "LightCraft Classic.app" (ad-hoc signed, this Mac's architecture) and a
# drag-to-Applications DMG in dist/. Personal builds only; upstream's package.sh makes the releases.
# Usage: packaging/macos/classic.sh [--skip-build]
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"; ROOT="$(cd "$HERE/../.." && pwd)"; cd "$ROOT"
[ "${1:-}" = "--skip-build" ] || cargo build --release -p lightcraft -p lightcraft-cli --features lightcraft/rawnind-model
VERSION="$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')"; SHORT="${VERSION%%-*}"
NAME="LightCraft Classic"; WORK="$ROOT/target/classic-pkg"; APP="$WORK/$NAME.app"; DMG="$ROOT/dist/LightCraft-Classic-$VERSION.dmg"
rm -rf "$WORK"; mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$ROOT/dist"
cp target/release/lightcraft "$APP/Contents/MacOS/$NAME"
cp target/release/lightcraft-cli "$APP/Contents/MacOS/lightcraft-cli"
# Select Subject / People / parts: the macOS Vision helper, next to the binaries (crates/engine/src/classic_vision.rs)
swiftc -O "$HERE/vision/lcc-vision.swift" -o "$APP/Contents/MacOS/lcc-vision"
# the launch window (apps/lightcraft/src/classic_splash.rs)
swiftc -O "$HERE/splash/lcc-splash.swift" -o "$APP/Contents/MacOS/lcc-splash"
mkdir -p "$APP/Contents/Resources/splash"; cp "$HERE"/splash/photos/*.jpg "$APP/Contents/Resources/splash/"
cp assets/app-icon/lightcraft-classic.icns "$APP/Contents/Resources/LightCraft.icns"
sed -e "s/@VERSION@/$VERSION/g" -e "s/@SHORT_VERSION@/$SHORT/g" -e "s/@BUILD_SHA@/$(git rev-parse --short HEAD)/g" \
  "$HERE/Info.plist.in" >"$APP/Contents/Info.plist"
P="$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleName $NAME" -c "Set :CFBundleDisplayName $NAME" -c "Set :CFBundleExecutable $NAME" \
  -c "Set :CFBundleIdentifier com.CalendTree.LightCraftClassicDesktop" "$P"
plutil -lint "$P"; printf 'APPL????' >"$APP/Contents/PkgInfo"
xattr -cr "$APP"
codesign --force --sign - --entitlements "$HERE/entitlements.plist" "$APP/Contents/MacOS/lightcraft-cli"
codesign --force --sign - "$APP/Contents/MacOS/lcc-vision"
codesign --force --sign - "$APP/Contents/MacOS/lcc-splash"
codesign --force --sign - --entitlements "$HERE/entitlements.plist" "$APP"
codesign --verify --strict "$APP"
STAGE="$WORK/stage"; mkdir -p "$STAGE"; ditto "$APP" "$STAGE/$NAME.app"; ln -s /Applications "$STAGE/Applications"
# the window Finder opens: the gradient background with its glass card, the two icons centred on it (dmg/classic-dmg.py)
mkdir -p "$STAGE/.background"; cp "$HERE/dmg/classic-background.tiff" "$STAGE/.background/background.tiff"
cp "$HERE/dmg/classic-layout.DS_Store" "$STAGE/.DS_Store"
rm -f "$DMG"; hdiutil create -srcfolder "$STAGE" -volname "$NAME" -fs HFS+ -format UDZO "$DMG" >/dev/null
echo "$DMG"
