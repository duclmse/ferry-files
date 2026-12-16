#!/usr/bin/env bash
# Builds and runs Ferry and fs (macOS, Linux, Git Bash). scripts/ferry.ps1 is the Windows twin:
# change both together.
#
#   run [app]        the desktop app, with fsd (--web: and fsd's web page)
#   run web          fsd's web page, with fsd
#   build [app]      the app bundle
#   build fs         fs alone, in a folder to install elsewhere
#   build web        fsd's web page and its WebAssembly
#   libs [NAME...]   pdfium, ffmpeg, libmtp into libs/
#
# scripts/ferry.sh COMMAND --help for options.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
libs="$root/libs"
os="$(uname -s)"
ext=""
case "$os" in MINGW*|MSYS*|CYGWIN*) ext=".exe" ;; esac

usage() { sed -n '2,12p' "$root/scripts/ferry.sh" | sed 's/^# \{0,1\}//'; }

usage_build() {
  cat <<'EOF'
usage: scripts/ferry.sh build [app] [--debug] [--rebuild-fsd] [--fsd-features LIST] [--zip]

Builds the app into crates/ferry-ui/target/<profile>/bundle, with fsd (as ferry-fsd), PDFium,
ffmpeg and, on macOS, libmtp; what's missing from libs/ is built or fetched first. On Linux,
PDFium and ffmpeg are hard links to libs/, which take no more disk (macOS signs its copies). When
Ferry Service runs the bundle's ferry-fsd and fsd changed, it's restarted on the new one (sudo
asks for a service of the whole computer). On Git Bash this runs ferry.ps1 build.
  --debug             debug build
  --rebuild-fsd       rebuild libs/fsd (always a release build, also with --debug) even if it's up to date
  --fsd-features L    fsd's features besides ipc (default http; http,grpc; none)
  --zip               also pack the bundle (.tar.gz on Linux)
FERRY_FSD=path bundles that fsd instead. On macOS, APPLE_SIGNING_IDENTITY signs (default ad hoc).
EOF
}

usage_build_fs() {
  cat <<'EOF'
usage: scripts/ferry.sh build fs [--no-restart] [--zip]

Builds fsd, fs and sftpd (release, via scripts/fs/setup.sh build) and bundles them with
setup.sh, a sample config and USAGE.md in target/release/bundle/fs.
  --no-restart   leave a running target/release fsd stopped after the build
  --zip          also pack the folder as a .tar.gz
EOF
}

usage_build_web() {
  cat <<'EOF'
usage: scripts/ferry.sh build web [--no-test]

Builds crates/fs-daemon/web/logic.wasm and index.html (neither is kept in git), then runs the page's tests.
Needs npm and the wasm32-unknown-unknown target.
  --no-test   skip the tests
EOF
}

usage_libs() {
  cat <<'EOF'
usage: scripts/ferry.sh libs [pdfium] [ffmpeg] [libmtp]

Puts the libraries the app loads into libs/ (default: pdfium ffmpeg); up-to-date ones are kept.
  pdfium   PDFium 8125, for PDF previews
  ffmpeg   LGPL ffmpeg 9.1: fetched on Linux, built from source on macOS (minutes; meson and
           ninja add AV1)
  libmtp   macOS: Homebrew's libmtp and libusb, for phones
Versions are also in ferry.ps1. On Git Bash this runs ferry.ps1 libs.
EOF
}

