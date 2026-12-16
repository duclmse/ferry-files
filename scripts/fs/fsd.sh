#!/usr/bin/env bash
# Run, start or stop fsd.
#
# Usage:
#   scripts/fs/fsd.sh run       # in the foreground (direct mode, not via systemd/launchd)
#   scripts/fs/fsd.sh start     # unless it is already running (see below)
#   scripts/fs/fsd.sh stop      # cleanly, wherever it runs (see below)
#   scripts/fs/fsd.sh restart   # stop, then start
#
# start:
#   - Installed as a service (systemd unit, launchd job): starts it if stopped.
#   - Otherwise: starts `fsd daemon` in the background and waits until it
#     answers over IPC. With neither FS_CONFIG nor a config.toml, it uses
#     scripts/fs/config.default.toml.
# stop:
#   - Installed as a service (systemd unit, launchd job): stops it.
#   - A background fsd (from start): sends it SIGTERM, which lets it save its
#     index first, as `fsd stop` does.
#
# FS_BIN / FS_CONFIG override where fsd and its config are found (run, start).
# FS_WAIT sets how many seconds to wait (default 30 to start, 60 to stop).
# FS_FORCE=1 kills an fsd still running after that; a killed memory store
# loses what changed since its last snapshot and catches up on the next
# start. FS_PIDS (space separated) stops only those processes and leaves
# services alone.
set -euo pipefail

# Captured before cd'ing to the repo root below, so config.default.toml is found next to this
# script itself regardless of where it's run from - not by relying on the repo-root cd still
# being in effect by the time find_config runs.
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR/../.."

usage() {
    echo "usage: scripts/fs/fsd.sh run|start|stop|restart" >&2
}

# Sets BIN to fsd: FS_BIN, the release build, or the one on PATH.
find_bin() {
    BIN="${FS_BIN:-}"
    if [ -z "$BIN" ]; then
        if [ -x "target/release/fsd" ]; then
            BIN="target/release/fsd"
        elif command -v fsd >/dev/null 2>&1; then
            BIN="$(command -v fsd)"
        else
            echo "fsd not found. Run scripts/fs/setup.sh build or scripts/fs/setup.sh install first." >&2
            exit 1
        fi
    fi
}

# Sets CONFIG to FS_CONFIG, or the first config.toml found.
find_config() {
    CONFIG="${FS_CONFIG:-}"
    if [ -z "$CONFIG" ]; then
        for candidate in "./config.toml" "$HOME/.config/fs/config.toml" "/etc/fs/config.toml" "$SCRIPT_DIR/config.default.toml"; do
            if [ -f "$candidate" ]; then
                CONFIG="$candidate"
                break
            fi
        done
    fi
    if [ -z "$CONFIG" ]; then
        echo "No config.toml found. Run scripts/fs/setup.sh install, or set FS_CONFIG=<path>." >&2
        exit 1
    fi
}

# Runs the rest of the arguments with sudo when $1 is --system and we aren't root.
as_scope() {
    if [ "$1" = --system ] && [ "$(id -u)" -ne 0 ]; then
        sudo "${@:2}"
    else
        "${@:2}"
    fi
}

cmd_run() {
    find_bin
    find_config
    echo "==> Binary: $BIN"
    echo "==> Config: $CONFIG"
    exec "$BIN" --config "$CONFIG" daemon
}

