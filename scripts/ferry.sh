#!/usr/bin/env bash
# Builds, runs and installs Ferry and fs (macOS, Linux, Git Bash). scripts/ferry.ps1 is the
# Windows twin: change both together.
#
#   run [app]             the desktop app, with fsd (--web: and fsd's web page)
#   run web               fsd's web page, with fsd
#   build [app]           the app bundle
#   build fs              fsd, fs and fsd's extensions, in a folder to install elsewhere
#   build ext [NAME...]   fsd's extensions, into its extensions folder
#   build db [NAME...]    the database drivers, into Ferry's drivers folder
#   build web             fsd's web page and its WebAssembly
#   libs [NAME...]        pdfium, ffmpeg, libmtp into libs/
#   install fs            the fs that build fs made, with a config and a service
#   fuzz [TARGET...]      throws damaged files at Ferry's readers, looking for crashes
#   clean                 deletes this repo's build output, to free disk space
#
# scripts/ferry.sh COMMAND --help for options.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(dirname "$here")"
libs="$root/libs"
os="$(uname -s)"
ext=""
case "$os" in MINGW*|MSYS*|CYGWIN*) ext=".exe" ;; esac

# cudarc (candle's CUDA bindings) knows CUDA's versions up to its own release's newest and stops a
# build with a newer toolkit. A newer 13.x keeps 13's interface, so it gets the newest 13 bindings
# cudarc has (13.4 in 0.19.10: raise it with cudarc). CUDARC_CUDA_VERSION set by hand stays.
if [ -z "${CUDARC_CUDA_VERSION:-}" ] && command -v nvcc > /dev/null 2>&1; then
  cuda_minor="$(nvcc --version 2>/dev/null | sed -nE 's/.*release 13\.([0-9]+).*/\1/p' | head -1)"
  if [ -n "$cuda_minor" ] && [ "$cuda_minor" -gt 4 ]; then
    echo "==> CUDA 13.$cuda_minor: built with cudarc's CUDA 13.4 bindings (CUDARC_CUDA_VERSION=13040)"
    export CUDARC_CUDA_VERSION=13040
  fi
fi

usage() { sed -n '2,17p' "$here/ferry.sh" | sed 's/^# \{0,1\}//'; }

