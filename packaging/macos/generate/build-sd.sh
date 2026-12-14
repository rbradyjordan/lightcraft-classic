#!/usr/bin/env bash
# LightCraft Classic: builds stable-diffusion.cpp's command-line tool (sd-cli) at the pinned commit, for
# packaging/macos/classic.sh to ship as Contents/MacOS/lcc-generate. See README.md next to this file.
#
# Usage: packaging/macos/generate/build-sd.sh <output-dir>
#   Writes <output-dir>/sd-cli and <output-dir>/licenses/. Does nothing when <output-dir>/sd-cli already
#   reports the pinned commit and the licences are there.
# Environment:
#   SD_CPP_SRC    an existing checkout of the pinned commit, with submodules. Used read-only: never fetched,
#                 checked out or written to (the build goes to a separate folder). One caveat: upstream's CMake
#                 configure runs `git describe --dirty` there, which briefly takes git's index lock (and may
#                 refresh the index's stat cache); no tracked file changes.
#                 Default: a checkout cached in target/sdcpp-src (cloned on first use).
#   SD_CPP_BUILD  the CMake build folder. Default: target/sdcpp-build/<commit>.
#   SD_CPP_JOBS   parallel compile jobs (default 6: an unbounded -j runs out of memory next to other builds).
set -euo pipefail

PIN=999f489f3aca9cbe9f6ce93fa8cb9769a526c3be
UPSTREAM=https://github.com/leejet/stable-diffusion.cpp

HERE="$(cd "$(dirname "$0")" && pwd)"; ROOT="$(cd "$HERE/../../.." && pwd)"
die() { echo "build-sd.sh: error: $*" >&2; exit 1; }
# this script's own git calls must not refresh or rewrite the index of a checkout it only reads
export GIT_OPTIONAL_LOCKS=0

[ $# -eq 1 ] && [ -n "$1" ] || die "usage: $0 <output-dir>"
mkdir -p "$1" || die "cannot create the output folder $1"
OUT="$(cd "$1" && pwd)"

# The licence files that go next to the binary, all under licenses/ (classic.sh copies the folder whole).
LICENCES=(stable-diffusion.cpp-LICENSE.txt ggml-LICENSE.txt oniguruma-COPYING.txt utf8proc-LICENSE.md
  darts-clone-LICENSE.txt THIRD-PARTY-NOTICES.txt)

already_built() {
  [ -x "$OUT/sd-cli" ] || return 1
  "$OUT/sd-cli" --version 2>/dev/null | grep -q "commit ${PIN:0:7}" || return 1
  local f; for f in "${LICENCES[@]}"; do [ -s "$OUT/licenses/$f" ] || return 1; done
}
if already_built; then echo "$OUT/sd-cli (stable-diffusion.cpp ${PIN:0:7}, already built)"; exit 0; fi

command -v git >/dev/null || die "git is not installed"
command -v cmake >/dev/null || die "cmake is not installed (brew install cmake)"

# Refuses a checkout that is not exactly the pinned commit with the pinned ggml: the source a build uses must
# be the source the README and the licences describe.
check_checkout() { # <dir> <what>
  local dir="$1" what="$2" head ggml
  head="$(git -C "$dir" rev-parse HEAD 2>/dev/null)" || die "$what ($dir) is not a git checkout"
  [ "$head" = "$PIN" ] || die "$what ($dir) is at $head, not the pinned $PIN"
  git -C "$dir" diff --quiet HEAD -- 2>/dev/null || die "$what ($dir) has local changes to tracked files"
  ggml="$(git -C "$dir" submodule status -- ggml 2>/dev/null)" || die "$what ($dir): cannot read its submodules"
  case "$ggml" in
    " "*) ;;
    "-"*) die "$what ($dir) has no ggml submodule; run: git -C '$dir' submodule update --init --recursive" ;;
    *) die "$what ($dir) has ggml at a different commit than $PIN pins: $ggml" ;;
  esac
}

if [ -n "${SD_CPP_SRC:-}" ]; then
  [ -d "$SD_CPP_SRC" ] || die "SD_CPP_SRC=$SD_CPP_SRC is not a folder"
  SRC="$(cd "$SD_CPP_SRC" && pwd -P)"
  check_checkout "$SRC" "SD_CPP_SRC"
else
  # target/ may be a symlink to another tree's target/ (classic.sh run from a `git archive` copy). Paths are
  # resolved (pwd -P) so both trees name the same checkout and build folder and CMake's cache matches.
  mkdir -p "$ROOT/target"
  SRC="$(cd "$ROOT/target" && pwd -P)/sdcpp-src"
  if [ ! -e "$SRC" ]; then
    echo "==> fetching stable-diffusion.cpp ${PIN:0:7} into $SRC"
    TMP="$SRC.partial.$$"
    rm -rf "$TMP"
    trap 'rm -rf "$TMP"' EXIT
    git init -q "$TMP"
    git -C "$TMP" remote add origin "$UPSTREAM"
    git -C "$TMP" fetch -q --depth 1 origin "$PIN" || die "could not fetch $PIN from $UPSTREAM"
    git -C "$TMP" -c advice.detachedHead=false checkout -q --detach FETCH_HEAD
    # shallow first; a submodule commit a shallow fetch cannot reach falls back to its full history
    git -C "$TMP" submodule update -q --init --recursive --depth 1 \
      || git -C "$TMP" submodule update -q --init --recursive \
      || die "could not fetch the submodules of stable-diffusion.cpp"
    check_checkout "$TMP" "the new checkout"
    mv "$TMP" "$SRC"
    trap - EXIT
  fi
  check_checkout "$SRC" "the cached checkout (delete it to fetch again)"
fi

