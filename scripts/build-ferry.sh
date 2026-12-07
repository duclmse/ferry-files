#!/bin/bash
# Builds Ferry (crates/ferry-ui) and bundles it with what it runs with:
# - fsd, the search daemon, as ferry-fsd beside the program (where fsd_service.rs looks first).
#   It's built from the workspace's fs-server into libs/fsd, so it speaks the app's protocol
#   version, and built again only when it's missing or its crates have changed since.
#   FERRY_FSD=/path/to/fsd bundles that one instead.
# - PDFium (scripts/fetch-pdfium.sh), fetched when missing.
# - On macOS, libmtp and libusb from Homebrew (scripts/bundle-libmtp.sh), when installed.
# - An LGPL ffmpeg (scripts/fetch-ffmpeg.sh), when missing: fetched on Linux and Windows, its
#   libraries built from source on macOS (a few minutes, the first time), where they go in
#   Contents/Frameworks.
#
# The bundle goes in crates/ferry-ui/target/<profile>/bundle: Ferry.app on macOS, a Ferry
# folder elsewhere. On macOS, APPLE_SIGNING_IDENTITY signs it ("-" or unset: ad hoc).
#
# usage: scripts/build-ferry.sh [--debug] [--rebuild-fsd]
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
app_dir="$root/crates/ferry-ui"
libs="$root/libs"

profile=release
rebuild_fsd=0
for a in "$@"; do
  case "$a" in
    --debug) profile=debug ;;
    --rebuild-fsd) rebuild_fsd=1 ;;
    -h|--help) sed -n '2,15p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $a" >&2; exit 2 ;;
  esac
done

# A folder with something in it (a fetch that failed can leave an empty one).
has() { [ -n "$(ls -A "$1" 2>/dev/null)" ]; }

os="$(uname -s)"
ext=""
case "$os" in MINGW*|MSYS*|CYGWIN*) ext=".exe" ;; esac

# fsd: the given one, else the workspace's build when it's newer than every file it's built from.
fsd_stale() {
  local built="$1"
  [ -x "$built" ] || return 0
  [ -n "$(find "$root/crates/fs-server" "$root/crates/fs-common" "$root/crates/fs-protocol" \
    "$root/Cargo.lock" -newer "$built" -type f -print -quit)" ]
}
if [ -n "${FERRY_FSD:-}" ]; then
  fsd="$FERRY_FSD"
  [ -x "$fsd" ] || { echo "FERRY_FSD ($fsd) isn't a program." >&2; exit 1; }
  echo "fsd: using $fsd"
else
  fsd="$libs/fsd/bin/fsd$ext"
  if [ "$rebuild_fsd" = 1 ] || fsd_stale "$fsd"; then
    echo "fsd: building it into libs/fsd..."
    (cd "$root" && cargo install --locked --quiet --force --path crates/fs-server --bin fsd \
      --no-default-features --features ipc --root "$libs/fsd" --target-dir target/ferry-fsd)
  else
    echo "fsd: libs/fsd is up to date"
  fi
fi

has "$libs/pdfium" || bash "$root/scripts/fetch-pdfium.sh"
if [ "$os" = Darwin ]; then
  if [ ! -f "$libs/libmtp.9.dylib" ] && ! bash "$root/scripts/bundle-libmtp.sh"; then
    echo "Bundling without libmtp: phones need a Homebrew libmtp on this Mac." >&2
  fi
  if ! compgen -G "$libs/ffmpeg/lib/libavformat.*.dylib" > /dev/null &&
    ! bash "$root/scripts/fetch-ffmpeg.sh"; then
    echo "Bundling without ffmpeg: videos need an ffmpeg on this Mac." >&2
  fi
elif ! has "$libs/ffmpeg"; then
  bash "$root/scripts/fetch-ffmpeg.sh"
fi

echo "Ferry: building ($profile)..."
if [ "$profile" = release ]; then
  (cd "$app_dir" && cargo build --release)
else
  (cd "$app_dir" && cargo build)
fi
out="$app_dir/target/$profile"
bundle="$out/bundle"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$app_dir/Cargo.toml" | head -1)"

# UnRAR's licence, from the source the unrar crate compiled into the app (ferry-ext-archive): its
# licence asks that it go with the program.
unrar_license="$(cd "$app_dir" && cargo metadata --format-version 1 --locked 2>/dev/null |
  grep -o '"manifest_path":"[^"]*unrar_sys-[^"]*Cargo.toml"' | head -1 |
  sed 's|^"manifest_path":"||; s|Cargo.toml"$|vendor/unrar/license.txt|')"