usage_build() {
  cat <<'EOF'
usage: scripts/ferry.sh build [app] [--debug] [--cuda] [--rebuild-fsd] [--fsd-features LIST] [--zip]

Builds the app into target/<profile>/bundle, with ferry-rules (its script rules,
which Settings > Search puts in Ferry Service's extensions), fsd (as ferry-fsd), PDFium, ffmpeg
and, on macOS, libmtp; what's missing from libs/ is built or fetched first. On Linux, PDFium and
ffmpeg are hard links to libs/, which take no more disk (macOS signs its copies). When Ferry
Service runs the bundle's ferry-fsd and fsd changed, it's restarted on the new one (sudo asks for a
service of the whole computer). On Git Bash this runs ferry.ps1 build.
  --debug             debug build
  --cuda              Find similar pictures' AI model on an NVIDIA GPU (Linux): needs NVIDIA's CUDA
                      toolkit to build; where CUDA or the GPU is missing, the model runs on the CPU
  --rebuild-fsd       rebuild libs/fsd (always a release build, also with --debug) even if it's up to date
  --fsd-features L    fsd's features besides ipc (default http, and cuda where it builds; http,grpc;
                      http,ai: grpc with picture vectors; none)
  --zip               also pack the bundle (.tar.gz on Linux)
fsd gets cuda (gRPC's picture vectors on an NVIDIA GPU) off a Mac when nvcc is on the PATH;
FERRY_FSD_CUDA=0 leaves it out, =1 asks for it. FERRY_FSD=path bundles that fsd instead. On macOS, APPLE_SIGNING_IDENTITY signs (default ad hoc).
EOF
}

usage_build_fs() {
  cat <<'EOF'
usage: scripts/ferry.sh build fs [--no-restart] [--no-bundle | --zip]

Builds fsd, fs and fsd's extensions (release) and bundles them with this script, a sample config
and USAGE.md in target/release/bundle/fs; ./ferry.sh install fs there installs them. An fsd
running from target/release is stopped for the build and started again on the new one. On Git Bash
this runs ferry.ps1 build fs.
  --no-restart   leave that fsd stopped after the build
  --no-bundle    only build, into target/release
  --zip          also pack the folder as a .tar.gz
EOF
}

usage_build_ext() {
  cat <<EOF
usage: scripts/ferry.sh build ext [NAME...] [--debug] [--system | --to DIR]

Builds fsd's extensions and copies each, with its extension.toml, to a folder of its own in fsd's
extensions folder. A file that's already the same is left alone. fsd loads them once its config
names that folder (extensions_dir) and it's restarted.
  NAME       $(addons ext | sed 's/^fs-ext-//' | paste -sd ' ' -) (default: all)
  --debug    debug build
  --system   to the system-wide install's folder, $(fs_ext_dir 1) (sudo asks)
  --to DIR   to this folder instead of $(fs_ext_dir)
On Git Bash this runs ferry.ps1 build ext.
EOF
}

usage_build_db() {
  cat <<EOF
usage: scripts/ferry.sh build db [NAME...] [--debug] [--to DIR]

Builds the database drivers and copies them to Ferry's drivers folder. Turn them on in Settings >
Databases: Ferry turns a driver off when its file changes. One that's already the same is left alone.
  NAME       $(addons db | sed 's/^ferry-db-//' | paste -sd ' ' -) (default: all)
  --debug    debug build
  --to DIR   to this folder instead of
             $(ferry_db_dir)
On Git Bash this runs ferry.ps1 build db.
EOF
}

usage_install() {
  cat <<'EOF'
usage: scripts/ferry.sh install fs [--system] [--uninstall]

Installs the fsd, fs and extensions that build fs made, writes a config that indexes the whole
computer when there's none, and starts fsd as a service (systemd, launchd). In build fs's folder
it installs the programs beside it. On Git Bash this runs ferry.ps1 install fs.
  --system      for the whole computer, in /usr/local/bin (sudo asks); default: ~/.local/bin
  --uninstall   remove the programs, extensions and service; the config and data stay
EOF
}

usage_clean() {
  cat <<'EOF'
usage: scripts/ferry.sh clean [--report | --confirm | --force]

Deletes this repo's build output, and nothing outside the repo: target, crates/ferry-ui/target
(from when the app had its own), web/node_modules and libs. The next build makes or fetches them
again, which takes a while.
A folder that a running program or the fsd service uses is left alone, and so are the configs and
indexes of run (target/ferry-run and ferry-dev). Benchmark results in target go.
Without an option it asks before each folder. On Git Bash this runs ferry.ps1 clean.
  --report    only list the folders and their sizes
  --confirm   ask before each folder (the default)
  --force     delete without asking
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

usage_fuzz() {
  cat <<'EOF'
usage: scripts/ferry.sh fuzz [TARGET...] [--secs N]

Throws damaged files at what reads them (fuzz/), looking for crashes, hangs and wrong results, on
the installed Rust. Targets, all of them unless named: zip packed rar pdf books office heif request nearby.
Several run at the same time, one core each. A file that crashes one is kept in
fuzz/artifacts/TARGET; what a run learns is in fuzz/corpus/TARGET, which the next starts from.
  --secs N   how long each runs (default: 60)
Memory errors in unsafe code are only found by the weekly run on GitHub (fuzz.yml), which has the
address sanitizer. Not on Windows.
EOF
}

usage_run() {
  cat <<'EOF'
usage: scripts/ferry.sh run [app] [--release] [--cuda] [--web] [--rebuild-fsd] [--clean] [--config FILE]
           [--watch DIR] [FOLDER...]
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
  --cuda          Find similar pictures' AI model on an NVIDIA GPU (Linux; needs the CUDA toolkit)
  --web           also open the web page
  --rebuild-fsd   build a debug fsd and run the app with it
  --clean         first delete the debug builds of ferry-core and ferry-ui, which pile up as cargo
                  keeps every old one; every other crate's stay
  --config FILE   default: FS_CONFIG, Ferry's own fsd config, else target/ferry-run/config.toml;
                  with --rebuild-fsd, target/ferry-dev/config.toml
  --watch DIR     what a new target/ferry-run or ferry-dev config watches (default: the repo)
  --no-open       print the page's address only
EOF
}

# --cuda: a Mac has no NVIDIA GPU, and its build runs the model on Metal already.
cuda_only_off_mac() {
  [ "$os" != Darwin ] && return 0
  echo "--cuda is for NVIDIA GPUs on Linux and Windows; on a Mac the model runs on Metal already" >&2
  exit 2
}

# fsd gets `cuda` (its AI vectors for gRPC on an NVIDIA GPU) wherever it can be built: off a Mac,
# with CUDA's toolkit (nvcc) on the PATH. FERRY_FSD_CUDA=0 leaves it out, =1 asks for it anyway.
fsd_cuda() {
  case "${FERRY_FSD_CUDA:-}" in 0) return 1 ;; 1) return 0 ;; esac
  [ "$os" != Darwin ] && command -v nvcc > /dev/null 2>&1
}

# On Git Bash, hands the command over to ferry.ps1; elsewhere it does nothing.
on_windows() {
  [ -n "$ext" ] || return 0
  exec powershell -NoProfile -ExecutionPolicy Bypass -File "$(cygpath -w "$here/ferry.ps1")" "$@"
}

# A folder with something in it (a fetch that failed can leave an empty one).
has() { [ -n "$(ls -A "$1" 2>/dev/null)" ]; }

# The crates of fsd's extensions (ext) or of the database drivers (db), one a line.
addons() {
  local f
  if [ "$1" = ext ]; then
    set -- "$root"/crates/ext/fs-ext-*/extension.toml
  else
    set -- "$root"/crates/db/ferry-db-*/src/main.rs
  fi
  for f in "$@"; do
    [ -f "$f" ] || continue
    f="${f#"$root"/crates/*/}"
    echo "${f%%/*}"
  done
}

# Where install fs puts fsd's extensions: for this user, or with 1 for the whole computer.
fs_ext_dir() {
  if [ "${1:-0}" = 1 ]; then echo /usr/local/lib/fs/extensions; else echo "$HOME/.local/share/fs/extensions"; fi
}