usage_run() {
  cat <<'EOF'
usage: scripts/ferry.sh run [app] [--release] [--web] [--rebuild-fsd] [--config FILE] [--watch DIR] [FOLDER...]
       scripts/ferry.sh run web [--config FILE] [--watch DIR] [--no-open]

run starts the desktop app (opening FOLDER), run web opens fsd's web page. Both rebuild the page
when stale and use the fsd answering on the config's socket, or start one: run leaves its fsd
running after the app quits (it prints how to stop it); run web's stops on Ctrl+C. run also
rebuilds libs/fsd and fetches PDFium and ffmpeg when needed; an fsd from libs/fsd that is running
is restarted after a rebuild, another is left as it is. The app asks on the config's socket.
--rebuild-fsd is for working on fsd: it builds a debug fsd (target/debug) and runs the app with it
on a config, index and socket of its own, so an installed Ferry Service goes on undisturbed. That
fsd logs here and stops when the app quits; libs/fsd is left as it is.
  --release       release build of the app
  --web           also open the web page
  --rebuild-fsd   build a debug fsd and run the app with it
  --config FILE   default: FS_CONFIG, Ferry's own fsd config, else target/ferry-run/config.toml;
                  with --rebuild-fsd, target/ferry-dev/config.toml
  --watch DIR     what a new target/ferry-run or ferry-dev config watches (default: the repo)
  --no-open       print the page's address only
EOF
}

# A folder with something in it (a fetch that failed can leave an empty one).
has() { [ -n "$(ls -A "$1" 2>/dev/null)" ]; }

# fsd built into libs/fsd with these features (ipc first), when it's missing, older than its
# crates or built with others, or when the second argument is 1. Sets fsd_built=1 when it built.
build_fsd() {
  local features="$1" rebuild="${2:-0}" built="$libs/fsd/bin/fsd$ext"
  fsd_built=0
  if [ "$rebuild" = 1 ] || fsd_stale "$built" "$features"; then
    fsd_built=1
    echo "fsd: building it into libs/fsd (release, features $features)..."
    (cd "$root" && cargo install --locked --quiet --force --path crates/fs-daemon --bin fsd \
      --no-default-features --features "$features" --root "$libs/fsd" \
      --target-dir target/ferry-fsd)
    echo "$features" > "$libs/fsd/features"
  else
    echo "fsd: libs/fsd is up to date (features $features)"
  fi
}
fsd_stale() {
  local built="$1" features="$2"
  [ -x "$built" ] || return 0
  # Built with other features (libs/fsd/features says which; none means unknown).
  [ "$(cat "$libs/fsd/features" 2>/dev/null)" = "$features" ] || return 0
  [ -n "$(find "$root/crates/fs-daemon" "$root/crates/fs-common" "$root/crates/fs-protocol" \
    "$root/Cargo.lock" -newer "$built" -type f -print -quit)" ]
}

# ── build ─────────────────────────────────────────────────────────────────────

cmd_build() {
  case "${1:-}" in
    app) shift; build_app "$@" ;;
    fs) shift; build_fs "$@" ;;
    web) shift; build_web "$@" ;;
    *) build_app "$@" ;;
  esac
}

# Each command runs in a subshell of its own, so its variables, traps and exits stay its own.
build_app() (
case "$os" in
  MINGW* | MSYS* | CYGWIN*)
    [ -z "${FERRY_FSD:-}" ] || FERRY_FSD="$(cygpath -w "$FERRY_FSD")"
    exec powershell -NoProfile -ExecutionPolicy Bypass -File "$(cygpath -w "$root/scripts/ferry.ps1")" build "$@"
    ;;
esac
app_dir="$root/crates/ferry-ui"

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
    -h|--help) usage_build; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
  shift
done
# ipc always (Ferry asks fsd over it), then the ones asked for, without repeats or spaces.
fsd_features="$(printf 'ipc,%s' "$fsd_features" | tr ' ' ',' | tr ',' '\n' | sed '/^$/d;/^none$/d' |
  awk '!seen[$0]++' | paste -sd, -)"

if [ -n "${FERRY_FSD:-}" ]; then
  fsd="$FERRY_FSD"
  [ -x "$fsd" ] || { echo "FERRY_FSD ($fsd) isn't a program." >&2; exit 1; }
  echo "fsd: using $fsd"
  [ "$fsd_features_given" = 0 ] || echo "fsd: --fsd-features is for a build of fsd, not FERRY_FSD's: left out" >&2
else
  build_fsd "$fsd_features" "$rebuild_fsd"
  fsd="$libs/fsd/bin/fsd$ext"
