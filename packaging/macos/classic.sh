#!/usr/bin/env bash
# LightCraft Classic: assembles "LightCraft Classic.app" (ad-hoc signed, this Mac's architecture) and a
# drag-to-Applications DMG in dist/. Personal builds only; upstream's package.sh makes the releases.
# Usage: packaging/macos/classic.sh [--skip-build]
#   The generative Remove helper (lcc-generate) is built from stable-diffusion.cpp at a pinned commit: the first
#   build clones it with its submodules into target/sdcpp-src (network, git, CMake), unless SD_CPP_SRC=<checkout of
#   the pinned commit> names one to build from (read only; see packaging/macos/generate/README.md). When that build
#   fails the app is made without lcc-generate (generative Remove then uses LaMa or the built-in fill) and a warning
#   says so.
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
# Remove's fill models (LaMa on Core ML), started by the engine on first use (crates/engine/src/classic_remove_helper.rs)
swiftc -O "$HERE/remove/lcc-remove.swift" -o "$APP/Contents/MacOS/lcc-remove"
# Generative Remove's diffusion fill: stable-diffusion.cpp's CLI at the commit pinned in generate/build-sd.sh, built
# once into target/lcc-generate and reused (crates/engine/src/classic_remove_rorem.rs; generate/README.md). It is
# optional at run time, so a failed build leaves it out with a warning instead of stopping the DMG.
if bash "$HERE/generate/build-sd.sh" "$ROOT/target/lcc-generate"; then
    cp "$ROOT/target/lcc-generate/sd-cli" "$APP/Contents/MacOS/lcc-generate"
    mkdir -p "$APP/Contents/Resources/Licenses/stable-diffusion.cpp"
    cp "$ROOT/target/lcc-generate/licenses/"* "$APP/Contents/Resources/Licenses/stable-diffusion.cpp/"
else
    echo "classic.sh: warning: lcc-generate didn't build (see above), so this app has no RORem fill; set SD_CPP_SRC to a checkout of the pinned stable-diffusion.cpp to build it offline" >&2
fi
# the launch window (apps/lightcraft/src/classic_splash.rs)
swiftc -O "$HERE/splash/lcc-splash.swift" -o "$APP/Contents/MacOS/lcc-splash"
# the owner's own photograph when there is one (splash/featured), else the Unsplash set (splash/photos), one at random
mkdir -p "$APP/Contents/Resources/splash"
if ls "$HERE"/splash/featured/*.jpg >/dev/null 2>&1; then cp "$HERE"/splash/featured/*.jpg "$APP/Contents/Resources/splash/"
else cp "$HERE"/splash/photos/*.jpg "$APP/Contents/Resources/splash/"; fi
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
codesign --force --sign - "$APP/Contents/MacOS/lcc-remove"
[ ! -f "$APP/Contents/MacOS/lcc-generate" ] || codesign --force --sign - "$APP/Contents/MacOS/lcc-generate"
codesign --force --sign - "$APP/Contents/MacOS/lcc-splash"
codesign --force --sign - --entitlements "$HERE/entitlements.plist" "$APP"
codesign --verify --strict "$APP"
STAGE="$WORK/stage"; mkdir -p "$STAGE"; ditto "$APP" "$STAGE/$NAME.app"; ln -s /Applications "$STAGE/Applications"
# the window Finder opens: the gradient background with its glass card, the two icons centred on it (dmg/classic-dmg.py)
mkdir -p "$STAGE/.background"; cp "$HERE/dmg/classic-background.tiff" "$STAGE/.background/background.tiff"
cp "$HERE/dmg/classic-layout.DS_Store" "$STAGE/.DS_Store"
# Finder's view is written into the mounted image, so its background is found wherever the image mounts
# (dmg/classic-layout.py). It needs Python's ds_store and mac_alias: without them newer Finders open the window
# plain, so the build stops rather than make a disk image without its themed window.
die() { echo "classic.sh: error: $*" >&2; exit 1; }
PY="$WORK/dmg-venv/bin/python"
if ! "$PY" -c 'import ds_store, mac_alias' 2>/dev/null; then
  python3 -m venv "$WORK/dmg-venv" >/dev/null 2>&1 && "$PY" -m pip -q install ds_store==1.3.3 mac_alias==2.2.3 >/dev/null 2>&1 \
    || die "couldn't install ds_store and mac_alias (network?), so the disk image's window would open without its background"
fi
RW="$WORK/rw.dmg"; rm -f "$DMG" "$RW"
# a blank HFS+ image the staged files are copied into. `hdiutil create -srcfolder` and `hdiutil attach` stopped
# mounting new images on macOS 27 (they wait two minutes and report "no mountable file systems"), while blank
# creation, `diskutil image attach` and `hdiutil convert` still work, so the image is attached with diskutil.
MB=$(( $(du -sm "$STAGE" | cut -f1) * 13 / 10 + 40 ))
hdiutil create -size "${MB}m" -volname "$NAME" -fs HFS+ -type UDIF "$RW" >/dev/null 2>&1 || die "hdiutil create failed"
attach() { diskutil image attach --nobrowse "$@" 2>/dev/null; }
OUT="$(attach "$RW" || true)"
DEV="$(printf '%s\n' "$OUT" | awk 'NR==1{print $1}')"; MOUNT="$(printf '%s\n' "$OUT" | grep -o '/Volumes/.*' | tail -1 || true)"
[ -n "$MOUNT" ] || die "couldn't mount the disk image to write its window"
eject() { diskutil eject "$1" >/dev/null 2>&1 || { diskutil unmountDisk force "$1" >/dev/null 2>&1; diskutil eject "$1" >/dev/null 2>&1; } || true; }
ditto "$STAGE/" "$MOUNT/" || { eject "$DEV"; die "couldn't copy the app into the disk image"; }
"$PY" "$HERE/dmg/classic-layout.py" "$MOUNT" || { eject "$DEV"; die "classic-layout.py failed"; }
eject "$DEV"
hdiutil convert "$RW" -format UDZO -o "$DMG" >/dev/null 2>&1 || die "hdiutil convert failed"; rm -f "$RW"
# check the finished image: the app is in it, the background is the theme's, and Finder's view points at it
OUT="$(attach --readOnly "$DMG" || true)"
CDEV="$(printf '%s\n' "$OUT" | awk 'NR==1{print $1}')"; CHECK="$(printf '%s\n' "$OUT" | grep -o '/Volumes/.*' | tail -1 || true)"
[ -n "$CHECK" ] || die "couldn't mount the finished disk image to check it"
ok=1
[ -x "$CHECK/$NAME.app/Contents/MacOS/$NAME" ] || { echo "classic.sh: the app is missing from the image" >&2; ok=0; }
[ -L "$CHECK/Applications" ] || { echo "classic.sh: the Applications link is missing" >&2; ok=0; }
cmp -s "$CHECK/.background/background.tiff" "$HERE/dmg/classic-background.tiff" || { echo "classic.sh: the background image is missing or differs" >&2; ok=0; }
for key in backgroundImageAlias bwsp icvp; do
  grep -q "$key" "$CHECK/.DS_Store" 2>/dev/null || { echo "classic.sh: Finder's view lacks $key" >&2; ok=0; }
done
eject "$CDEV"
[ "$ok" = 1 ] || { rm -f "$DMG"; die "the disk image isn't complete or its window isn't themed; no DMG made"; }
echo "$DMG"