# Where Ferry looks for database drivers (platform::db_ext_dir in ferry-core).
ferry_db_dir() {
  local data="$HOME/Library/Application Support"
  if [ "$os" != Darwin ]; then
    data="$HOME/.local/share"
    case "${XDG_DATA_HOME:-}" in /*) data="$XDG_DATA_HOME" ;; esac
  fi
  echo "$data/ferry-files/db-drivers"
}

# A folder only its owner can write to, as fsd and Ferry want; one that's there is left as it is.
make_dir() { (umask 022 && ${2:-} mkdir -p "$1"); }

# place SRC DEST MODE [sudo]: copies a file unless DEST is the same. Through a rename, as a running
# program can't be written over. Sets placed.
place() {
  local src="$1" dest="$2" mode="$3" sudo="${4:-}"
  placed=0
  if [ -f "$dest" ] && [ ! -L "$dest" ] && cmp -s "$src" "$dest"; then
    $sudo chmod "$mode" "$dest"
    return 0
  fi
  $sudo cp "$src" "$dest.new"
  $sudo chmod "$mode" "$dest.new"
  $sudo mv -f "$dest.new" "$dest"
  placed=1
}

# place_ext NAME PROGRAM TOML DIR [sudo]: an extension, in a folder of its name in DIR. Sets placed.
place_ext() {
  local dir="$4/$1" sudo="${5:-}" changed
  make_dir "$dir" "$sudo"
  $sudo chmod 755 "$dir"
  place "$2" "$dir/$(basename "$2")" 755 "$sudo"
  changed="$placed"
  place "$3" "$dir/extension.toml" 644 "$sudo"
  [ "$changed" = 0 ] || placed=1
}

# fsd in libs/fsd with these features (ipc first): built when missing, older than its crates or
# built with others, or when $2 is 1. Sets fsd_built=1 when it built.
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
  [ -n "$(find "$root/crates/fs-daemon" "$root/crates/fs-common" "$root/crates/fs-protocol" "$root/crates/ferry-zip" \
    "$root/Cargo.lock" -newer "$built" -type f -print -quit)" ]
}

# ── build ─────────────────────────────────────────────────────────────────────

cmd_build() {
  case "${1:-}" in
    app) shift; build_app "$@" ;;
    fs) shift; build_fs "$@" ;;
    ext|db) build_addons "$@" ;;
    web) shift; build_web "$@" ;;
    *) build_app "$@" ;;
  esac
}

# Each in a subshell, so its variables, traps and exits stay its own.
build_app() (
if [ -n "$ext" ] && [ -n "${FERRY_FSD:-}" ]; then FERRY_FSD="$(cygpath -w "$FERRY_FSD")"; fi
on_windows build "$@"
app_dir="$root/crates/ferry-ui"

profile=release
rebuild_fsd=0
fsd_features="http"
! fsd_cuda || fsd_features="http,cuda"
fsd_features_given=0
zip=0
app_features=()
while [ $# -gt 0 ]; do
  case "$1" in
    --debug) profile=debug ;;
    --cuda) cuda_only_off_mac; app_features=(--features cuda) ;;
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
  (cd "$root" && cargo build --release -p ferry-ui ${app_features[@]+"${app_features[@]}"})
else
  (cd "$root" && cargo build -p ferry-ui ${app_features[@]+"${app_features[@]}"})
fi
out="$root/target/$profile"
bundle="$out/bundle"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$app_dir/Cargo.toml" | head -1)"

# The bundle is kept between builds: `put` copies only what changed (size or time; on macOS, where
# copies are signed, a newer source) and `prune` drops what it no longer gets.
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
# fsd, which a service may be running: a new file under its name, as a running program can't be
# written over. Sets fsd_changed.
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
# A file the build writes (Info.plist), replaced only when its text changed.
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
  put "$root/crates/ferry-logic/licenses/rustyfiles-LICENSE.txt" "$to/rustyfiles-LICENSE.txt"
  put "$root/crates/ext/ferry-ext-archive/licenses/rarchive-LICENSE.txt" "$to/rarchive-LICENSE.txt"
}

if [ "$os" = Darwin ]; then
  app="$bundle/Ferry.app"
  put "$out/Ferry" "$app/Contents/MacOS/Ferry"
  put "$out/ferry-rules" "$app/Contents/MacOS/ferry-rules"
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

  # The icon from the 512 px PNG, when that changed (the Dock's is redrawn at launch).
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
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>Folder</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>LSItemContentTypes</key><array><string>public.folder</string></array>
    </dict>
  </array>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>Ferry looks for your other computers here, to send files to them and take files from them.</string>
  <key>NSBonjourServices</key><array><string>_ferry-files._tcp</string></array>
</dict>
</plist>
EOF

  # Inside out: the libraries and ferry-fsd, then the app. Signed ad hoc, it goes without the
  # hardened runtime, which would refuse the libraries it loads.
  id="${APPLE_SIGNING_IDENTITY:--}"
  if [ "$id" = - ]; then
    sign=(codesign --force --sign -)
    fsd_sign=(codesign --force --options runtime --sign -)
  else
    sign=(codesign --force --options runtime --timestamp --sign "$id")
    fsd_sign=("${sign[@]}")
  fi
  # Only when something in it changed, or its signature doesn't hold.
  prune "$app" -not -path '*/_CodeSignature/*'
  if [ "$copied" != 0 ] || [ "$removed" != 0 ] ||
    ! codesign --verify --strict "$app" 2>/dev/null; then
    for lib in "$app/Contents/Frameworks/"*.dylib; do "${sign[@]}" "$lib"; done
    "${fsd_sign[@]}" "$app/Contents/MacOS/ferry-fsd"
    "${sign[@]}" "$app/Contents/MacOS/ferry-rules"
    "${sign[@]}" "$app"
    codesign --verify --strict "$app"
  fi
  restart_service "$app/Contents/MacOS/ferry-fsd"
  report "$app"
else
  dir="$bundle/Ferry"
  put "$out/Ferry$ext" "$dir/Ferry$ext"
  put "$out/ferry-rules$ext" "$dir/ferry-rules$ext"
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

# fsd, fs and fsd's extensions, in release mode. An fsd running from target/release is stopped, then
# started again on the new build with the same config; with 1, it's left stopped.
build_fs_release() (
cd "$root"
release="$root/target/release/fsd"
running=""
config=""
for pid in $(pgrep -x fsd || true); do
  cmd="$(ps -o command= -p "$pid" 2>/dev/null || true)"
  case "$cmd" in
    "$release "* | "target/release/fsd "*)
      running="$pid"
      config="$(sed -nE 's/.*(--config|-c) +([^ ]+).*/\2/p' <<<"$cmd")"
      ;;
  esac
done
if [ -n "$running" ]; then
  echo "==> fsd from target/release is running; stopping it for the build"
  FS_FORCE=1 FS_PIDS="$running" scripts/fsd.sh stop
fi

packages=(-p fs-daemon -p fs-cli)
for crate in $(addons ext); do packages+=(-p "$crate"); done
! fsd_cuda || packages+=(--features fs-daemon/cuda)
echo "==> Building fsd, fs and fsd's extensions (release)"
status=0
cargo build --release "${packages[@]}" || status=$?

if [ -n "$running" ] && [ "$1" != 1 ]; then
  echo "==> Starting fsd again"
  FS_BIN="$release" FS_CONFIG="${config:-${FS_CONFIG:-}}" scripts/fsd.sh start
fi
exit "$status")