fi

has "$libs/pdfium" || cmd_libs pdfium
if [ "$os" = Darwin ]; then
  if [ ! -f "$libs/libmtp.9.dylib" ] && ! cmd_libs libmtp; then
    echo "Bundling without libmtp: phones need a Homebrew libmtp on this Mac." >&2
  fi
  if ! compgen -G "$libs/ffmpeg/lib/libavformat.*.dylib" > /dev/null &&
    ! cmd_libs ffmpeg; then
    echo "Bundling without ffmpeg: videos need an ffmpeg on this Mac." >&2
  fi
elif ! has "$libs/ffmpeg"; then
  cmd_libs ffmpeg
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

# The bundle is kept between builds: `put` copies only what changed (size or time, cp -p; on
# macOS, where copies are signed, a newer source) and `prune` drops what it no longer gets.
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
# fsd, which a service may be running: a running program can't be written over, but its name can be
# given to a new file. Sets fsd_changed.
fsd_changed=0
put_fsd() {
  local before="$copied"
  if [ "$fsd" -nt "$1" ] || { [ "$os" != Darwin ] && [ "$1" -nt "$fsd" ]; }; then rm -f "$1"; fi
  put "$fsd" "$1"
  [ "$copied" = "$before" ] || fsd_changed=1
}
# Restarts Ferry Service (as `fsd install-service` names it) when it runs the program $1 and that
# changed.
restart_service() {
  local exe="$1" scope domain sudo
  [ "$fsd_changed" = 1 ] || return 0
  if [ "$os" = Darwin ]; then
    for domain in "gui/$(id -u)" system; do
      launchctl print "$domain/fs.fsd" 2>/dev/null | grep -F "program = $exe" >/dev/null || continue
      sudo=""
      [ "$domain" != system ] || sudo=sudo
      echo "Ferry Service: restarting it on the new build"
      $sudo launchctl kickstart -k "$domain/fs.fsd" ||
        echo "Ferry Service wasn't restarted: it runs the build it had." >&2
    done
  elif command -v systemctl >/dev/null; then
    for scope in --user --system; do
      systemctl "$scope" is-active --quiet fsd.service 2>/dev/null || continue
      systemctl "$scope" show -p ExecStart fsd.service | grep -F "path=$exe ;" >/dev/null || continue
      sudo=""
      [ "$scope" != --system ] || sudo=sudo
      echo "Ferry Service: restarting it on the new build"
      $sudo systemctl "$scope" restart fsd.service ||
        echo "Ferry Service wasn't restarted: it runs the build it had." >&2
    done
  fi
}
# A library, as a hard link to the one in libs/; a copy where that can't be (another disk).
put_link() {
  local src="$1" dest="$2"
  if [ "$src" -ef "$dest" ]; then
    printf '%s\n' "$dest" >> "$kept"
    return 0
  fi
  mkdir -p "$(dirname "$dest")"
  if ln -f "$src" "$dest" 2>/dev/null; then
    printf '%s\n' "$dest" >> "$kept"
    copied=$((copied + 1))
  else
    put "$src" "$dest"
  fi
}
# Every file under a folder, to the same places under another, as links.
put_tree() {
  local from="$1" to="$2" f
  while IFS= read -r f; do
    put_link "$f" "$to/${f#"$from"/}"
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
  echo "Ferry $version: $1 ($copied updated, $((total - copied)) unchanged$(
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
  put_fsd "$app/Contents/MacOS/ferry-fsd"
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
  restart_service "$app/Contents/MacOS/ferry-fsd"
  report "$app"
else
  dir="$bundle/Ferry"
  put "$out/Ferry$ext" "$dir/Ferry$ext"
  put_fsd "$dir/ferry-fsd$ext"
  pdfium="$(find "$libs/pdfium" -maxdepth 2 \( -name 'libpdfium.so' -o -name 'pdfium.dll' \) |
    head -1)"
  [ -z "$pdfium" ] || put_link "$pdfium" "$dir/$(basename "$pdfium")"
  if has "$libs/ffmpeg"; then put_tree "$libs/ffmpeg" "$dir/ffmpeg"; fi
  put_licenses "$dir/licenses"
  if [ -z "$ext" ]; then
    put "$app_dir/assets/ferry-ui.desktop" "$dir/ferry-ui.desktop"
    put "$app_dir/assets/icon.png" "$dir/icon.png"
  fi
  prune "$dir"
  restart_service "$dir/ferry-fsd$ext"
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
fi)

