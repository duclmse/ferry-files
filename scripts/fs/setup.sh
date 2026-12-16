#!/usr/bin/env bash
# Building, installing and cleaning up, one subcommand each:
#
#   scripts/fs/setup.sh build [cargo args]                  fsd, fs and sftpd, release mode
#   scripts/fs/setup.sh install [--system] [--uninstall]    the binaries, a config and a service
#   scripts/fs/setup.sh clean [--report|--confirm|--force]  disk cleanup for a dev machine
#
# Each subcommand's options are described above its function below.

# --------------------------------------------------------------- build
# build: fsd, fs and the sftpd extension in release mode. Extra arguments go to
# cargo, e.g. scripts/fs/setup.sh build -p some-other-extension
#
# An fsd running from target/release is stopped first (scripts/fs/fsd.sh stop) and
# started again after with the same config (scripts/fs/fsd.sh start), so it runs
# the new build. FS_NO_RESTART=1 leaves it stopped.
cmd_build() {
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

release="$(pwd)/target/release/fsd"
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
    FS_FORCE=1 FS_PIDS="$running" scripts/fs/fsd.sh stop
fi

echo "==> Building fsd + fs + sftpd (release)"
status=0
cargo build --release -p fs-daemon -p fs-cli -p fs-ext-sftpd "$@" || status=$?

if [ -n "$running" ] && [ "${FS_NO_RESTART:-0}" != 1 ]; then
    echo "==> Starting fsd again"
    FS_BIN="$release" FS_CONFIG="${config:-${FS_CONFIG:-}}" scripts/fs/fsd.sh start
fi

[ "$status" = 0 ] || exit "$status"
echo "==> Done: target/release/fsd, target/release/fs, target/release/fs-ext-sftpd"
}

# ------------------------------------------------------------- install
# install: the fs binaries, a default config, and (where available) an
# OS service definition (systemd on Linux, launchd on macOS). The binaries are
# setup.sh build's, or those of the folder scripts/ferry.sh build fs bundles them in
# (this script is in it, beside fsd), as setup.ps1 install does on Windows.
#
# Usage:
#   scripts/fs/setup.sh install                 # user install (~/.local/bin, no sudo)
#   scripts/fs/setup.sh install --system        # system-wide install (requires sudo)
#   scripts/fs/setup.sh install --uninstall     # reverse a previous install
#   scripts/fs/setup.sh install --system --uninstall
cmd_install() {
set -euo pipefail
# Where the programs come from: the bundle this script is in, else the repo's release build.
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if [ -x "$here/fsd" ]; then
    FROM="$here"
    SFTPD_FROM="$here/extensions/sftpd"
else
    cd "$here/../.."
    FROM="target/release"
    SFTPD_FROM=""
fi

SYSTEM=0
UNINSTALL=0
for arg in "$@"; do
    case "$arg" in
        --system)    SYSTEM=1 ;;
        --uninstall) UNINSTALL=1 ;;
        *) echo "unknown argument: $arg" >&2; exit 1 ;;
    esac
done

os="$(uname -s)"

if [ "$SYSTEM" -eq 1 ]; then
    BIN_DIR="/usr/local/bin"
    CONFIG_DIR="/etc/fs"
    DATA_DIR="/var/lib/fs"
    LOG_DIR="/var/log/fs"
    EXT_DIR="/usr/local/lib/fs/extensions"
    SUDO="sudo"
else
    BIN_DIR="$HOME/.local/bin"
    CONFIG_DIR="$HOME/.config/fs"
    DATA_DIR="$HOME/.local/share/fs"
    LOG_DIR="$HOME/.local/state/fs/logs"
    EXT_DIR="$HOME/.local/share/fs/extensions"
    SUDO=""
fi

CONFIG_FILE="$CONFIG_DIR/config.toml"
BIN_PATH="$BIN_DIR/fsd"
CLIENT_PATH="$BIN_DIR/fs"