build_fs() (
on_windows build fs "$@"
release="$root/target/release"

no_restart=0
bundle=1
zip=0
for a in "$@"; do
  case "$a" in
    --no-restart) no_restart=1 ;;
    --no-bundle) bundle=0 ;;
    --zip) zip=1 ;;
    -h|--help) usage_build_fs; exit 0 ;;
    *) echo "unknown option: $a" >&2; exit 2 ;;
  esac
done
if [ "$bundle" = 0 ] && [ "$zip" = 1 ]; then
  echo "--zip packs the bundle, so it can't go with --no-bundle" >&2
  exit 2
fi

build_fs_release "$no_restart"
if [ "$bundle" = 0 ]; then
  echo "==> Built: $release/fsd, fs and the extensions"
  exit 0
fi

version="$(sed -nE 's/^version = "(.*)"/\1/p' "$root/crates/fs-daemon/Cargo.toml" | head -1)"
dir="$release/bundle/fs"
echo "==> Bundling fs $version in $dir"
rm -rf "$dir"
mkdir -p "$dir"
cp "$release/fsd" "$release/fs" "$dir/"
for crate in $(addons ext); do
  place_ext "${crate#fs-ext-}" "$release/$crate" "$root/crates/ext/$crate/extension.toml" "$dir/extensions"
done
cp "$here/ferry.sh" "$dir/"
cp "$root/scripts/config.default.toml" "$dir/config.example.toml"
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

# build_addons ext|db [NAME...]: builds fsd's extensions or the database drivers into the folder
# they're loaded from.
build_addons() (
kind="$1"
on_windows build "$@"
shift
case "$kind" in
  ext) prefix=fs-ext- ;;
  db) prefix=ferry-db- ;;
esac

profile=release
system=0
to=""
crates=()
while [ $# -gt 0 ]; do
  case "$1" in
    --debug) profile=debug ;;
    --system)
      [ "$kind" = ext ] || { echo "--system is for build ext: the drivers folder is this user's" >&2; exit 2; }
      system=1 ;;
    --to)
      [ -n "${2:-}" ] || { echo "--to needs a folder" >&2; exit 2; }
      to="$2"; shift ;;
    --to=?*) to="${1#*=}" ;;
    -h|--help) "usage_build_$kind"; exit 0 ;;
    -*) echo "unknown option: $1" >&2; exit 2 ;;
    *)
      crate="$prefix${1#"$prefix"}"
      if ! addons "$kind" | grep -Fxq -- "$crate"; then
        echo "build $kind: there's no $1. There is: $(addons "$kind" | sed "s/^$prefix//" | paste -sd ' ' -)" >&2
        exit 2
      fi
      crates+=("$crate") ;;
  esac
  shift
done
if [ "$system" = 1 ] && [ -n "$to" ]; then
  echo "--system and --to both name the folder: give one of them" >&2
  exit 2