build_fs() (
release="$root/target/release"

no_restart=0
zip=0
for a in "$@"; do
  case "$a" in
    --no-restart) no_restart=1 ;;
    --zip) zip=1 ;;
    -h|--help) usage_build_fs; exit 0 ;;
    *) echo "unknown option: $a" >&2; exit 2 ;;
  esac
done

if [ "$no_restart" = 1 ]; then
  FS_NO_RESTART=1 "$root/scripts/fs/setup.sh" build -p fs-ext-sftpd
else
  "$root/scripts/fs/setup.sh" build -p fs-ext-sftpd
fi

version="$(sed -nE 's/^version = "(.*)"/\1/p' "$root/crates/fs-daemon/Cargo.toml" | head -1)"
dir="$release/bundle/fs"
echo "==> Bundling fs $version in $dir"
rm -rf "$dir"
mkdir -p "$dir/extensions/sftpd"
cp "$release/fsd" "$release/fs" "$dir/"
cp "$release/fs-ext-sftpd" "$root/crates/fs-ext-sftpd/extension.toml" "$dir/extensions/sftpd/"
cp "$root/scripts/fs/setup.sh" "$dir/"
cp "$root/scripts/fs/config.default.toml" "$dir/config.example.toml"
cp "$root/docs/fs/USAGE.md" "$dir/"
echo "==> fs $version: $dir"

if [ "$zip" = 1 ]; then
  case "$(uname -s)" in
    Darwin) os=macos ;;
    *) os=linux ;;
  esac
  case "$(uname -m)" in
    arm64|aarch64) arch=arm64 ;;
    *) arch=x64 ;;
  esac
  packed="$release/bundle/fs-$version-$os-$arch.tar.gz"
  rm -f "$packed"
  # A tarball keeps the programs' execute bits, which a zip made here might not.
  tar -czf "$packed" -C "$release/bundle" fs
  echo "==> Packed: $packed"
fi)

build_web() (
web="$root/web"
out="$root/crates/fs-daemon/web"

test=1
for a in "$@"; do
  case "$a" in
    --no-test) test=0 ;;
    -h|--help) usage_build_web; exit 0 ;;
    *) echo "unknown option: $a" >&2; exit 2 ;;
  esac
done

if ! command -v npm >/dev/null; then
  echo "npm isn't on the PATH: install Node.js (it comes with npm), then run this again." >&2
  exit 1
fi
# Without rustup, cargo says itself what's missing.
if command -v rustup >/dev/null && ! rustup target list --installed | grep -qx wasm32-unknown-unknown; then
  echo "Rust's WebAssembly target is missing: run rustup target add wasm32-unknown-unknown" >&2
  exit 1
fi

cd "$web"
# npm install writes node_modules/.package-lock.json, so it's older than package.json only when
# package.json changed since.
if [ ! -f node_modules/.package-lock.json ] || [ package.json -nt node_modules/.package-lock.json ]; then
  npm install
fi
npm run wasm
npm run build
if [ "$test" = 1 ]; then
  npm test
fi

for f in index.html logic.wasm; do
  printf '%-11s %7d bytes, %7d gzipped\n' "$f" "$(wc -c < "$out/$f")" "$(gzip -9c "$out/$f" | wc -c)"
done)

# ── libs ──────────────────────────────────────────────────────────────────────