# ---------------------------------------------------------------------------
# Uninstall
# ---------------------------------------------------------------------------
if [ "$UNINSTALL" -eq 1 ]; then
    case "$os" in
        Linux)
            if [ "$SYSTEM" -eq 1 ]; then
                UNIT="/etc/systemd/system/fs.service"
                $SUDO systemctl disable --now fs 2>/dev/null || true
                $SUDO rm -f "$UNIT"
                $SUDO systemctl daemon-reload
            else
                UNIT="$HOME/.config/systemd/user/fs.service"
                systemctl --user disable --now fs 2>/dev/null || true
                rm -f "$UNIT"
                systemctl --user daemon-reload 2>/dev/null || true
            fi
            ;;
        Darwin)
            if [ "$SYSTEM" -eq 1 ]; then
                PLIST="/Library/LaunchDaemons/com.fs.daemon.plist"
                $SUDO launchctl bootout system "$PLIST" 2>/dev/null || true
                $SUDO rm -f "$PLIST"
            else
                PLIST="$HOME/Library/LaunchAgents/com.fs.daemon.plist"
                launchctl bootout "gui/$(id -u)" "$PLIST" 2>/dev/null || true
                rm -f "$PLIST"
            fi
            ;;
    esac
    $SUDO rm -f "$BIN_PATH" "$CLIENT_PATH"
    $SUDO rm -rf "$EXT_DIR"
    echo "==> Removed $BIN_PATH, $CLIENT_PATH and the service definition."
    echo "==> Config and data left in place: $CONFIG_DIR, $DATA_DIR"
    exit 0
fi

# ---------------------------------------------------------------------------
# Install
# ---------------------------------------------------------------------------
if [ ! -x "$FROM/fsd" ]; then
    echo "$FROM/fsd not found. Run scripts/fs/setup.sh build first." >&2
    exit 1
fi

echo "==> Installing binaries to $BIN_DIR"
$SUDO mkdir -p "$BIN_DIR" "$CONFIG_DIR" "$DATA_DIR" "$LOG_DIR"
$SUDO cp "$FROM/fsd" "$BIN_PATH"
$SUDO chmod 755 "$BIN_PATH"
$SUDO cp "$FROM/fs" "$CLIENT_PATH"
$SUDO chmod 755 "$CLIENT_PATH"

if [ -n "$SFTPD_FROM" ]; then
    SFTPD_BIN="$SFTPD_FROM/fs-ext-sftpd"
    SFTPD_TOML="$SFTPD_FROM/extension.toml"
else
    SFTPD_BIN="target/release/fs-ext-sftpd"
    SFTPD_TOML="crates/fs-ext-sftpd/extension.toml"
fi
if [ -x "$SFTPD_BIN" ]; then
    echo "==> Installing sftpd extension to $EXT_DIR/sftpd"
    $SUDO mkdir -p "$EXT_DIR/sftpd"
    $SUDO chmod 755 "$EXT_DIR" "$EXT_DIR/sftpd"
    $SUDO cp "$SFTPD_BIN" "$SFTPD_TOML" "$EXT_DIR/sftpd/"
    $SUDO chmod 755 "$EXT_DIR/sftpd/fs-ext-sftpd"
    $SUDO chmod 644 "$EXT_DIR/sftpd/extension.toml"
    echo "==> To enable it, set extensions_dir = \"$EXT_DIR\" and add an [extensions.sftpd] section (see crates/fs-ext-sftpd/config.toml)"
fi

if [ ! -f "$CONFIG_FILE" ]; then
    # Indexes the whole machine (every mount, as Windows' every-drive default does), minus the
    # pseudo-filesystems and churn that aren't real files to find. fsd already keeps its own
    # data_dir/log_dir out regardless of these patterns.
    case "$os" in
        Darwin)
            EXCLUDE='"/System/**", "/private/var/**", "/private/tmp/**", "/Volumes/**", "/dev/**", "/cores/**", "/.Spotlight-V100/**", "/.fseventsd/**"'
            ;;
        *)
            EXCLUDE='"/proc/**", "/sys/**", "/dev/**", "/run/**", "/tmp/**", "/var/tmp/**", "/var/cache/**", "/var/lib/docker/**", "/var/lib/containerd/**", "/lost+found", "/snap/**", "/var/snap/**", "/mnt/**", "/media/**"'
            ;;
    esac
    echo "==> Writing default config to $CONFIG_FILE, indexing / (edit watch_paths to change that)"
    $SUDO tee "$CONFIG_FILE" > /dev/null <<EOF