fi
if [ ${#crates[@]} = 0 ]; then
  while IFS= read -r crate; do crates+=("$crate"); done < <(addons "$kind")
fi

sudo=""
if [ -n "$to" ]; then
  make_dir "$to"
  to="$(cd "$to" && pwd)"
elif [ "$kind" = ext ]; then
  to="$(fs_ext_dir "$system")"
  [ "$system" = 0 ] || sudo=sudo
else
  to="$(ferry_db_dir)"
fi

build=(cargo build)
[ "$profile" = debug ] || build+=(--release)
for crate in "${crates[@]}"; do build+=(-p "$crate"); done
echo "==> Building ${crates[*]} ($profile)"
(cd "$root" && "${build[@]}")

echo "==> Copying to $to"
make_dir "$to" "$sudo"
changed=0
for crate in "${crates[@]}"; do
  name="${crate#"$prefix"}"
  if [ "$kind" = ext ]; then
    place_ext "$name" "$root/target/$profile/$crate" "$root/crates/ext/$crate/extension.toml" "$to" "$sudo"
  else
    place "$root/target/$profile/$crate" "$to/$crate" 755
  fi
  if [ "$placed" = 1 ]; then
    changed=1
    echo "$name: copied"
  else
    echo "$name: unchanged"
  fi
done

if [ "$kind" = ext ]; then
  echo "==> fsd loads them when its config has this line above its first [section]:"
  echo "      extensions_dir = \"$to\""
  echo "    and an [extensions.NAME] section for each (an example is in crates/ext/${crates[0]}/config.toml)."
  [ "$changed" = 0 ] || echo "    Restart fsd to run what was copied."
elif [ "$changed" = 1 ]; then
  echo "==> Turn on what was copied in Ferry's Settings > Databases."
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
# npm install writes this file: it's older than package.json only when that changed since.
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
on_windows libs "$@"
# Each in a subshell, so its trap and exits stay its own.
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
  # The licenses of what PDFium is built with, in one file for the bundle.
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
  # Shared LGPL libraries only (no programs, avdevice or avfilter), nothing from Homebrew, finding
  # each other by @loader_path.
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
    # Named lib<name>.<major>.dylib, as the libraries and libav.rs load them, not the symlinks.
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
  # ffmpeg, ffprobe and their shared libraries, without ffplay, the docs and the headers.
  for f in "$top"/bin/*; do
    [ "$(basename "$f")" = ffplay ] || cp "$f" "$out/bin/"
  done
  mkdir -p "$out/lib"
  cp -P "$top"/lib/*.so* "$out/lib/"
  cp "$top/LICENSE.txt" "$out/FFmpeg-LICENSE.txt"
  echo "$asset" > "$out/VERSION.txt"
  echo "ffmpeg $series ready in $out."
)

# Homebrew's libmtp and libusb (LGPL-2.1, with licenses) for the macOS bundle: libmtp pointed at the
# libusb beside it, both signed again ad hoc.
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
    "$root"/crates/ferry-zip/src "$root"/crates/ferry-zip/Cargo.toml)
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
# watching $1). With $2 as 1: the one given or target/ferry-dev's, with a socket of its own.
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
      # Not in target/: a socket's path is limited to about 100 characters.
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

# A key's value in the config file, else fsd's default (config.rs): for an fsd that is a system
# service, which shows its config over IPC only to an administrator.
file_value() {
  local section="" name="$1" found
  case "$1" in *.*) section="${1%%.*}" name="${1#*.}" ;; esac
  found="$(awk -v s="$section" -v n="$name" '
    /^[ \t]*\[/ { t = $0; gsub(/^[ \t]*\[|\].*$/, "", t); gsub(/^[ \t]+|[ \t]+$/, "", t); here = (t == s); next }
    (here || s == "") && $0 ~ "^[ \t]*" n "[ \t]*=" {
      v = $0; sub(/^[^=]*=[ \t]*/, "", v); sub(/[ \t]*#.*$/, "", v); gsub(/^["\x27]|["\x27][ \t]*$/, "", v); print v; exit
    }' "$config")"
  if [ -n "$found" ]; then echo "$found"; return; fi
  case "$1" in
    api.rest_bind) echo 127.0.0.1 ;;
    api.rest_port) echo 7700 ;;
    api.rest_enabled) echo true ;;
  esac
}

# A key's value as the running fsd has it, without quotes; empty when no fsd answers.
value() {
  local out
  if out="$("${fs[@]}" config get "$1" 2>/dev/null)" && [ -n "$out" ]; then
    echo "$out" | head -1 | sed -E 's/  \(default\)$//; s/^"(.*)"$/\1/'
  elif running; then
    file_value "$1"
  fi
}

# Whether an fsd answers on the config's socket. `fs info`, as any user may ask a service it.
running() { "${fs[@]}" info >/dev/null 2>&1; }

# What fs says when the fsd on this config speaks another protocol (an older service, say), which
# `running` can't tell from none; empty otherwise. A new fsd started beside it would stop at once.
# The pid of the fsd daemon running on this config, from the process list: one speaking another
# protocol doesn't answer `fs info`.
config_pid() {
  ps -axo pid=,args= | grep -F -- "--config $config daemon" | grep -v grep | awk '{print $1}' | head -1
}

other_version() {
  "${fs[@]}" config get data_dir 2>&1 >/dev/null | grep -F 'protocol version' | head -1 || true
}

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

# Starts the fsd program $1 on the config and sets `pid`. With keep as $2, it outlives the command
# and logs only to its log_dir; otherwise it's stopped at the end.
start_fsd() {
  if [ "${2:-}" = keep ]; then
    nohup "$1" --config "$config" daemon >/dev/null 2>&1 &
    pid=$!
    # Not left behind by a start that failed.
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

# Stops the running fsd if it's the program $1, to start again from the new build; only warns about
# another (Ferry's service, say).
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

# Deletes the debug builds of ferry-core and ferry-ui, and no other crate's: an fsd running from the
# same folder keeps its program.
clean_own_builds() {
  local debug=target/debug in_use real name
  [ -d "$root/$debug" ] || return 0
  real="$(cd "$root" && pwd -P)"
  in_use="$(programs_in_use)"
  for name in Ferry ferry-rules; do
    if grep -qF -e "$real/$debug/$name" -e "$root/$debug/$name" <<<"$in_use"; then
      echo "==> $debug/$name is running, so the debug builds aren't cleaned"
      return 0
    fi
  done
  echo "==> Deleting the old debug builds of Ferry's crates ($debug)"
  (cd "$root" && cargo clean --profile dev -p ferry-core -p ferry-ui) ||
    echo "warning: not all of them could be deleted" >&2
}

run_app() (
release=0
clean=0
with_page=0
rebuild_fsd=0
config=""
watch="$root"
folders=()
app_features=()
while [ $# -gt 0 ]; do
  case "$1" in
    --release) release=1; shift ;;
    --cuda) cuda_only_off_mac; app_features=(--features cuda); shift ;;
    --web) with_page=1; shift ;;
    --rebuild-fsd) rebuild_fsd=1; shift ;;
    --clean) clean=1; shift ;;
    --config) config="$2"; shift 2 ;;
    --watch) watch="$2"; shift 2 ;;
    -h|--help) usage_run; exit 0 ;;
    --) shift; folders+=("$@"); break ;;
    -*) echo "unknown option: $1" >&2; exit 2 ;;
    *) folders+=("$1"); shift ;;
  esac
done

[ "$clean" = 0 ] || clean_own_builds
web_fresh
# What a debug build looks for in libs/ (a release build looks in its bundle: ferry.sh build).
if [ "$rebuild_fsd" != 1 ]; then
  if fsd_cuda; then build_fsd ipc,http,cuda; else build_fsd ipc,http; fi
