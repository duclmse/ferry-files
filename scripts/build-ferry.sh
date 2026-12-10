#!/bin/bash
# Builds Ferry (crates/ferry-ui) and bundles it with what it runs with:
# - fsd, the search daemon, as ferry-fsd beside the program (where fsd_service.rs looks first).
#   It's built from the workspace's fs-daemon into libs/fsd, so it speaks the app's protocol
#   version, and built again only when it's missing or its crates have changed since.
#   FERRY_FSD=/path/to/fsd bundles that one instead. The build has fs-daemon's ipc feature
#   (the local socket Ferry asks on) and http (fsd's HTTP server, which Ferry's settings for
#   its service turn on); --fsd-features LIST names the others instead of http (http,grpc adds
#   the gRPC server, none leaves ipc alone), and libs/fsd's is built again when it has other
#   features. Ferry's settings turn gRPC off: set grpc_enabled = true under [api] in its
#   config.toml (Settings > Search's folder) to use it.
# - PDFium (scripts/fetch-libs.sh), fetched when missing.
# - On macOS, libmtp and libusb from Homebrew (scripts/bundle-libmtp.sh), when installed.
# - An LGPL ffmpeg (scripts/fetch-libs.sh), when missing: fetched on Linux and Windows, its
#   libraries built from source on macOS (a few minutes, the first time), where they go in
#   Contents/Frameworks.
#
# The bundle goes in crates/ferry-ui/target/<profile>/bundle: Ferry.app on macOS, a Ferry
# folder elsewhere. On macOS, APPLE_SIGNING_IDENTITY signs it ("-" or unset: ad hoc).
#
# With --zip, the bundle is also packed beside it, as scripts/build-ferry.ps1 -Zip does:
# Ferry-<version>-<os>-<arch>.zip (a .tar.gz on Linux, which keeps the execute bits).
#
# usage: scripts/build-ferry.sh [--debug] [--rebuild-fsd] [--fsd-features LIST] [--zip]
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
app_dir="$root/crates/ferry-ui"
libs="$root/libs"

profile=release
rebuild_fsd=0
fsd_features="http"
fsd_features_given=0
zip=0
while [ $# -gt 0 ]; do
  case "$1" in
    --debug) profile=debug ;;
    --rebuild-fsd) rebuild_fsd=1 ;;
    --fsd-features)
      [ $# -ge 2 ] || { echo "--fsd-features needs a list, as --fsd-features http,grpc" >&2; exit 2; }
      fsd_features="$2"; fsd_features_given=1; shift ;;
    --fsd-features=*) fsd_features="${1#*=}"; fsd_features_given=1 ;;
    --zip) zip=1 ;;
    -h|--help) sed -n '2,24p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
  shift
done
# ipc always (Ferry asks fsd over it), then the ones asked for, without repeats or spaces.
fsd_features="$(printf 'ipc,%s' "$fsd_features" | tr ' ' ',' | tr ',' '\n' | sed '/^$/d;/^none$/d' |
  awk '!seen[$0]++' | paste -sd, -)"

# A folder with something in it (a fetch that failed can leave an empty one).
has() { [ -n "$(ls -A "$1" 2>/dev/null)" ]; }

os="$(uname -s)"
ext=""
case "$os" in MINGW*|MSYS*|CYGWIN*) ext=".exe" ;; esac

# fsd: the given one, else the workspace's build when it's newer than every file it's built from.
fsd_stale() {
  local built="$1"
  [ -x "$built" ] || return 0
  # Built with other features (libs/fsd/features says which; none: ipc alone, as before).
  [ "$(cat "$libs/fsd/features" 2>/dev/null || echo ipc)" = "$fsd_features" ] || return 0
  [ -n "$(find "$root/crates/fs-daemon" "$root/crates/fs-common" "$root/crates/fs-protocol" \
    "$root/Cargo.lock" -newer "$built" -type f -print -quit)" ]
}
if [ -n "${FERRY_FSD:-}" ]; then
  fsd="$FERRY_FSD"
  [ -x "$fsd" ] || { echo "FERRY_FSD ($fsd) isn't a program." >&2; exit 1; }
  echo "fsd: using $fsd"
  [ "$fsd_features_given" = 0 ] || echo "fsd: --fsd-features is for a build of fsd, not FERRY_FSD's: left out" >&2