copy_licenses() {
  local to="$1"
  mkdir -p "$to"
  cp "$libs/pdfium/"*LICENSE*.txt "$to/" 2>/dev/null || true
  cp "$libs/"*-COPYING.txt "$to/" 2>/dev/null || true
  if [ -f "$unrar_license" ]; then
    cp "$unrar_license" "$to/UnRAR-license.txt"
  else
    echo "UnRAR's license.txt wasn't found in the unrar_sys crate; the bundle goes without it." >&2
  fi
}

if [ "$os" = Darwin ]; then
  app="$bundle/Ferry.app"
  rm -rf "$app"
  mkdir -p "$app/Contents/MacOS" "$app/Contents/Frameworks" "$app/Contents/Resources"
  cp "$out/Ferry" "$app/Contents/MacOS/Ferry"
  cp "$fsd" "$app/Contents/MacOS/ferry-fsd"
  cp "$libs/pdfium/libpdfium.dylib" "$app/Contents/Frameworks/"
  for lib in libmtp.9.dylib libusb-1.0.0.dylib; do
    [ -f "$libs/$lib" ] && cp "$libs/$lib" "$app/Contents/Frameworks/"
  done
  # ffmpeg's libraries beside the others, so they're signed with them (libav.rs looks there).
  if compgen -G "$libs/ffmpeg/lib/*.dylib" > /dev/null; then
    cp "$libs/ffmpeg/lib/"*.dylib "$app/Contents/Frameworks/"
  fi
  copy_licenses "$app/Contents/Resources/licenses"
  cp "$libs/ffmpeg/"*-LICENSE.txt "$app/Contents/Resources/licenses/" 2>/dev/null || true

  # The icon, from the 512 px PNG (the Dock's is redrawn in the accent colour at launch).
  iconset="$(mktemp -d)/Ferry.iconset"
  mkdir -p "$iconset"
  for s in 16 32 128 256 512; do
    sips -z $s $s "$app_dir/assets/icon.png" --out "$iconset/icon_${s}x${s}.png" >/dev/null
    [ $s -le 256 ] && sips -z $((s * 2)) $((s * 2)) "$app_dir/assets/icon.png" \
      --out "$iconset/icon_${s}x${s}@2x.png" >/dev/null
  done
  iconutil -c icns "$iconset" -o "$app/Contents/Resources/Ferry.icns"
  rm -rf "$(dirname "$iconset")"

  cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Ferry</string>
  <key>CFBundleDisplayName</key><string>Ferry</string>
  <key>CFBundleExecutable</key><string>Ferry</string>
  <key>CFBundleIdentifier</key><string>dev.ferryfiles.desktop</string>
  <key>CFBundleIconFile</key><string>Ferry</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
EOF

  # Inside out: the libraries and ferry-fsd first, then the app around them. Signed ad hoc, the
  # app goes without the hardened runtime: its library validation would refuse the dylibs it
  # loads, which only a real identity signs as the same team.
  id="${APPLE_SIGNING_IDENTITY:--}"
  if [ "$id" = - ]; then
    sign=(codesign --force --sign -)
    fsd_sign=(codesign --force --options runtime --sign -)
  else
    sign=(codesign --force --options runtime --timestamp --sign "$id")
    fsd_sign=("${sign[@]}")
  fi
  for lib in "$app/Contents/Frameworks/"*.dylib; do "${sign[@]}" "$lib"; done
  "${fsd_sign[@]}" "$app/Contents/MacOS/ferry-fsd"
  "${sign[@]}" "$app"
  codesign --verify --strict "$app"
  echo "Ferry $version: $app"
else
  dir="$bundle/Ferry"
  rm -rf "$dir"
  mkdir -p "$dir"
  cp "$out/Ferry$ext" "$dir/"
  cp "$fsd" "$dir/ferry-fsd$ext"
  find "$libs/pdfium" -maxdepth 2 \( -name 'libpdfium.so' -o -name 'pdfium.dll' \) \
    -exec cp {} "$dir/" \;
  if has "$libs/ffmpeg"; then cp -R "$libs/ffmpeg" "$dir/ffmpeg"; fi
  copy_licenses "$dir/licenses"
  if [ -z "$ext" ]; then
    cp "$app_dir/assets/ferry-ui.desktop" "$app_dir/assets/icon.png" "$dir/"
  fi
  echo "Ferry $version: $dir"
fi
