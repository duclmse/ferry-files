#!/bin/bash
# Puts an LGPL build of ffmpeg 9.1 in libs/ffmpeg, for the preview to play videos and sounds
# (crates/ferry-core/src/preview/ffmpeg.rs and ffmpeg/libav.rs). scripts/build-ferry.sh puts it
# in the app's bundle; a debug build run from the source tree finds it there too.
#
# Linux and Windows: BtbN/FFmpeg-Builds' release, shared libraries with the ffmpeg and ffprobe
# programs. Without it, the app uses an ffmpeg on the PATH, if there is one.
#
# macOS: there's no such build, so ffmpeg's libraries are built here from ffmpeg's source (a few
# minutes; needs Xcode's command line tools), into libs/ffmpeg/lib, without the programs: the app
# decodes with the libraries alone. With meson and ninja (brew install meson ninja), dav1d is built
# into them too, for AV1 video; without, AV1 doesn't play.
#
# LGPL, not GPL: the builds have no x264 or x265. Their licences go in the bundle too.
set -euo pipefail
# scripts/build-ferry.ps1 fetches the same on Windows: change it too.
series="${FFMPEG_SERIES:-9.1}"
root="$(cd "$(dirname "$0")/.." && pwd)"
out="$root/libs/ffmpeg"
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
  if compgen -G "$out/lib/libavformat.*.dylib" > /dev/null && [ "$(cat "$out/VERSION.txt" 2>/dev/null)" = "$stamp" ]; then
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
      "${extra[@]}" > "$tmp/build.log" 2>&1 &&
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
  MINGW* | MSYS* | CYGWIN*)
    case "${PROCESSOR_ARCHITECTURE:-AMD64}" in
      ARM64) arch=winarm64 ;;
      *) arch=win64 ;;
    esac
    asset="ffmpeg-n$series-latest-$arch-lgpl-shared-$series.zip"
    ;;
  Darwin)
    build_macos
    exit 0
    ;;
  *) echo "No prebuilt ffmpeg for $(uname -s)." >&2; exit 1 ;;
esac
if [ -x "$out/bin/ffprobe" ] || [ -f "$out/bin/ffprobe.exe" ]; then
  if [ "$(cat "$out/VERSION.txt" 2>/dev/null)" = "$asset" ]; then
    echo "ffmpeg $series already in $out."
    exit 0
  fi
fi
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
curl -fsSL --retry 3 -o "$tmp/$asset" "$base/$asset"
mkdir "$tmp/x"
case "$asset" in
  *.zip) unzip -q "$tmp/$asset" -d "$tmp/x" ;;
  *) tar -xJf "$tmp/$asset" -C "$tmp/x" ;;
esac
top="$(find "$tmp/x" -mindepth 1 -maxdepth 1 -type d | head -1)"
rm -rf "$out"
mkdir -p "$out/bin"
# ffmpeg and ffprobe with the libraries they use; not ffplay, the docs or the headers.
for f in "$top"/bin/*; do
  case "$(basename "$f")" in
    ffplay | ffplay.exe) ;;
    *) cp "$f" "$out/bin/" ;;
  esac
done
# Linux: the shared libraries are in lib, which the programs find beside bin. (On Windows, lib
# holds only what linking needs, and the DLLs are in bin.)
if compgen -G "$top/lib/*.so*" > /dev/null; then
  mkdir -p "$out/lib"
  cp -P "$top"/lib/*.so* "$out/lib/"
fi
cp "$top/LICENSE.txt" "$out/FFmpeg-LICENSE.txt"
echo "$asset" > "$out/VERSION.txt"
echo "ffmpeg $series ready in $out."