else
  fsd="$libs/fsd/bin/fsd$ext"
  if [ "$rebuild_fsd" = 1 ] || fsd_stale "$fsd"; then
    echo "fsd: building it into libs/fsd (features $fsd_features)..."
    (cd "$root" && cargo install --locked --quiet --force --path crates/fs-daemon --bin fsd \
      --no-default-features --features "$fsd_features" --root "$libs/fsd" \
      --target-dir target/ferry-fsd)
    echo "$fsd_features" > "$libs/fsd/features"
  else
    echo "fsd: libs/fsd is up to date (features $fsd_features)"
  fi
fi

has "$libs/pdfium" || bash "$root/scripts/fetch-libs.sh" pdfium
if [ "$os" = Darwin ]; then
  if [ ! -f "$libs/libmtp.9.dylib" ] && ! bash "$root/scripts/bundle-libmtp.sh"; then
    echo "Bundling without libmtp: phones need a Homebrew libmtp on this Mac." >&2
  fi
  if ! compgen -G "$libs/ffmpeg/lib/libavformat.*.dylib" > /dev/null &&
    ! bash "$root/scripts/fetch-libs.sh" ffmpeg; then
    echo "Bundling without ffmpeg: videos need an ffmpeg on this Mac." >&2
  fi
elif ! has "$libs/ffmpeg"; then
  bash "$root/scripts/fetch-libs.sh" ffmpeg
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

# The bundle is kept between builds: `put` copies a file only when the bundle's copy differs
# from it, and `prune` then removes what the bundle no longer gets, so a build that changed
# nothing copies nothing (and a Ferry running from the bundle is in the way only when its own
# program changed). A copy keeps its source's time (cp -p), so "differs" is another size or
# time. On macOS the copies are signed, which changes them, so there it's a source newer than
# its copy.
kept="$(mktemp)"
trap 'rm -f "$kept"' EXIT
copied=0
put() {
  local src="$1" dest="$2"
  printf '%s\n' "$dest" >> "$kept"
  if [ -e "$dest" ]; then
    if [ "$os" = Darwin ]; then
      [ "$src" -nt "$dest" ] || return 0
    elif [ ! "$src" -nt "$dest" ] && [ ! "$dest" -nt "$src" ] &&
      [ "$(wc -c < "$src")" = "$(wc -c < "$dest")" ]; then
      return 0
    fi
  fi
  mkdir -p "$(dirname "$dest")"
  cp -p "$src" "$dest"
  copied=$((copied + 1))
}
# Every file under a folder, to the same places under another.
put_tree() {
  local from="$1" to="$2" f
  while IFS= read -r f; do
    put "$f" "$to/${f#"$from"/}"
  done < <(find "$from" -type f)
}
# A file the build writes (Info.plist): replaced only when its text changed.
put_text() {
  local dest="$1" tmp
  tmp="$(mktemp)"
  cat > "$tmp"
  printf '%s\n' "$dest" >> "$kept"
  if ! cmp -s "$tmp" "$dest" 2>/dev/null; then
    mkdir -p "$(dirname "$dest")"
    cp "$tmp" "$dest"
    copied=$((copied + 1))
  fi
  rm -f "$tmp"
}
# Removes what wasn't put, but for the paths given (codesign's own files).
removed=0
prune() {
  local dir="$1" f
  shift
  while IFS= read -r f; do
    rm -f "$f"
    removed=$((removed + 1))
  done < <(find "$dir" -type f "$@" | grep -Fxv -f "$kept" || true)
  find "$dir" -mindepth 1 -type d -empty -delete
}
report() {
  local total
  total="$(sort -u "$kept" | wc -l | tr -d ' ')"
  echo "Ferry $version: $1 ($copied copied, $((total - copied)) unchanged$(
    [ "$removed" = 0 ] || echo ", $removed removed"))"
}

put_licenses() {
  local to="$1" f
  for f in "$libs/pdfium/"*LICENSE*.txt "$libs/"*-COPYING.txt; do
    if [ -f "$f" ]; then put "$f" "$to/$(basename "$f")"; fi
  done
  if [ -f "$unrar_license" ]; then
    put "$unrar_license" "$to/UnRAR-license.txt"
  else
    echo "UnRAR's license.txt wasn't found in the unrar_sys crate; the bundle goes without it." >&2
  fi
}