cmd_libs() (
case "$os" in
  MINGW* | MSYS* | CYGWIN*)
    exec powershell -NoProfile -ExecutionPolicy Bypass -File "$(cygpath -w "$root/scripts/ferry.ps1")" libs "$@"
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
  # Shared LGPL libraries only (no programs, avdevice or avfilter), linked to nothing from
  # Homebrew, finding each other by @loader_path.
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

# Homebrew's libmtp and libusb (LGPL-2.1, licenses included) for the macOS bundle, libmtp
# pointed at the libusb beside it, both re-signed ad hoc.
fetch_libmtp() (
  [ "$(uname)" = Darwin ] || return 0
  out="$libs"
  prefix="$(brew --prefix 2>/dev/null || echo /opt/homebrew)"
  mtp="$prefix/opt/libmtp/lib/libmtp.9.dylib"
  usb="$prefix/opt/libusb/lib/libusb-1.0.0.dylib"
  if [ ! -f "$mtp" ] || [ ! -f "$usb" ]; then
    echo "libmtp isn't installed. Install it with: brew install libmtp" >&2
    exit 1
  fi
  # Only libmtp's own files: PDFium lives in libs/pdfium.
  rm -f "$out"/libmtp.9.dylib "$out"/libusb-1.0.0.dylib "$out"/libmtp-COPYING.txt "$out"/libusb-COPYING.txt
  mkdir -p "$out"
  cp "$mtp" "$usb" "$out/"
  chmod u+w "$out"/*.dylib
  install_name_tool -id @rpath/libmtp.9.dylib "$out/libmtp.9.dylib"
  install_name_tool -id @rpath/libusb-1.0.0.dylib "$out/libusb-1.0.0.dylib"
  old="$(otool -L "$out/libmtp.9.dylib" | awk '/libusb-1\.0/ { print $1; exit }')"
  install_name_tool -change "$old" @loader_path/libusb-1.0.0.dylib "$out/libmtp.9.dylib"
  codesign --force --sign - "$out"/*.dylib
  cp "$prefix/opt/libmtp/COPYING" "$out/libmtp-COPYING.txt"
  cp "$prefix/opt/libusb/COPYING" "$out/libusb-COPYING.txt"
  minos="$(vtool -show-build "$out/libmtp.9.dylib" 2>/dev/null | awk '/minos/ { print $2; exit }')"
  echo "libmtp and libusb ready in $out (they need macOS ${minos:-?} or later)."
  echo "Older Macs fall back to a Homebrew libmtp; for them, build libmtp with MACOSX_DEPLOYMENT_TARGET=11.0." 
)

wanted=("$@")
[ ${#wanted[@]} -gt 0 ] || wanted=(pdfium ffmpeg)
for w in "${wanted[@]}"; do
  case "$w" in
    pdfium) fetch_pdfium ;;
    ffmpeg) fetch_ffmpeg ;;
    libmtp) fetch_libmtp ;;
    -h|--help) usage_libs; exit 0 ;;
    *) echo "ferry.sh libs: no library called $w (pdfium, ffmpeg, libmtp)." >&2; exit 2 ;;
  esac
done
)

# ── run ───────────────────────────────────────────────────────────────────────

cmd_run() {
  case "${1:-}" in
    app) shift; run_app "$@" ;;
    web) shift; run_web "$@" ;;
    *) run_app "$@" ;;
  esac
}

# Builds fsd's web page when a source is newer than what fsd embeds.
web_fresh() {
  local page="$root/crates/fs-daemon/web/index.html" wasm="$root/crates/fs-daemon/web/logic.wasm"
  local older="$page" sources
  sources=("$root"/web/src "$root"/web/scripts "$root"/web/package.json "$root"/web/vite.config.js
    "$root"/crates/ferry-logic/src "$root"/crates/ferry-logic/Cargo.toml
    "$root"/crates/ferry-wasm/src "$root"/crates/ferry-wasm/Cargo.toml)
  [ "$wasm" -ot "$older" ] && older="$wasm"
  if [ ! -f "$page" ] || [ ! -f "$wasm" ] ||
    [ -n "$(find "${sources[@]}" -type f -newer "$older" | head -1)" ]; then
    echo "==> The web page is older than its sources: building it"
    build_web --no-test
  else
    echo "==> The web page is up to date"
  fi
}

# Ferry's folder for its fsd service (platform::fsd_dir in ferry-core).
ferry_fsd_dir() {
  case "$os" in
    Darwin) echo "$HOME/Library/Application Support/ferry-files/fsd" ;;
    MINGW*|MSYS*|CYGWIN*) echo "$(cygpath -u "${LOCALAPPDATA:-$HOME/AppData/Local}")/ferry-files/fsd" ;;
    *) echo "${XDG_DATA_HOME:-$HOME/.local/share}/ferry-files/fsd" ;;
  esac
}

# Sets `config`: the one given, FS_CONFIG, Ferry's, or target/ferry-run's (written when missing,
# watching $1). With 1 as the second argument, the one given or target/ferry-dev's, which has a
# socket of its own.
find_config() {
  local watch="$1" dev="${2:-0}" dir w port=7780 listens="# On the usual socket."
  [ -n "$config" ] || [ "$dev" = 1 ] || config="${FS_CONFIG:-}"
  if [ -z "$config" ] && [ "$dev" = 0 ] && [ -f "$(ferry_fsd_dir)/config.toml" ]; then
    config="$(ferry_fsd_dir)/config.toml"
  fi
  if [ -z "$config" ]; then
    dir="$root/target/ferry-run"
    if [ "$dev" = 1 ]; then
      dir="$root/target/ferry-dev"
      port=7781
      # Not in target/: a socket's path can't be longer than about 100 characters.
      listens="ipc_path     = '${TMPDIR:-/tmp}/ferry-dev.sock'"
      [ -z "$ext" ] || listens="ipc_path     = '\\\\.\\pipe\\ferry-dev'"
    fi
    config="$dir/config.toml"
    mkdir -p "$dir"
    if [ ! -f "$config" ]; then
      w="$(cd "$watch" && pwd)"
      cat >"$config" <<EOF
# Written by scripts/ferry.sh run, for an fsd the app and fsd's web page use while working on them.
watch_paths = ["$w"]
data_dir    = "$dir/data"
log_dir     = "$dir/logs"

[exclusions]
path_patterns = ["**/.git/**", "**/node_modules/**", "**/target/**"]

[api]
rest_port    = $port
grpc_enabled = false
# The web page's sign-in: this computer's user name and password.
os_login     = true 
$listens
EOF
    fi
  fi
  echo "==> Config: $config"
}

# `fs` for the config, and the helpers that ask the fsd answering on its socket.
fs_cli() {
  (cd "$root" && cargo build -q -p fs-cli)
  fs=("$root/target/debug/fs$ext" --config "$config")
}

# A key's value as the running fsd has it, without quotes; empty when no fsd answers.
value() {
  "${fs[@]}" config get "$1" 2>/dev/null | head -1 | sed -E 's/  \(default\)$//; s/^"(.*)"$/\1/'
}

running() { [ -n "$(value data_dir)" ]; }

url_of() {
  local bind port
  bind="$(value api.rest_bind)"
  port="$(value api.rest_port)"
  case "$bind" in
    0.0.0.0) bind=127.0.0.1 ;;
    ::) bind="[::1]" ;;
    *:*) bind="[$bind]" ;;
  esac
  echo "http://$bind:$port"
}

answers() {
  curl -fsS -o /dev/null --max-time 2 "$1/health" 2>/dev/null
}

wait_for() {
  local url="$1" pid="${2:-}" i
  for i in $(seq 1 300); do
    answers "$url" && return 0
    if [ -n "$pid" ] && ! kill -0 "$pid" 2>/dev/null; then return 1; fi
    sleep 0.1
  done
  return 1
}

# Warns when the fsd running serves a page other than the one built.
check_page() {
  local url
  [ "$(value api.rest_enabled)" = true ] || return 0
  [ -z "$(value api.web_dir)" ] || return 0
  url="$(url_of)"
  answers "$url" || return 0
  if ! curl -fsS "$url/" | cmp -s - "$root/crates/fs-daemon/web/index.html"; then
    echo "warning: this fsd serves a page other than crates/fs-daemon/web/index.html, as it was" >&2
    echo "         built before it; restart it from a new build to serve this one." >&2
  fi
}

# Starts the fsd program $1 on the config and sets `pid`. With keep (the second argument), it
# goes on running after the command ends, logging only to its log_dir; else the command's end
# stops it.
start_fsd() {
  if [ "${2:-}" = keep ]; then
    nohup "$1" --config "$config" daemon >/dev/null 2>&1 &
    pid=$!
    # Not stopped on success, but not left behind by a start that failed.
    trap '[ -z "$pid" ] || stop_fsd' EXIT
  else
    "$1" --config "$config" daemon &
    pid=$!
    trap stop_fsd EXIT
  fi
  trap 'exit 130' INT TERM
  for _ in $(seq 1 100); do
    if running; then
      if [ "${2:-}" = keep ]; then
        echo "==> fsd runs on after the app (pid $pid): $1 --config \"$config\" stop stops it"
        pid=""
        trap - EXIT
      fi
      return 0
    fi
    kill -0 "$pid" 2>/dev/null || { echo "fsd stopped while starting (its log says why)" >&2; exit 1; }
    sleep 0.1
  done
  echo "fsd didn't answer on its socket within 10 s" >&2
  exit 1
}
stop_fsd() {
  if kill -0 "$pid" 2>/dev/null; then
    echo "==> Stopping fsd"
    kill -TERM "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  fi
}

# Stops the fsd answering on the config if it's the program $1, which then starts again from the
# new build; another (Ferry's service, say) is only warned about.
restart_built_fsd() {
  local built="$1" running_pid cmd
  running_pid="$("${fs[@]}" info 2>/dev/null | sed -nE 's/^pid: *([0-9]+).*/\1/p')"
  cmd="$(ps -o args= -p "$running_pid" 2>/dev/null || true)"
  case "$cmd" in
    "$built "*|"$built")
      echo "==> Stopping the fsd running from $built (pid $running_pid), to start the new build"
      "$built" --config "$config" stop >/dev/null || true
      for _ in $(seq 1 600); do
        kill -0 "$running_pid" 2>/dev/null || return 0
        sleep 0.1
      done
      echo "fsd (pid $running_pid) didn't stop within 60 s" >&2
      exit 1
      ;;
    *)
      echo "warning: the fsd running on this config (pid ${running_pid:-unknown}) isn't $built," >&2
      echo "         so it is left as it is and doesn't run the new build." >&2
      ;;
  esac
}

