#!/bin/bash
# Puts the libraries the app loads at runtime in libs/, on macOS and Linux:
#   scripts/fetch-libs.sh            both
#   scripts/fetch-libs.sh pdfium     PDFium alone (or ffmpeg alone)
# What's there already at the version wanted is left as it is. scripts/build-ferry.sh runs this
# for what's missing and puts it in the app's bundle; a debug build run from the source tree finds
# it in libs too. On Windows this is scripts/fetch-libs.ps1, which this runs from Git Bash.
#
# PDFium (libs/pdfium): bblanchon/pdfium-binaries' build, for the PDF preview to render pages
# with. Its version matches pdfium-render's `pdfium_8125` bindings. PDFium is BSD-3-Clause (with
# Apache and other third-party licenses): they go in the bundle too.
#
# ffmpeg (libs/ffmpeg): an LGPL build of ffmpeg 9.1, for the preview to play videos and sounds
# (crates/ferry-core/src/preview/ffmpeg.rs and ffmpeg/libav.rs).
# - Linux: BtbN/FFmpeg-Builds' release, shared libraries with the ffmpeg and ffprobe programs.
#   Without it, the app uses an ffmpeg on the PATH, if there is one.
# - macOS: there's no such build, so ffmpeg's libraries are built here from ffmpeg's source (a
#   few minutes; needs Xcode's command line tools), into libs/ffmpeg/lib, without the programs:
#   the app decodes with the libraries alone. With meson and ninja (brew install meson ninja),
#   dav1d is built into them too, for AV1 video; without, AV1 doesn't play.
# LGPL, not GPL: the builds have no x264 or x265. Their licences go in the bundle too.
#
# Versions and checksums are also in scripts/fetch-libs.ps1: change both.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
libs="$root/libs"

case "$(uname -s)" in
  MINGW* | MSYS* | CYGWIN*)
    exec powershell -NoProfile -ExecutionPolicy Bypass -File "$(cygpath -w "$root/scripts/fetch-libs.ps1")" "$@"
    ;;
esac