# fs config - generated by scripts/fs/setup.sh install.
# It indexes the whole machine. Edit watch_paths to change that, then run:
#   fsd --config $CONFIG_FILE validate-config

watch_paths = ["/"]
data_dir    = "$DATA_DIR"
log_dir     = "$LOG_DIR"

[exclusions]
path_patterns = [$EXCLUDE]

[api]
rest_port = 7700
grpc_port = 7701
EOF
else
    echo "==> Config already exists at $CONFIG_FILE, leaving it untouched"
fi

case "$os" in
    Linux)
        if ! command -v systemctl >/dev/null 2>&1; then
            echo "==> systemctl not found; skipping service setup. Use scripts/fs/fsd.sh run (or start) to start fs."
        else
            if [ "$SYSTEM" -eq 1 ]; then
                UNIT_DIR="/etc/systemd/system"
                UNIT="$UNIT_DIR/fs.service"
                SYSTEMCTL="$SUDO systemctl"
            else
                UNIT_DIR="$HOME/.config/systemd/user"
                UNIT="$UNIT_DIR/fs.service"
                SYSTEMCTL="systemctl --user"
                mkdir -p "$UNIT_DIR"
            fi
            echo "==> Writing systemd unit to $UNIT"
            $SUDO tee "$UNIT" > /dev/null <<EOF
[Unit]
Description=Fs Daemon
After=network.target

[Service]
Type=notify
ExecStart=$BIN_PATH --config $CONFIG_FILE daemon
Restart=on-failure

[Install]
WantedBy=$([ "$SYSTEM" -eq 1 ] && echo "multi-user.target" || echo "default.target")
EOF
            $SYSTEMCTL daemon-reload
            $SYSTEMCTL enable --now fs
            echo "==> Service started. Check with: $SYSTEMCTL status fs"
        fi
        ;;
    Darwin)
        LABEL="com.fs.daemon"
        if [ "$SYSTEM" -eq 1 ]; then
            PLIST_DIR="/Library/LaunchDaemons"
            DOMAIN="system"
        else
            PLIST_DIR="$HOME/Library/LaunchAgents"
            DOMAIN="gui/$(id -u)"
            mkdir -p "$PLIST_DIR"
        fi
        PLIST="$PLIST_DIR/$LABEL.plist"
        echo "==> Writing launchd plist to $PLIST"
        $SUDO tee "$PLIST" > /dev/null <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN"
    "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>$LABEL</string>
    <key>ProgramArguments</key>
    <array>
        <string>$BIN_PATH</string>
        <string>--config</string>
        <string>$CONFIG_FILE</string>
        <string>daemon</string>
    </array>
    <key>RunAtLoad</key><true/>
    <key>KeepAlive</key><true/>
    <key>StandardOutPath</key><string>$LOG_DIR/stdout.log</string>
    <key>StandardErrorPath</key><string>$LOG_DIR/stderr.log</string>
</dict>
</plist>
EOF
        $SUDO launchctl bootout "$DOMAIN" "$PLIST" 2>/dev/null || true
        $SUDO launchctl bootstrap "$DOMAIN" "$PLIST"
        echo "==> Service loaded. Check with: launchctl list | grep $LABEL"
        ;;
    *)
        echo "==> Unrecognized platform '$os'; skipping service setup. Use scripts/fs/fsd.sh run (or start) to start fs."
        ;;
esac

echo "==> Install complete. Edit $CONFIG_FILE, then validate with:"
echo "      $BIN_PATH --config $CONFIG_FILE validate-config"
}