# Turns the running fsd's REST server on if it's off, and opens its page (unless open_page=0).
show_page() {
  local url
  if [ "$(value api.rest_enabled)" != true ]; then
    echo "==> Its REST server is off: turning it on"
    "${fs[@]}" config set api.rest_enabled true
  fi
  url="$(url_of)"
  if ! wait_for "$url" "$pid"; then
    echo "fsd doesn't answer at $url: is the port in use? (fsd's log says)" >&2
    return 1
  fi
  check_page
  echo "==> $url"
  [ "${open_page:-1}" = 1 ] || return 0
  if command -v open >/dev/null 2>&1; then open "$url"
  elif command -v xdg-open >/dev/null 2>&1; then xdg-open "$url" >/dev/null 2>&1 &
  elif command -v cygstart >/dev/null 2>&1; then cygstart "$url"
  fi
}

run_app() (
release=0
with_page=0
rebuild_fsd=0
config=""
watch="$root"
folders=()
while [ $# -gt 0 ]; do
  case "$1" in
    --release) release=1; shift ;;
    --web) with_page=1; shift ;;
    --rebuild-fsd) rebuild_fsd=1; shift ;;
    --config) config="$2"; shift 2 ;;
    --watch) watch="$2"; shift 2 ;;
    -h|--help) usage_run; exit 0 ;;
    --) shift; folders+=("$@"); break ;;
    -*) echo "unknown option: $1" >&2; exit 2 ;;
    *) folders+=("$1"); shift ;;
  esac