# Each runs in a subshell of its own, so its scratch folder's trap and its exits stay its own.
fetch_pdfium() (
  version="${PDFIUM_VERSION:-8125}"
  out="$libs/pdfium"
  case "$(uname -s)" in
    Darwin) asset=pdfium-mac-univ.tgz; lib=lib/libpdfium.dylib ;;
    Linux)
      case "$(uname -m)" in
        aarch64 | arm64) asset=pdfium-linux-arm64.tgz ;;
        *) asset=pdfium-linux-x64.tgz ;;
      esac
      lib=lib/libpdfium.so
      ;;
    *) echo "No prebuilt PDFium for $(uname -s)." >&2; return 1 ;;
  esac
  if [ -f "$out/$(basename "$lib")" ] && [ "$(cat "$out/VERSION.txt" 2>/dev/null)" = "$version $asset" ]; then
    echo "PDFium $version already in $out."
    return
  fi
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  curl -fsSL --retry 3 -o "$tmp/pdfium.tgz" "https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F$version/$asset"
  mkdir "$tmp/x"
  tar -xzf "$tmp/pdfium.tgz" -C "$tmp/x"
  rm -rf "$out"
  mkdir -p "$out"
  cp "$tmp/x/$lib" "$out/"
  cp "$tmp/x/LICENSE" "$out/PDFium-LICENSE.txt"
  # The third-party licenses PDFium is built with, in one file for the bundle.
  if [ -d "$tmp/x/licenses" ]; then
    for f in "$tmp/x/licenses"/*; do
      printf '==== %s ====\n\n' "$(basename "$f")"
      cat "$f"
      printf '\n\n'
    done > "$out/PDFium-third-party-LICENSES.txt"
  else
    : > "$out/PDFium-third-party-LICENSES.txt"
  fi
  if [ "$(uname -s)" = Darwin ]; then
    chmod u+w "$out/libpdfium.dylib"
    install_name_tool -id @rpath/libpdfium.dylib "$out/libpdfium.dylib"
    codesign --force --sign - "$out/libpdfium.dylib"
  fi
  echo "$version $asset" > "$out/VERSION.txt"
  echo "PDFium $version ready in $out."
)

fetch_ffmpeg() (
  series="${FFMPEG_SERIES:-9.1}"
  out="$libs/ffmpeg"
  # ffmpeg's libraries for macOS, built from source: shared, LGPL, without the programs, avdevice
  # or avfilter (the app uses neither), and with nothing found on the computer but its own
  # frameworks, so the libraries need nothing Homebrew has. Each names the others by
  # @loader_path, so they're found beside it wherever they're put.
  build_macos() {
    local version="${FFMPEG_VERSION:-9.1}"
    local sha=1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433
    local dav1d_version=1.5.5
    local dav1d_sha=ca96b1d0ba3f01f55de7231d775892b64994ba061aaeeaaa4f662a390b3abf9e
    local with_dav1d=0
    if command -v meson > /dev/null && command -v ninja > /dev/null; then with_dav1d=1; fi
    local stamp="ffmpeg-$version-macos-$(uname -m)"
    [ "$with_dav1d" = 1 ] && stamp="$stamp-dav1d-$dav1d_version"
    local have
    have="$(cat "$out/VERSION.txt" 2>/dev/null || true)"
    # Without meson a build with dav1d is kept: building again would only lose AV1.
    if compgen -G "$out/lib/libavformat.*.dylib" > /dev/null &&
      { [ "$have" = "$stamp" ] || [[ "$with_dav1d" = 0 && "$have" == "$stamp"-dav1d-* ]]; }; then
      echo "ffmpeg $version already in $out."
      return
    fi
    if [ "$version" != 9.1 ] && [ -z "${FFMPEG_SHA256:-}" ]; then
      echo "FFMPEG_VERSION=$version needs FFMPEG_SHA256, its source's checksum." >&2
      exit 1
    fi
    sha="${FFMPEG_SHA256:-$sha}"
    if [ "$(uname -m)" = x86_64 ] && ! command -v nasm > /dev/null; then
      echo "Building ffmpeg on an Intel Mac needs nasm: brew install nasm" >&2
      exit 1
    fi
    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT
    local prefix="$tmp/prefix" jobs
    jobs="$(sysctl -n hw.ncpu)"
    export MACOSX_DEPLOYMENT_TARGET=11.0
    fetch() { # url sha256 file
      curl -fsSL --retry 3 -o "$tmp/$3" "$1"
      echo "$2  $tmp/$3" | shasum -a 256 -c --quiet - || { echo "$3 isn't the file expected." >&2; exit 1; }
    }
    local extra=()
    if [ "$with_dav1d" = 1 ]; then
      echo "dav1d $dav1d_version: building..."
      fetch "https://downloads.videolan.org/pub/videolan/dav1d/$dav1d_version/dav1d-$dav1d_version.tar.xz" \
        "$dav1d_sha" dav1d.tar.xz
      tar -xJf "$tmp/dav1d.tar.xz" -C "$tmp"
      (cd "$tmp/dav1d-$dav1d_version" &&
        meson setup build --prefix="$prefix" --libdir=lib --buildtype=release \
          --default-library=static -Denable_tools=false -Denable_tests=false > "$tmp/dav1d.log" 2>&1 &&
        ninja -C build install >> "$tmp/dav1d.log" 2>&1) ||
      { tail -30 "$tmp/dav1d.log" >&2; exit 1; }
      export PKG_CONFIG_PATH="$prefix/lib/pkgconfig"
      extra+=(--enable-libdav1d --pkg-config-flags=--static)
    else
      echo "No meson and ninja: ffmpeg goes without dav1d, and AV1 video won't play (brew install meson ninja)."
    fi
    echo "ffmpeg $version: building its libraries (a few minutes)..."
    fetch "https://ffmpeg.org/releases/ffmpeg-$version.tar.xz" "$sha" ffmpeg.tar.xz
    tar -xJf "$tmp/ffmpeg.tar.xz" -C "$tmp"
    (cd "$tmp/ffmpeg-$version" &&
      ./configure --prefix="$prefix" --install-name-dir=@loader_path \
        --enable-shared --disable-static --disable-programs --disable-doc --disable-debug \
        --disable-avdevice --disable-avfilter \
        --disable-autodetect --enable-pthreads --enable-zlib --enable-bzlib --enable-iconv --extra-libs=-liconv \
        --enable-videotoolbox --enable-audiotoolbox \
        --extra-cflags=-mmacosx-version-min=11.0 --extra-ldflags=-mmacosx-version-min=11.0 \
        ${extra[@]+"${extra[@]}"} > "$tmp/build.log" 2>&1 &&
        make -j"$jobs" >> "$tmp/build.log" 2>&1 && make install >> "$tmp/build.log" 2>&1) ||
      { tail -30 "$tmp/build.log" >&2; exit 1; }
    rm -rf "$out"
    mkdir -p "$out/lib"
    # The names the libraries load each other by (and libav.rs loads them by), not the symlinks:
    # lib<name>.<major>.dylib, whichever ffmpeg was built (libav.rs takes 8's or 9's).
    local lib
    for lib in "$prefix"/lib/lib{avutil,swresample,swscale,avcodec,avformat}.*.dylib; do
      [[ "$(basename "$lib")" =~ ^lib[a-z]+\.[0-9]+\.dylib$ ]] && cp -L "$lib" "$out/lib/"
    done
    cp "$tmp/ffmpeg-$version/COPYING.LGPLv2.1" "$out/FFmpeg-LICENSE.txt"
    if [ "$with_dav1d" = 1 ]; then cp "$tmp/dav1d-$dav1d_version/COPYING" "$out/dav1d-LICENSE.txt"; fi
    echo "$stamp" > "$out/VERSION.txt"
    echo "ffmpeg $version ready in $out."
  }

  base="https://github.com/BtbN/FFmpeg-Builds/releases/download/latest"
  case "$(uname -s)" in
    Linux)
      case "$(uname -m)" in
        aarch64 | arm64) arch=linuxarm64 ;;
        *) arch=linux64 ;;
      esac
      asset="ffmpeg-n$series-latest-$arch-lgpl-shared-$series.tar.xz"
      ;;
    Darwin)
      build_macos
      return
      ;;
    *) echo "No prebuilt ffmpeg for $(uname -s)." >&2; return 1 ;;
  esac
  if [ -x "$out/bin/ffprobe" ]; then
    if [ "$(cat "$out/VERSION.txt" 2>/dev/null)" = "$asset" ]; then
      echo "ffmpeg $series already in $out."
      return
    fi
  fi
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  curl -fsSL --retry 3 -o "$tmp/$asset" "$base/$asset"
  mkdir "$tmp/x"
  tar -xJf "$tmp/$asset" -C "$tmp/x"
  top="$(find "$tmp/x" -mindepth 1 -maxdepth 1 -type d | head -1)"
  rm -rf "$out"
  mkdir -p "$out/bin"
  # ffmpeg and ffprobe, and the shared libraries in lib, which the programs find beside bin; not
  # ffplay, the docs or the headers.
  for f in "$top"/bin/*; do
    [ "$(basename "$f")" = ffplay ] || cp "$f" "$out/bin/"
  done
  mkdir -p "$out/lib"
  cp -P "$top"/lib/*.so* "$out/lib/"
  cp "$top/LICENSE.txt" "$out/FFmpeg-LICENSE.txt"
  echo "$asset" > "$out/VERSION.txt"
  echo "ffmpeg $series ready in $out."
)

wanted=("$@")
[ ${#wanted[@]} -gt 0 ] || wanted=(pdfium ffmpeg)
for w in "${wanted[@]}"; do
  case "$w" in
    pdfium) fetch_pdfium ;;
    ffmpeg) fetch_ffmpeg ;;
    *) echo "fetch-libs.sh: no library called $w (pdfium, ffmpeg)." >&2; exit 2 ;;
  esac
done