fi
has "$libs/pdfium" || cmd_libs pdfium
if [ "$os" = Darwin ]; then
  compgen -G "$libs/ffmpeg/lib/libavformat.*.dylib" > /dev/null || cmd_libs ffmpeg ||
    echo "Running without ffmpeg: videos need an ffmpeg on this Mac." >&2
else
  has "$libs/ffmpeg" || cmd_libs ffmpeg
fi

find_config "$watch" "$rebuild_fsd"
fs_cli
ipc_line="$(grep -E '^ipc_path *=' "$config" | head -1 || true)" # often not set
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
    echo "another fsd runs on $config: stop it, or leave --config out." >&2
    echo "If that file is another fsd's settings (Ferry Service's, say), delete it, and run writes a new one." >&2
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
elif [ -n "$(other_version)" ]; then
  echo "warning: the fsd on this config (pid $(config_pid)) is another build: $(other_version | sed 's/^config error: //')" >&2
  echo "         No second fsd is started on its index. If it's Ferry Service, install it again in" >&2
  echo "         Ferry's Settings > Search to run this build; --rebuild-fsd runs a debug fsd on its own" >&2
  echo "         index and pipe instead." >&2
  with_page=0
else
  echo "==> fsd isn't running on this config: starting libs/fsd/bin/fsd"
  start_fsd "$libs/fsd/bin/fsd$ext" keep
fi
[ "$with_page" = 0 ] || show_page || echo "Running the app without the web page." >&2

echo "==> Ferry"
cd "$root"
if [ "$release" = 1 ]; then
  cargo run --release -p ferry-ui ${app_features[@]+"${app_features[@]}"} -- ${folders[@]+"${folders[@]}"}
else
  cargo run -p ferry-ui ${app_features[@]+"${app_features[@]}"} -- ${folders[@]+"${folders[@]}"}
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
elif [ -n "$(other_version)" ]; then
  echo "the fsd on this config (pid $(config_pid)) is another build: $(other_version | sed 's/^config error: //')" >&2
  echo "Install it again (Ferry's Settings > Search), or give run web another --config." >&2
  exit 1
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

# ── install ───────────────────────────────────────────────────────────────────

# fs's programs, extensions, a config and a service: systemd's fs, or launchd's com.fs.daemon.
cmd_install() (
on_windows install "$@"
case "${1:-}" in
  fs) shift ;;
  -h|--help) usage_install; exit 0 ;;
  *) echo "install what? scripts/ferry.sh install fs" >&2; exit 2 ;;
esac
system=0
uninstall=0
for a in "$@"; do
  case "$a" in
    --system) system=1 ;;
    --uninstall) uninstall=1 ;;
    -h|--help) usage_install; exit 0 ;;
    *) echo "unknown option: $a" >&2; exit 2 ;;
  esac
done

if [ "$system" = 1 ]; then
  bin_dir="/usr/local/bin"
  config_dir="/etc/fs"
  data_dir="/var/lib/fs"
  log_dir="/var/log/fs"
  sudo=sudo
else
  bin_dir="$HOME/.local/bin"
  config_dir="$HOME/.config/fs"
  data_dir="$HOME/.local/share/fs"
  log_dir="$HOME/.local/state/fs/logs"
  sudo=""
fi
ext_dir="$(fs_ext_dir "$system")"
config="$config_dir/config.toml"

if [ "$uninstall" = 1 ]; then
  case "$os" in
    Linux)
      if [ "$system" = 1 ]; then
        $sudo systemctl disable --now fs 2>/dev/null || true
        $sudo rm -f /etc/systemd/system/fs.service
        $sudo systemctl daemon-reload
      else
        systemctl --user disable --now fs 2>/dev/null || true
        rm -f "$HOME/.config/systemd/user/fs.service"
        systemctl --user daemon-reload 2>/dev/null || true
      fi
      ;;
    Darwin)
      if [ "$system" = 1 ]; then
        plist="/Library/LaunchDaemons/com.fs.daemon.plist"
        domain=system
      else
        plist="$HOME/Library/LaunchAgents/com.fs.daemon.plist"
        domain="gui/$(id -u)"
      fi
      $sudo launchctl bootout "$domain" "$plist" 2>/dev/null || true
      $sudo rm -f "$plist"
      ;;
  esac
  $sudo rm -f "$bin_dir/fsd" "$bin_dir/fs"
  $sudo rm -rf "$ext_dir"
  echo "==> Removed $bin_dir/fsd, $bin_dir/fs, $ext_dir and the service."
  echo "==> Config and data left in place: $config_dir, $data_dir"
  exit 0
fi

# The programs beside this script, in build fs's folder; else the repo's release build.
if bundled; then from="$here"; else from="$root/target/release"; fi
if [ ! -x "$from/fsd" ] || [ ! -x "$from/fs" ]; then
  echo "There's no fsd and fs in $from. Run scripts/ferry.sh build fs first." >&2
  exit 1
fi

echo "==> Installing fsd and fs to $bin_dir"
$sudo mkdir -p "$bin_dir" "$config_dir" "$data_dir" "$log_dir"
place "$from/fsd" "$bin_dir/fsd" 755 "$sudo"
place "$from/fs" "$bin_dir/fs" 755 "$sudo"