done

web_fresh
# What a debug build looks for in libs/ (a release build looks in its bundle: ferry.sh build).
[ "$rebuild_fsd" = 1 ] || build_fsd ipc,http
has "$libs/pdfium" || cmd_libs pdfium
if [ "$os" = Darwin ]; then
  compgen -G "$libs/ffmpeg/lib/libavformat.*.dylib" > /dev/null || cmd_libs ffmpeg ||
    echo "Running without ffmpeg: videos need an ffmpeg on this Mac." >&2
else
  has "$libs/ffmpeg" || cmd_libs ffmpeg
fi

find_config "$watch" "$rebuild_fsd"
fs_cli
ipc_line="$(grep -E '^ipc_path *=' "$config" | head -1)"
socket="$(sed -E "s/^ipc_path *= *[\"'](.*)[\"'].*/\1/" <<<"$ipc_line")"
case "$ipc_line" in
    *'"'*) socket="${socket//\\\\/\\}" ;; # a double-quoted TOML string: \\ unescapes to \
esac
# Where the app asks; unset, on the usual socket.
unset FERRY_FSD_IPC
[ -z "$socket" ] || export FERRY_FSD_IPC="$socket"
pid=""
if [ "$rebuild_fsd" = 1 ]; then
  fsd="$root/target/debug/fsd$ext"
  # Stopped before the build, as Windows can't replace a program that runs.
  if running; then restart_built_fsd "$fsd"; fi
  if running; then
    echo "another fsd runs on this config: stop it, or leave --config out" >&2
    exit 1
  fi
  echo "fsd: building it into target/debug..."
  (cd "$root" && cargo build -p fs-daemon --bin fsd)
  echo "==> Starting target/debug/fsd; it stops when the app quits"
  start_fsd "$fsd"