BUILD="${SD_CPP_BUILD:-$ROOT/target/sdcpp-build/$PIN}"
mkdir -p "$BUILD"; BUILD="$(cd "$BUILD" && pwd -P)"
case "$BUILD/" in "$SRC/"*) die "the build folder $BUILD is inside the source $SRC; set SD_CPP_BUILD elsewhere" ;; esac
# A build folder configured from another source folder makes CMake stop; the default one is ours to reset.
CACHE_SRC="$(sed -n 's/^CMAKE_HOME_DIRECTORY:INTERNAL=//p' "$BUILD/CMakeCache.txt" 2>/dev/null || true)"
if [ -n "$CACHE_SRC" ] && [ "$(cd "$CACHE_SRC" 2>/dev/null && pwd -P || echo "$CACHE_SRC")" != "$SRC" ]; then
  [ -z "${SD_CPP_BUILD:-}" ] || die "SD_CPP_BUILD=$BUILD was configured from $CACHE_SRC, not $SRC; use another folder"
  rm -rf "$BUILD"; mkdir -p "$BUILD"
fi

echo "==> building sd-cli (stable-diffusion.cpp ${PIN:0:7}) in $BUILD"
# Metal, with the shaders embedded in the binary; no OpenSSL (the app gives it local files only), no WebP/WebM.
(cd "$SRC" && cmake -B "$BUILD" -DCMAKE_BUILD_TYPE=Release -DSD_METAL=ON -DSD_OPENSSL=OFF -DSD_WEBP=OFF -DSD_WEBM=OFF -DGGML_METAL_EMBED_LIBRARY=ON) \
  || die "cmake could not configure the build"
cmake --build "$BUILD" -j "${SD_CPP_JOBS:-6}" --target sd-cli || die "the sd-cli build failed"
[ -x "$BUILD/bin/sd-cli" ] || die "the build finished without $BUILD/bin/sd-cli"
"$BUILD/bin/sd-cli" --version 2>/dev/null | grep -q "commit ${PIN:0:7}" \
  || die "$BUILD/bin/sd-cli does not report commit ${PIN:0:7}"

# Licences of what is compiled into sd-cli with the options above. Standalone files are copied; licences
# that live inside a source file are cut out of it and gathered in THIRD-PARTY-NOTICES.txt.
LIC="$OUT/licenses.partial"; rm -rf "$LIC"; mkdir -p "$LIC"
cp "$SRC/LICENSE" "$LIC/stable-diffusion.cpp-LICENSE.txt"
cp "$SRC/ggml/LICENSE" "$LIC/ggml-LICENSE.txt"
cp "$SRC/thirdparty/oniguruma/COPYING" "$LIC/oniguruma-COPYING.txt"
cp "$SRC/thirdparty/utf8proc/LICENSE.md" "$LIC/utf8proc-LICENSE.md"
cp "$SRC/thirdparty/LICENSE.darts_clone.txt" "$LIC/darts-clone-LICENSE.txt"
T="$SRC/thirdparty"
# the MIT permission notice, from stable-diffusion.cpp's own LICENSE (everything after its copyright line)
MIT_TEXT="$(sed -n '/^Permission is hereby granted/,$p' "$SRC/LICENSE")"
[ -n "$MIT_TEXT" ] || die "could not read the MIT text from $SRC/LICENSE"
cut_block() { # <file> <first-line pattern> <last-line pattern>: the first block from one to the other
  # the patterns go through the environment: awk -v would turn their "\*" into a bare "*"
  local text; text="$(CUT_A="$2" CUT_B="$3" awk 'f==0 && $0 ~ ENVIRON["CUT_A"] {f=1} f==1 {print; if ($0 ~ ENVIRON["CUT_B"]) exit}' "$1")"
  [ -n "$text" ] || die "could not find the licence text in $1"
  printf '%s\n' "$text"
}
{
  echo "Third-party code compiled into lcc-generate (stable-diffusion.cpp ${PIN}, ${UPSTREAM})"
  echo "beyond the components with their own licence file in this folder."
  echo
  echo "== JSON for Modern C++ (thirdparty/json.hpp)"
  grep -m1 'SPDX-FileCopyrightText' "$T/json.hpp" | sed 's|^// SPDX-FileCopyrightText: |Copyright (c) |'
  echo "MIT License"; echo; echo "$MIT_TEXT"; echo
  echo "== cpp-httplib (thirdparty/httplib.h)"
  grep -m1 'Copyright' "$T/httplib.h" | sed 's|^//  *||'
  echo "MIT License"; echo; echo "$MIT_TEXT"; echo
  echo "== miniz (thirdparty/miniz.h)"
  cut_block "$T/miniz.h" '^ \* Copyright 2013-2014 RAD Game Tools' '^ \*\*\*\*\*\*\*\*\*\*' ; echo
  echo "== zip (thirdparty/zip.c, zip.h)"
  cut_block "$T/zip.c" '^/\*' '\*/' ; echo
  echo "== stb_image, stb_image_write (thirdparty/stb_image.h, stb_image_write.h)"
  cut_block "$T/stb_image.h" 'This software is available under 2 licenses' '^\*/' ; echo
  echo "== stb_image_resize (thirdparty/stb_image_resize.h)"
  cut_block "$T/stb_image_resize.h" '^   LICENSE' 'and modify this file as you see fit'
} >"$LIC/THIRD-PARTY-NOTICES.txt"

# Swap in the binary and licences only when both are complete, so an interrupted run leaves no half output.
cp "$BUILD/bin/sd-cli" "$OUT/sd-cli.partial"
rm -rf "$OUT/licenses"; mv "$LIC" "$OUT/licenses"
mv -f "$OUT/sd-cli.partial" "$OUT/sd-cli"
already_built || die "the output in $OUT is incomplete"
echo "$OUT/sd-cli"
