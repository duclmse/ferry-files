#!/bin/bash
# Puts an LGPL build of ffmpeg (BtbN/FFmpeg-Builds, release 8.1, shared libraries) in
# libs/ffmpeg, for the preview to play videos and sounds
# (crates/ferry-core/src/preview/ffmpeg.rs). scripts/build-ferry.sh puts it in the app's bundle;
# a debug build run from the source tree finds it there too. Without it, the app uses an ffmpeg
# on the PATH, if there is one.
#
# LGPL, not GPL: the build has no x264 or x265, so video is converted with the computer's video
# hardware where ffmpeg can use it, else OpenH264 or VP9. Its license goes in the bundle too.
#
# There's no such build for macOS: there, install ffmpeg (brew install ffmpeg) and the app finds
# it on the PATH.
set -euo pipefail
# scripts/build-ferry.ps1 fetches the same on Windows: change it too.
series="${FFMPEG_SERIES:-8.1}"
root="$(cd "$(dirname "$0")/.." && pwd)"
out="$root/libs/ffmpeg"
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
    echo "No LGPL ffmpeg build for macOS: install ffmpeg (brew install ffmpeg) to play more kinds of file."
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