names=""
if bundled; then
  for toml in "$here"/extensions/*/extension.toml; do
    [ -f "$toml" ] || continue
    name="$(basename "$(dirname "$toml")")"
    place_ext "$name" "$(dirname "$toml")/fs-ext-$name" "$toml" "$ext_dir" "$sudo"
    names="$names $name"
  done
else
  for crate in $(addons ext); do
    [ -x "$from/$crate" ] || continue
    place_ext "${crate#fs-ext-}" "$from/$crate" "$root/crates/ext/$crate/extension.toml" "$ext_dir" "$sudo"
    names="$names ${crate#fs-ext-}"
  done
fi
if [ -n "$names" ]; then
  $sudo chmod 755 "$ext_dir"
  echo "==> Installed extensions to $ext_dir:$names"
  echo "==> To enable them, set extensions_dir = \"$ext_dir\" above the config's first [section] and add an [extensions.NAME] section for each (USAGE.md)"
fi

if [ ! -f "$config" ]; then
  # The whole machine (every mount), without pseudo-filesystems and churn. fsd leaves its own data
  # and logs out by itself.
  case "$os" in
    Darwin)
      exclude='"/System/**", "/private/var/**", "/private/tmp/**", "/Volumes/**", "/dev/**", "/cores/**", "/.Spotlight-V100/**", "/.fseventsd/**"'
      ;;
    *)
      exclude='"/proc/**", "/sys/**", "/dev/**", "/run/**", "/tmp/**", "/var/tmp/**", "/var/cache/**", "/var/lib/docker/**", "/var/lib/containerd/**", "/lost+found", "/snap/**", "/var/snap/**", "/mnt/**", "/media/**"'
      ;;
  esac
  echo "==> Writing default config to $config, indexing / (edit watch_paths to change that)"
  $sudo tee "$config" > /dev/null <<EOF
# fs config - written by ferry.sh install fs.
# It indexes the whole machine. Edit watch_paths to change that, then run:
#   fsd --config $config validate-config

watch_paths = ["/"]
data_dir    = "$data_dir"
log_dir     = "$log_dir"

[exclusions]
path_patterns = [$exclude]

[api]
rest_port = 7700
grpc_port = 7701
EOF
else
  echo "==> Config already exists at $config, leaving it untouched"
fi

case "$os" in
  Linux)
    if ! command -v systemctl >/dev/null 2>&1; then
      echo "==> systemctl not found; skipping the service. Start fsd with: $bin_dir/fsd --config $config daemon"
    else
      if [ "$system" = 1 ]; then
        unit_dir="/etc/systemd/system"
        systemctl="$sudo systemctl"
        wanted_by=multi-user.target
      else
        unit_dir="$HOME/.config/systemd/user"
        systemctl="systemctl --user"
        wanted_by=default.target
        mkdir -p "$unit_dir"
      fi
      echo "==> Writing systemd unit to $unit_dir/fs.service"
      $sudo tee "$unit_dir/fs.service" > /dev/null <<EOF
[Unit]
Description=Fs Daemon
After=network.target

[Service]
Type=notify
ExecStart=$bin_dir/fsd --config $config daemon
Restart=on-failure

[Install]
WantedBy=$wanted_by
EOF
      $systemctl daemon-reload
      $systemctl enable --now fs
      echo "==> Service started. Check with: $systemctl status fs"
    fi
    ;;
  Darwin)
    label="com.fs.daemon"
    if [ "$system" = 1 ]; then
      plist_dir="/Library/LaunchDaemons"
      domain=system
    else
      plist_dir="$HOME/Library/LaunchAgents"
      domain="gui/$(id -u)"
      mkdir -p "$plist_dir"
    fi
    plist="$plist_dir/$label.plist"
    echo "==> Writing launchd plist to $plist"
    $sudo tee "$plist" > /dev/null <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN"
    "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>$label</string>
    <key>ProgramArguments</key>
    <array>
        <string>$bin_dir/fsd</string>
        <string>--config</string>
        <string>$config</string>
        <string>daemon</string>
    </array>
    <key>RunAtLoad</key><true/>
    <key>KeepAlive</key><true/>
    <key>StandardOutPath</key><string>$log_dir/stdout.log</string>
    <key>StandardErrorPath</key><string>$log_dir/stderr.log</string>
</dict>
</plist>
EOF
    $sudo launchctl bootout "$domain" "$plist" 2>/dev/null || true
    $sudo launchctl bootstrap "$domain" "$plist"
    echo "==> Service loaded. Check with: launchctl list | grep $label"
    ;;
  *)
    echo "==> Unrecognized platform '$os'; skipping the service. Start fsd with: $bin_dir/fsd --config $config daemon"
    ;;
esac

echo "==> Install complete. Edit $config, then validate with:"
echo "      $bin_dir/fsd --config $config validate-config")

# ── clean ─────────────────────────────────────────────────────────────────────

# The programs and libraries in use, and the programs fsd's services run, one a line.
programs_in_use() {
  local name
  ps -axo comm= || true
  if command -v lsof >/dev/null; then lsof -w -d txt,mem -Fn | sed -n 's/^n//p' || true; fi
  if [ "$os" = Darwin ]; then
    for name in fs.fsd com.fs.daemon; do
      launchctl print "gui/$(id -u)/$name" 2>/dev/null | grep 'program = ' || true
      launchctl print "system/$name" 2>/dev/null | grep 'program = ' || true
    done
  else
    for name in /proc/[0-9]*/exe; do readlink "$name" 2>/dev/null || true; done
    if command -v systemctl >/dev/null; then
      for name in fsd fs; do
        systemctl --user show -p ExecStart "$name.service" 2>/dev/null || true
        systemctl --system show -p ExecStart "$name.service" 2>/dev/null || true
      done
    fi
  fi
}

# Deletes build output, only ever in the folders listed here, all in this repo.
cmd_clean() (
on_windows clean "$@"
mode=""
for a in "$@"; do
  case "$a" in
    --report|--confirm|--force)
      [ -z "$mode" ] || { echo "pass only one of --report, --confirm, --force" >&2; exit 2; }
      mode="${a#--}"
      ;;
    -h|--help) usage_clean; exit 0 ;;
    *) echo "unknown option: $a" >&2; exit 2 ;;
  esac