# --------------------------------------------------------------- clean
#
# clean: interactive disk cleanup for a dev machine (macOS + Linux).
# Covers Node/pnpm, Docker, Rust/Go/Java/Python toolchains, and (on macOS)
# Xcode/CocoaPods/Simulators, or (on Linux) the system package manager cache
# and journal logs. Not specific to this repo - it cleans up your whole
# machine, same as any other dev-machine housekeeping script.
#
# Usage:
#   scripts/fs/setup.sh clean              interactive mode menu
#   scripts/fs/setup.sh clean --report     scan only, never deletes anything
#   scripts/fs/setup.sh clean --confirm    per-category y/n before each delete (default when interactive)
#   scripts/fs/setup.sh clean --force      delete every "safe" item with no prompts
#
# A few categories are ALWAYS confirmed individually regardless of mode
# (Docker volumes, erasing all iOS Simulators, thinning Time Machine
# snapshots) because they can destroy data that isn't just a regenerable
# cache. --force does not skip these.
cmd_clean() {
set -o pipefail
# ---- search roots for node_modules / target / venv discovery ----
# Edit this list to match where your projects actually live.
SEARCH_ROOTS=("$HOME/projects" "$HOME/tools" "$HOME/go/src" "$HOME/Documents")
EXISTING_ROOTS=()
for r in "${SEARCH_ROOTS[@]}"; do
    [[ -d "$r" ]] && EXISTING_ROOTS+=("$r")
done

OS="$(uname -s)"

# ---------------------------------------------------------------------------
MODE=""
MODE_COUNT=0
for arg in "$@"; do
    case "$arg" in
        --report)  MODE="report";  MODE_COUNT=$((MODE_COUNT + 1)) ;;
        --confirm) MODE="confirm"; MODE_COUNT=$((MODE_COUNT + 1)) ;;
        --force)   MODE="force";   MODE_COUNT=$((MODE_COUNT + 1)) ;;
        *) echo "Unknown option: $arg (use --report, --confirm, or --force)"; exit 1 ;;
    esac
done
if [ "$MODE_COUNT" -gt 1 ]; then
    echo "pass only one of --report, --confirm, --force" >&2
    exit 1
fi

if [[ -z "$MODE" ]]; then
    echo "How should this run behave?"
    echo "  1) Report only   - scan and print sizes, delete nothing"
    echo "  2) Confirm each  - show what would be deleted, ask y/n per category (recommended)"
    echo "  3) Force         - delete every 'safe' item automatically, no prompts"
    read -r -p "Choose [1/2/3]: " choice
    case "$choice" in
        1) MODE="report" ;;
        2) MODE="confirm" ;;
        3) MODE="force" ;;
        *) echo "Invalid choice."; exit 1 ;;
    esac
fi
echo "Platform: $OS"
echo "Mode: $MODE"
echo

section_header() { printf "\n== %s ==\n" "$1"; }

confirm() {
    # $1 = prompt text. Returns 0 (yes) or 1 (no).
    local ans
    read -r -p "$1 [y/N] " ans
    [[ "$ans" =~ ^[Yy]$ ]]
}

# Delete a path outright (dir + contents), or just its contents if $3=contents.
process_target() {
    local name="$1" path="$2" del_mode="${3:-dir}"
    if [[ ! -e "$path" ]]; then
        printf "  %-42s %s\n" "$name" "(not found)"
        return
    fi
    local size
    size=$(du -sh "$path" 2>/dev/null | awk '{print $1}')
    printf "  %-42s %8s  %s\n" "$name" "$size" "$path"
    case "$MODE" in
        report) return ;;
        confirm) confirm "    Delete?" || return ;;
    esac
    if [[ "$del_mode" == "contents" ]]; then
        find "$path" -mindepth 1 -maxdepth 1 -exec rm -rf {} + 2>/dev/null
    else
        rm -rf "$path"
    fi
    echo "    -> deleted"
}