elif running && [ "$fsd_built" = 1 ]; then
  restart_built_fsd "$libs/fsd/bin/fsd$ext"
fi
if [ "$rebuild_fsd" = 1 ]; then
  : # Started above.
elif running; then
  echo "==> fsd is running on this config"
  check_page
else
  echo "==> fsd isn't running on this config: starting libs/fsd/bin/fsd"
  start_fsd "$libs/fsd/bin/fsd$ext" keep
fi
[ "$with_page" = 0 ] || show_page || echo "Running the app without the web page." >&2

echo "==> Ferry"
cd "$root/crates/ferry-ui"
if [ "$release" = 1 ]; then
  cargo run --release -- ${folders[@]+"${folders[@]}"}
else
  cargo run -- ${folders[@]+"${folders[@]}"}
fi
)

run_web() (
config=""
watch="$root"
open_page=1
while [ $# -gt 0 ]; do
  case "$1" in
    --config) config="$2"; shift 2 ;;
    --watch) watch="$2"; shift 2 ;;
    --no-open) open_page=0; shift ;;
    -h|--help) usage_run; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done

web_fresh
find_config "$watch"
fs_cli
pid=""
if running; then
  echo "==> fsd is running on this config"
else
  echo "==> fsd isn't running on this config: starting target/debug/fsd"
  (cd "$root" && cargo build -q -p fs-daemon)
  start_fsd "$root/target/debug/fsd$ext"
fi
show_page || exit 1
if [ -n "$pid" ]; then
  echo "==> fsd runs until Ctrl+C"
  wait "$pid"
fi
)

case "${1:-}" in
  build) shift; cmd_build "$@" ;;
  libs) shift; cmd_libs "$@" ;;
  run) shift; cmd_run "$@" ;;
  ""|-h|--help|help) usage ;;
  *) echo "ferry.sh: no command called $1" >&2; usage >&2; exit 2 ;;
esac