if [ "$os" = Darwin ]; then
  app="$bundle/Ferry.app"
  put "$out/Ferry" "$app/Contents/MacOS/Ferry"
  put "$fsd" "$app/Contents/MacOS/ferry-fsd"
  put "$libs/pdfium/libpdfium.dylib" "$app/Contents/Frameworks/libpdfium.dylib"
  for lib in libmtp.9.dylib libusb-1.0.0.dylib; do
    if [ -f "$libs/$lib" ]; then put "$libs/$lib" "$app/Contents/Frameworks/$lib"; fi
  done
  # ffmpeg's libraries beside the others, so they're signed with them (libav.rs looks there).
  for lib in "$libs/ffmpeg/lib/"*.dylib; do
    if [ -f "$lib" ]; then put "$lib" "$app/Contents/Frameworks/$(basename "$lib")"; fi
  done
  put_licenses "$app/Contents/Resources/licenses"
  for f in "$libs/ffmpeg/"*-LICENSE.txt; do
    if [ -f "$f" ]; then put "$f" "$app/Contents/Resources/licenses/$(basename "$f")"; fi
  done

  # The icon, from the 512 px PNG (the Dock's is redrawn in the accent colour at launch), made
  # again only when the PNG changed.
  icns="$app/Contents/Resources/Ferry.icns"
  printf '%s\n' "$icns" >> "$kept"
  if [ ! -f "$icns" ] || [ "$app_dir/assets/icon.png" -nt "$icns" ]; then
    iconset="$(mktemp -d)/Ferry.iconset"
    mkdir -p "$iconset" "$(dirname "$icns")"
    for s in 16 32 128 256 512; do
      sips -z $s $s "$app_dir/assets/icon.png" --out "$iconset/icon_${s}x${s}.png" >/dev/null
      [ $s -le 256 ] && sips -z $((s * 2)) $((s * 2)) "$app_dir/assets/icon.png" \
        --out "$iconset/icon_${s}x${s}@2x.png" >/dev/null
    done
    iconutil -c icns "$iconset" -o "$icns"
    rm -rf "$(dirname "$iconset")"
    copied=$((copied + 1))
  fi

  put_text "$app/Contents/Info.plist" <<EOF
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
  # Signed again only when something in it changed (or its signature doesn't hold).
  prune "$app" -not -path '*/_CodeSignature/*'
  if [ "$copied" != 0 ] || [ "$removed" != 0 ] ||
    ! codesign --verify --strict "$app" 2>/dev/null; then
    for lib in "$app/Contents/Frameworks/"*.dylib; do "${sign[@]}" "$lib"; done
    "${fsd_sign[@]}" "$app/Contents/MacOS/ferry-fsd"
    "${sign[@]}" "$app"
    codesign --verify --strict "$app"
  fi
  report "$app"
else
  dir="$bundle/Ferry"
  put "$out/Ferry$ext" "$dir/Ferry$ext"
  put "$fsd" "$dir/ferry-fsd$ext"
  pdfium="$(find "$libs/pdfium" -maxdepth 2 \( -name 'libpdfium.so' -o -name 'pdfium.dll' \) |
    head -1)"
  [ -z "$pdfium" ] || put "$pdfium" "$dir/$(basename "$pdfium")"
  if has "$libs/ffmpeg"; then put_tree "$libs/ffmpeg" "$dir/ffmpeg"; fi
  put_licenses "$dir/licenses"
  if [ -z "$ext" ]; then
    put "$app_dir/assets/ferry-ui.desktop" "$dir/ferry-ui.desktop"
    put "$app_dir/assets/icon.png" "$dir/icon.png"
  fi
  prune "$dir"
  report "$dir"
fi

if [ "$zip" = 1 ]; then
  case "$(uname -m)" in
    arm64|aarch64) arch=arm64 ;;
    *) arch=x64 ;;
  esac
  case "$os" in
    Darwin)
      packed="$bundle/Ferry-$version-macos-$arch.zip"
      rm -f "$packed"
      # ditto keeps the app's signature, links and attributes, as the Finder's Compress does.
      ditto -c -k --keepParent "$app" "$packed"
      ;;
    MINGW*|MSYS*|CYGWIN*)
      packed="$bundle/Ferry-$version-windows-$arch.zip"
      rm -f "$packed"
      powershell -NoProfile -Command \
        "Compress-Archive -Path '$(cygpath -w "$dir")' -DestinationPath '$(cygpath -w "$packed")'"
      ;;
    *)
      packed="$bundle/Ferry-$version-linux-$arch.tar.gz"
      rm -f "$packed"
      tar -czf "$packed" -C "$bundle" Ferry
      ;;
  esac
  echo "Packed: $packed"
fi