done
mode="${mode:-confirm}"

# Without links, as lsof names them.
real="$(cd "$root" && pwd -P)"
in_use="$(programs_in_use)"
keep=(! -name ferry-run ! -name ferry-dev)
failed=0
for name in target fuzz/target crates/ferry-ui/target web/node_modules libs; do
  dir="$real/$name"
  if [ -L "$dir" ]; then
    echo "$name: a link to another folder, left alone"
    continue
  fi
  if [ ! -d "$dir" ] || [ -z "$(find "$dir" -mindepth 1 -maxdepth 1 "${keep[@]}" -print)" ]; then
    echo "$name: nothing to delete"
    continue
  fi
  echo "$name: $(du -sh "$dir" 2>/dev/null | awk '{print $1}')"
  if grep -qF -e "$dir/" -e "$root/$name/" <<<"$in_use"; then
    echo "  in use by a running program or the fsd service: left alone"
    continue
  fi
  [ "$mode" != report ] || continue
  if [ "$mode" = confirm ]; then
    read -r -p "  Delete it? [y/N] " answer || answer=""
    case "$answer" in [Yy]) ;; *) echo "  kept"; continue ;; esac
  fi
  if find "$dir" -mindepth 1 -maxdepth 1 "${keep[@]}" -exec rm -rf {} +; then
    echo "  deleted"
  else
    echo "  not all of it could be deleted" >&2
    failed=1
  fi
done
exit "$failed")

cmd_fuzz() (
if [ -n "$ext" ]; then
  echo "fuzz: runs on macOS and Linux only" >&2
  exit 2
fi
all="zip packed rar pdf books office heif request nearby"
secs=60
targets=()
while [ $# -gt 0 ]; do
  case "$1" in
    -h|--help) usage_fuzz; exit ;;
    --secs) secs="${2:-}"; shift 2 || { echo "fuzz: --secs needs a number" >&2; exit 2; } ;;
    *)
      case " $all " in
        *" $1 "*) targets+=("$1") ;;
        *) echo "fuzz: no target called $1 (there are: $all)" >&2; exit 2 ;;
      esac
      shift
      ;;
  esac
done
case "$secs" in ''|*[!0-9]*) echo "fuzz: --secs needs a number" >&2; exit 2 ;; esac
[ ${#targets[@]} -gt 0 ] || read -r -a targets <<<"$all"

fuzz="$root/fuzz"
host="$(rustc -vV | sed -n 's/^host: //p')"
# What cargo-fuzz passes, without the address sanitizer, which needs a nightly Rust.
flags="--cfg=fuzzing -Cpasses=sancov-module -Cllvm-args=-sanitizer-coverage-level=4"
flags="$flags -Cllvm-args=-sanitizer-coverage-inline-8bit-counters"
flags="$flags -Cllvm-args=-sanitizer-coverage-pc-table"
flags="$flags -Cllvm-args=-sanitizer-coverage-trace-compares -Ccodegen-units=1"
# On a Mac, a library built as a dynamic one finds libFuzzer's functions only later.
[ "$os" != Darwin ] || flags="$flags -Clink-arg=-Wl,-undefined,dynamic_lookup"

cargo run --quiet --locked --manifest-path "$fuzz/Cargo.toml" -p ferry-fuzz-seeds
bins=()
for t in "${targets[@]}"; do bins+=(--bin "$t"); done
# --target keeps the flags away from build scripts and macros.
RUSTFLAGS="$flags" cargo build --release --locked --manifest-path "$fuzz/Cargo.toml" \
  --target "$host" "${bins[@]}"

pids=()
trap 'kill ${pids[@]+"${pids[@]}"} 2>/dev/null || true' EXIT
for t in "${targets[@]}"; do
  mkdir -p "$fuzz/corpus/$t" "$fuzz/artifacts/$t"
  "$fuzz/target/$host/release/$t" "$fuzz/corpus/$t" -max_total_time="$secs" -timeout=30 \
    -rss_limit_mb=2048 -max_len=65536 -print_final_stats=1 \
    -artifact_prefix="$fuzz/artifacts/$t/" > "$fuzz/artifacts/$t.log" 2>&1 &
  pids+=($!)
done
echo "Running ${targets[*]} for $secs s each. Logs: fuzz/artifacts/TARGET.log"
failed=0
for i in "${!targets[@]}"; do
  t="${targets[$i]}"
  if wait "${pids[$i]}"; then
    echo "$t: no crash in $(sed -n 's/^stat::number_of_executed_units: *//p' "$fuzz/artifacts/$t.log") runs"
  else
    failed=1
    echo "$t: stopped by a file" >&2
    grep -aE 'panicked|^ERROR|^SUMMARY|Test unit written' -A1 "$fuzz/artifacts/$t.log" | head -20 >&2 || true
  fi
done
exit "$failed")

# Whether this is the copy in build fs's folder, beside the programs it installs.
bundled() { [ -f "$here/fsd$ext" ]; }

case "${1:-}" in
  build|libs|run|fuzz|clean)
    if bundled; then
      echo "This copy of ferry.sh came with fs and only installs it: ./ferry.sh install fs" >&2
      exit 2
    fi
    ;;
esac
case "${1:-}" in
  build) shift; cmd_build "$@" ;;
  libs) shift; cmd_libs "$@" ;;
  run) shift; cmd_run "$@" ;;
  install) shift; cmd_install "$@" ;;
  fuzz) shift; cmd_fuzz "$@" ;;
  clean) shift; cmd_clean "$@" ;;
  ""|-h|--help|help) usage ;;
  *) echo "ferry.sh: no command called $1" >&2; usage >&2; exit 2 ;;
esac