# Show size at $2 (if it exists) then run a cleanup command instead of rm -rf.
process_cmd_target() {
    local name="$1" size_path="$2" cmd="$3"
    local size="-"
    [[ -n "$size_path" && -e "$size_path" ]] && size=$(du -sh "$size_path" 2>/dev/null | awk '{print $1}')
    printf "  %-42s %8s\n" "$name" "$size"
    echo "    cmd: $cmd"
    case "$MODE" in
        report) return ;;
        confirm) confirm "    Run it?" || return ;;
    esac
    eval "$cmd"
}

# List every path in $paths[@], one combined y/n, then bulk-delete.
bulk_delete() {
    local title="$1"; shift
    local paths=("$@")
    section_header "$title"
    if [[ ${#paths[@]} -eq 0 ]]; then
        echo "  none found under: ${EXISTING_ROOTS[*]}"
        return
    fi
    for p in "${paths[@]}"; do
        printf "  %8s  %s\n" "$(du -sh "$p" 2>/dev/null | awk '{print $1}')" "$p"
    done
    echo "  ${#paths[@]} item(s) found."
    case "$MODE" in
        report) return ;;
        confirm) confirm "  Delete ALL ${#paths[@]} listed above?" || return ;;
    esac
    for p in "${paths[@]}"; do rm -rf "$p"; done
    echo "  -> deleted ${#paths[@]} item(s)"
}

DF_BEFORE=$(df -h / | awk 'NR==2{print $4}')

# =====================================================================
section_header "Dev tool caches"
# =====================================================================

if command -v brew &>/dev/null; then
    echo "  Homebrew: 'brew cleanup -n' dry-run listing:"
    brew cleanup -n 2>/dev/null | sed 's/^/    /'
    process_cmd_target "Homebrew cache/old versions" "$(brew --cache 2>/dev/null)" "brew cleanup -s"
fi

command -v npm  &>/dev/null && process_cmd_target "npm cache"  "$HOME/.npm"                     "npm cache clean --force"
command -v pnpm &>/dev/null && process_cmd_target "pnpm store" "$(pnpm store path 2>/dev/null)"  "pnpm store prune"
command -v yarn &>/dev/null && process_cmd_target "yarn cache" "$(yarn cache dir 2>/dev/null)"   "yarn cache clean"

if command -v watchman &>/dev/null; then
    process_cmd_target "Watchman watches" "-" "watchman watch-del-all"
fi
process_target "Misc ~/.cache (pip, misc CLIs, etc.)" "$HOME/.cache" contents

# =====================================================================
section_header "Java / Rust / Go / Python package caches"
# =====================================================================

process_target "Maven repository (~/.m2/repository)" "$HOME/.m2/repository" contents

process_target "Cargo registry cache"  "$HOME/.cargo/registry/cache" contents
process_target "Cargo registry src"    "$HOME/.cargo/registry/src"   contents
process_target "Cargo git checkouts"   "$HOME/.cargo/git"            contents

if command -v go &>/dev/null; then
    GOCACHE=$(go env GOCACHE 2>/dev/null)
    GOMODCACHE=$(go env GOMODCACHE 2>/dev/null)
    process_cmd_target "Go build cache"  "$GOCACHE"    "go clean -cache"
    process_cmd_target "Go module cache" "$GOMODCACHE" "go clean -modcache"
fi

if command -v pip3 &>/dev/null; then
    PIPCACHE=$(pip3 cache dir 2>/dev/null)
    process_cmd_target "pip cache" "$PIPCACHE" "pip3 cache purge"
fi
if command -v conda &>/dev/null; then
    process_cmd_target "conda caches (pkgs, tarballs)" "$HOME/.conda/pkgs" "conda clean --all --yes"
fi
if command -v gem &>/dev/null; then
    process_cmd_target "gem cache" "$HOME/.gem" "gem cleanup"
fi

# =====================================================================
section_header "Docker"
# =====================================================================

if command -v docker &>/dev/null && docker info &>/dev/null; then
    echo "  docker system df:"
    docker system df 2>/dev/null | sed 's/^/    /'
    process_cmd_target "Dangling images"    "-" "docker image prune -f"
    process_cmd_target "Stopped containers" "-" "docker container prune -f"
    process_cmd_target "Build cache"        "-" "docker builder prune -f"
    process_cmd_target "Unused networks"    "-" "docker network prune -f"

    echo
    echo "  ! Docker volumes may hold a project's local Postgres/Redis data."
    echo "    Unused (unattached) volumes only - attached ones are never touched - but"
    echo "    always requires an explicit confirmation, in every mode:"
    docker volume ls -f dangling=true 2>/dev/null | sed 's/^/    /'
    if confirm "  Prune dangling Docker volumes?"; then
        docker volume prune -f
    else
        echo "  skipped"
    fi
else
    echo "  docker not running or not installed, skipping"
fi

# =====================================================================
section_header "node_modules / target / venv across ${EXISTING_ROOTS[*]:-<none found>}"
# =====================================================================

if [[ ${#EXISTING_ROOTS[@]} -gt 0 ]]; then
    NM_DIRS=()
    while IFS= read -r d; do NM_DIRS+=("$d"); done < <(find "${EXISTING_ROOTS[@]}" -xdev -type d -name node_modules -prune -print 2>/dev/null)
    bulk_delete "node_modules folders (reinstallable via pnpm/npm/yarn install)" "${NM_DIRS[@]}"

    TARGET_DIRS=()
    while IFS= read -r d; do
        parent="$(dirname "$d")"
        if [[ -f "$parent/Cargo.toml" || -f "$parent/pom.xml" ]]; then
            TARGET_DIRS+=("$d")
        fi
    done < <(find "${EXISTING_ROOTS[@]}" -xdev -type d -name target -prune -print 2>/dev/null)
    bulk_delete "Rust/Maven 'target' build output dirs" "${TARGET_DIRS[@]}"

    VENV_DIRS=()
    while IFS= read -r d; do VENV_DIRS+=("$d"); done < <(find "${EXISTING_ROOTS[@]}" -xdev -type d \( -name ".venv" -o -name "venv" \) -prune -print 2>/dev/null)
    bulk_delete "Python venv folders" "${VENV_DIRS[@]}"
else
    echo "  none of SEARCH_ROOTS exist on this machine - edit SEARCH_ROOTS at the top of this script"
fi

if [[ "$OS" == "Darwin" ]]; then
    # =====================================================================
    section_header "macOS-specific caches"
    # =====================================================================

    process_target "Xcode DerivedData"       "$HOME/Library/Developer/Xcode/DerivedData" contents
    process_target "Xcode iOS DeviceSupport" "$HOME/Library/Developer/Xcode/iOS DeviceSupport" contents
    process_target "CocoaPods cache"         "$HOME/Library/Caches/CocoaPods" contents
    process_target "Gradle caches"           "$HOME/.gradle/caches" contents
    process_target "Gradle wrapper distros"  "$HOME/.gradle/wrapper/dists" contents
    process_target "Android build cache"     "$HOME/.android/cache" contents
    process_target "Expo cache"              "$HOME/.expo/cache" contents

    METRO_TMP=()
    while IFS= read -r d; do METRO_TMP+=("$d"); done < <(find "${TMPDIR:-/tmp}" -maxdepth 1 \( -name "metro-*" -o -name "haste-map-*" -o -name "react-*" \) 2>/dev/null)
    bulk_delete "Metro/Haste/RN tmp cache" "${METRO_TMP[@]}"

    # =====================================================================
    section_header "macOS system junk"
    # =====================================================================

    process_target "Trash" "$HOME/.Trash" contents
    process_target "~/Library/Caches (per-app caches)" "$HOME/Library/Caches" contents
    process_target "~/Library/Logs" "$HOME/Library/Logs" contents

    if command -v xcrun &>/dev/null; then
        echo "  Removing unavailable (already-deleted-OS) iOS Simulator runtimes - always safe:"
        xcrun simctl delete unavailable 2>/dev/null
        echo "  Current simulator device data:"
        du -sh "$HOME/Library/Developer/CoreSimulator/Devices" 2>/dev/null | sed 's/^/    /'
        echo "  ! 'erase all' wipes every simulator's data/settings (not just unavailable ones)."
        if confirm "  Erase ALL iOS Simulators now?"; then
            xcrun simctl erase all
        else
            echo "  skipped"
        fi
    fi

    echo
    echo "  Old installers in ~/Downloads (*.dmg, *.pkg, *.zip, older than 30 days):"
    OLD_DOWNLOADS=()
    while IFS= read -r d; do OLD_DOWNLOADS+=("$d"); done < <(find "$HOME/Downloads" -maxdepth 1 -type f \( -iname "*.dmg" -o -iname "*.pkg" -o -iname "*.zip" \) -mtime +30 2>/dev/null)
    bulk_delete "Old installers in ~/Downloads" "${OLD_DOWNLOADS[@]}"

    if command -v tmutil &>/dev/null; then
        echo
        echo "  Time Machine local snapshots (safe to thin, these are not your only backup copy):"
        tmutil listlocalsnapshots / 2>/dev/null | sed 's/^/    /'
        if confirm "  Thin local Time Machine snapshots to free space?"; then
            sudo tmutil thinlocalsnapshots / 999999999999 4
        else
            echo "  skipped"
        fi
    fi

    echo
    echo "  iOS device backups (never auto-deleted - check manually if huge):"
    if [[ -e "$HOME/Library/Application Support/MobileSync/Backup" ]]; then
        du -sh "$HOME/Library/Application Support/MobileSync/Backup" 2>/dev/null | sed 's/^/    /'
    else
        echo "    none found"
    fi

elif [[ "$OS" == "Linux" ]]; then
    # =====================================================================
    section_header "Linux-specific caches"
    # =====================================================================

    if command -v apt-get &>/dev/null; then
        process_cmd_target "apt package cache (/var/cache/apt/archives)" "/var/cache/apt/archives" "sudo apt-get clean"
    fi
    if command -v dnf &>/dev/null; then
        process_cmd_target "dnf package cache" "/var/cache/dnf" "sudo dnf clean all"
    fi
    if command -v pacman &>/dev/null; then
        process_cmd_target "pacman package cache (/var/cache/pacman/pkg)" "/var/cache/pacman/pkg" "sudo pacman -Sc --noconfirm"
    fi
    if command -v snap &>/dev/null; then
        process_cmd_target "disabled snap revisions" "-" \
            "snap list --all 2>/dev/null | awk '/disabled/{print \$1, \$3}' | while read -r n r; do sudo snap remove \"\$n\" --revision=\"\$r\"; done"
    fi
    if command -v flatpak &>/dev/null; then
        process_cmd_target "unused flatpak runtimes" "-" "flatpak uninstall --unused -y"
    fi
    if command -v journalctl &>/dev/null; then
        process_cmd_target "systemd journal logs (kept: last 200MB)" "-" "sudo journalctl --vacuum-size=200M"
    fi

    # =====================================================================
    section_header "Linux system junk"
    # =====================================================================

    process_target "Trash (~/.local/share/Trash)" "$HOME/.local/share/Trash" contents
    process_target "Thumbnail cache (~/.cache/thumbnails)" "$HOME/.cache/thumbnails" contents

else
    echo
    echo "Unrecognized platform '$OS'; skipping OS-specific sections."
fi

# =====================================================================
DF_AFTER=$(df -h / | awk 'NR==2{print $4}')
section_header "Done"
echo "  Free space before: $DF_BEFORE"
echo "  Free space after:  $DF_AFTER"
}

# ------------------------------------------------------------------ dispatch
command="${1:-}"
[ $# -gt 0 ] && shift
case "$command" in
    build) cmd_build "$@" ;;
    install) cmd_install "$@" ;;
    clean) cmd_clean "$@" ;;
    "" | help | -h | --help)
        sed -n '2,8s/^# \{0,1\}//p' "${BASH_SOURCE[0]}"
        ;;
    *)
        sed -n '2,8s/^# \{0,1\}//p' "${BASH_SOURCE[0]}" >&2
        echo "Unknown subcommand '$command'. Use build, install or clean." >&2
        exit 1
        ;;
esac
