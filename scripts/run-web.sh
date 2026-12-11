#!/usr/bin/env bash
# Opens fsd's web page in the browser, with an fsd to serve it.
#
#   - The page and its WebAssembly are built again (scripts/build-web.sh --no-test) when a source
#     is newer than what fsd embeds: web/, crates/ferry-logic, crates/ferry-wasm.
#   - An fsd already running on the config is used. If its REST server is off, it is turned on
#     (fs config set api.rest_enabled true, which writes the config file); if the page it serves
#     isn't the one just built, it says so, as fsd embeds the page when it's compiled.
#   - Otherwise a debug fsd (target/debug/fsd, built first) runs in the foreground until Ctrl+C.
#
# The config: --config FILE, else FS_CONFIG, ./config.toml or ~/.config/fs/config.toml (as
# scripts/fs/fsd.sh finds it). With none, one is written to target/run-web/config.toml: its own
# socket, data and port (7780), no gRPC, watching --watch DIR (the repo, by default, without its
# target/, .git/ and node_modules/).
#
# usage: scripts/run-web.sh [--config FILE] [--watch DIR] [--no-open]
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

config="${FS_CONFIG:-}"
watch="$root"
open_page=1
while [ $# -gt 0 ]; do
  case "$1" in
    --config) config="$2"; shift 2 ;;
    --watch) watch="$2"; shift 2 ;;
    --no-open) open_page=0; shift ;;
    -h|--help) sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done

# ── The page ──────────────────────────────────────────────────────────────────
page="crates/fs-daemon/web/index.html"
wasm="crates/fs-daemon/web/logic.wasm"
sources=(web/src web/scripts web/package.json web/vite.config.js
  crates/ferry-logic/src crates/ferry-logic/Cargo.toml crates/ferry-wasm/src crates/ferry-wasm/Cargo.toml)
older="$page"
[ "$wasm" -ot "$older" ] && older="$wasm"
if [ ! -f "$page" ] || [ ! -f "$wasm" ] || [ -n "$(find "${sources[@]}" -type f -newer "$older" | head -1)" ]; then
  echo "==> The web page is older than its sources: building it"
  scripts/build-web.sh --no-test
else
  echo "==> The web page is up to date"
fi

# ── The config ────────────────────────────────────────────────────────────────
if [ -z "$config" ]; then
  for candidate in ./config.toml "$HOME/.config/fs/config.toml"; do
    if [ -f "$candidate" ]; then config="$candidate"; break; fi
  done
fi
if [ -z "$config" ]; then
  dir="$root/target/run-web"
  config="$dir/config.toml"
  mkdir -p "$dir"
  if [ ! -f "$config" ]; then
    w="$(cd "$watch" && pwd)"
    cat >"$config" <<EOF
# Written by scripts/run-web.sh, for fsd's web page alone.
watch_paths = ["$w"]
data_dir    = "$dir/data"
log_dir     = "$dir/logs"

[exclusions]
path_patterns = ["**/.git/**", "**/node_modules/**", "**/target/**"]

[api]
rest_port    = 7780
grpc_enabled = false
ipc_path     = "$dir/fsd.sock"
EOF
  fi
fi
echo "==> Config: $config"

cargo build -q -p fs-cli
fs=(target/debug/fs --config "$config")

# A key's value as the running fsd has it, without quotes; fails when no fsd answers.
value() {
  "${fs[@]}" config get "$1" 2>/dev/null | head -1 | sed -E 's/  \(default\)$//; s/^"(.*)"$/\1/'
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

open_url() {
  echo "==> $1"
  [ "$open_page" = 1 ] || return 0
  if command -v open >/dev/null 2>&1; then open "$1"
  elif command -v xdg-open >/dev/null 2>&1; then xdg-open "$1" >/dev/null 2>&1 &
  fi
}

# ── An fsd already running ────────────────────────────────────────────────────
if value api.rest_port >/dev/null && [ -n "$(value api.rest_port)" ]; then
  echo "==> fsd is running on this config"
  if [ "$(value api.rest_enabled)" != true ]; then
    echo "==> Its REST server is off: turning it on"
    "${fs[@]}" config set api.rest_enabled true
  fi
  url="$(url_of)"
  if ! wait_for "$url"; then
    echo "fsd doesn't answer at $url. An fsd older than its REST switch needs a restart:" >&2
    echo "  scripts/fs/fsd.sh restart" >&2
    exit 1
  fi
  if [ -z "$(value api.web_dir)" ] && ! curl -fsS "$url/" | cmp -s - "$page"; then
    echo "warning: this fsd serves a page other than $page, as it was built before it;" >&2
    echo "         restart it from a new build to serve this one." >&2
  fi
  open_url "$url"
  exit 0
fi

# ── Start one ─────────────────────────────────────────────────────────────────
echo "==> fsd isn't running on this config: starting target/debug/fsd"
cargo build -q -p fs-daemon
target/debug/fsd --config "$config" daemon &
pid=$!
stop() {
  if kill -0 "$pid" 2>/dev/null; then
    echo "==> Stopping fsd"
    kill -TERM "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  fi
}
trap stop EXIT
trap 'exit 130' INT TERM

for _ in $(seq 1 100); do
  [ -n "$(value api.rest_port)" ] && break
  kill -0 "$pid" 2>/dev/null || { echo "fsd stopped while starting" >&2; exit 1; }
  sleep 0.1
done
url="$(url_of)"
if [ "$(value api.rest_enabled)" != true ]; then
  echo "==> Its REST server is off: turning it on"
  "${fs[@]}" config set api.rest_enabled true
fi
if ! wait_for "$url" "$pid"; then
  echo "fsd doesn't answer at $url: is the port in use? (fsd's log says)" >&2
  exit 1
fi
open_url "$url"
echo "==> fsd runs until Ctrl+C"
wait "$pid"