cmd_start() {
    local wait="${FS_WAIT:-30}"
    # `fsd install-service` names the unit fsd and the launchd job fs.fsd;
    # scripts/fs/setup.sh install names them fs and com.fs.daemon.
    if command -v systemctl >/dev/null 2>&1; then
        for unit in fsd fs; do
            for scope in --user --system; do
                systemctl "$scope" cat "$unit.service" >/dev/null 2>&1 || continue
                if systemctl "$scope" is-active --quiet "$unit.service"; then
                    echo "==> fsd is running as $unit.service ($scope)"
                    return 0
                fi
                echo "==> Starting $unit.service ($scope)"
                as_scope "$scope" systemctl "$scope" start "$unit.service"
                return 0
            done
        done
    fi
    if [ "$(uname -s)" = Darwin ]; then
        for label in fs.fsd com.fs.daemon; do
            for domain in "gui/$(id -u)" system; do
                info="$(launchctl print "$domain/$label" 2>/dev/null)" || continue
                if grep -q 'state = running' <<<"$info"; then
                    echo "==> fsd is running as the launchd job $domain/$label"
                    return 0
                fi
                echo "==> Starting the launchd job $domain/$label"
                if [ "$domain" = system ]; then scope=--system; else scope=--user; fi
                as_scope "$scope" launchctl kickstart "$domain/$label"
                return 0
            done
        done
    fi

    if pids="$(pgrep -x fsd)"; then
        echo "==> fsd is already running (PID $(echo $pids | tr ' ' ','))"
        return 0
    fi

    find_bin
    BIN="$(cd "$(dirname "$BIN")" && pwd)/$(basename "$BIN")"
    find_config

    if ! "$BIN" --config "$CONFIG" validate-config >/dev/null; then
        echo "$CONFIG is not valid; see: $BIN --config $CONFIG validate-config" >&2
        exit 1
    fi

    # fsd logs to the config's log_dir; this catches only what it prints before
    # its logger is up, such as a config it cannot read.
    local out="${TMPDIR:-/tmp}/fsd.out"
    echo "==> Starting $BIN with $CONFIG"
    nohup "$BIN" --config "$CONFIG" daemon >"$out" 2>&1 </dev/null &
    local pid=$!

    local fs
    fs="$(dirname "$BIN")/fs"
    for _ in $(seq $((wait * 2))); do
        sleep 0.5
        if ! kill -0 "$pid" 2>/dev/null; then
            echo "fsd exited. See $out and the config's log_dir." >&2
            exit 1
        fi
        [ -x "$fs" ] || break
        if "$fs" --config "$CONFIG" stats >/dev/null 2>&1; then
            echo "==> fsd is running (PID $pid) and answering"
            return 0
        fi
    done
    if [ -x "$fs" ]; then
        # IPC may be off in the config (api.ipc_enabled = false).
        echo "warning: fsd is running (PID $pid) but did not answer over IPC within $wait s" >&2
    else
        echo "==> fsd is running (PID $pid)"
    fi
}

cmd_stop() {
    local wait="${FS_WAIT:-60}"
    if [ -z "${FS_PIDS:-}" ] && command -v systemctl >/dev/null 2>&1; then
        for unit in fsd fs; do
            for scope in --user --system; do
                systemctl "$scope" is-active --quiet "$unit.service" 2>/dev/null || continue
                echo "==> Stopping $unit.service ($scope)"
                as_scope "$scope" systemctl "$scope" stop "$unit.service"
            done
        done
    fi
    if [ -z "${FS_PIDS:-}" ] && [ "$(uname -s)" = Darwin ]; then
        for label in fs.fsd com.fs.daemon; do
            for domain in "gui/$(id -u)" system; do
                info="$(launchctl print "$domain/$label" 2>/dev/null)" || continue
                grep -q 'state = running' <<<"$info" || continue
                echo "==> Stopping the launchd job $domain/$label"
                # A clean exit is not restarted (KeepAlive SuccessfulExit false).
                if [ "$domain" = system ]; then scope=--system; else scope=--user; fi
                as_scope "$scope" launchctl kill SIGTERM "$domain/$label"
            done
        done
    fi

    local pids="${FS_PIDS:-$(pgrep -x fsd || true)}"
    if [ -z "$pids" ]; then
        echo "==> fsd is not running"
        return 0
    fi
    for pid in $pids; do
        echo "==> Stopping fsd (PID $pid)"
        kill -TERM "$pid" 2>/dev/null || true
    done

    local failed=0
    for pid in $pids; do
        for _ in $(seq $((wait * 5))); do
            kill -0 "$pid" 2>/dev/null || break
            sleep 0.2
        done
        if kill -0 "$pid" 2>/dev/null; then
            if [ "${FS_FORCE:-0}" = 1 ]; then
                echo "warning: killing fsd (PID $pid)" >&2
                kill -KILL "$pid" 2>/dev/null || true
            else
                echo "warning: fsd (PID $pid) is still running; FS_FORCE=1 kills it" >&2
                failed=1
            fi
        fi
    done
    [ "$failed" = 0 ] || exit 1
    echo "==> fsd is stopped"
}

case "${1:-}" in
    run) cmd_run ;;
    start) cmd_start ;;
    stop) cmd_stop ;;
    restart)
        cmd_stop
        cmd_start
        ;;
    *)
        usage
        exit 2
        ;;
esac
