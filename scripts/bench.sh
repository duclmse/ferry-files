#!/usr/bin/env bash
# fsd's benchmarks: a real daemon (the release build, built first if missing) on an isolated
# config. scripts/bench.ps1 also has windows, drives and everything.
#
#   scripts/bench.sh [crawl] [TARGET_DIR] [--with-content] [--keep-db] [--data-dir DIR]
#   scripts/bench.sh query DATA_DIR [ITERATIONS]
#   scripts/bench.sh live [--backends native,folders] [--dirs 40] [--files 1000] ...
#
# crawl (the default) times the first full crawl of a directory tree, from GET /stats. Archives
# are never looked into, so runs compare whatever TARGET_DIR holds.
#   TARGET_DIR       what to crawl (default crates/)
#   --with-content   also index the text of common source files; off, only stat and store are timed
#   --keep-db        keep the config, index and logs, and print where they are
#   --data-dir DIR   use this directory, and keep it; an index already there is crawled again
#
# query starts a daemon on a kept directory and times GET /search for one query of each kind
# (glob, size, date, ext, fuzzy, content), ITERATIONS times each (default 20).
#
# live measures how fast and completely each watcher backend gets changes into the index, with
# bench-live.py (Python 3), which lists its options.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
REPO_ROOT="$(pwd)"

if [ ! -x "target/release/fsd" ]; then
    echo "==> Building release binary first"
    scripts/ferry.sh build fs --no-bundle
fi
BIN="$REPO_ROOT/target/release/fsd"

# The daemon started, stopped on exit, and a scratch directory to remove then.
DAEMON_PID=""
REMOVE_DIR=""
cleanup() {
    if [ -n "$DAEMON_PID" ] && kill -0 "$DAEMON_PID" 2>/dev/null; then
        kill -TERM "$DAEMON_PID" 2>/dev/null || true
        wait "$DAEMON_PID" 2>/dev/null || true
    fi
    [ -z "$REMOVE_DIR" ] || rm -rf "$REMOVE_DIR"
}
trap cleanup EXIT INT TERM

# Waits up to 10 s for the daemon's REST API to answer. If it doesn't, prints the daemon's log ($1)
# and exits.
wait_health() {
    for _ in $(seq 1 50); do
        if curl -s -o /dev/null "http://127.0.0.1:$REST_PORT/health"; then
            return 0
        fi
        kill -0 "$DAEMON_PID" 2>/dev/null || break
        sleep 0.2
    done
    echo "daemon did not come up; log follows:" >&2
    cat "$1" >&2
    exit 1
}

# Percent-encoding in bash alone. ASCII only, as the queries below are.
urlencode() {
    local s="$1" out="" i c
    for (( i = 0; i < ${#s}; i++ )); do
        c="${s:$i:1}"
        case "$c" in
            [a-zA-Z0-9.~_-]) out+="$c" ;;
            *) out+=$(printf '%%%02X' "'$c") ;;
        esac
    done
    printf '%s' "$out"
}

bench_crawl() {
    TARGET_DIR="$REPO_ROOT/crates"
    WITH_CONTENT=0
    KEEP_DB=0
    DATA_DIR_ARG=""
    while [ $# -gt 0 ]; do
        case "$1" in
            --with-content) WITH_CONTENT=1 ;;
            --keep-db)      KEEP_DB=1 ;;
            --data-dir)
                shift
                DATA_DIR_ARG="${1:?--data-dir requires a path}"
                KEEP_DB=1
                ;;
            -*) echo "unknown flag: $1" >&2; exit 1 ;;
            *)  TARGET_DIR="$1" ;;
        esac
        shift
    done
    TARGET_DIR="$(cd "$TARGET_DIR" && pwd)"

    if [ -n "$DATA_DIR_ARG" ]; then
        mkdir -p "$DATA_DIR_ARG"
        WORKDIR="$(cd "$DATA_DIR_ARG" && pwd)"
    else
        WORKDIR="$(mktemp -d)"
    fi
    CONFIG="$WORKDIR/config.toml"
    mkdir -p "$WORKDIR/data" "$WORKDIR/logs"

    REST_PORT=17700
    GRPC_PORT=17701

    CONTENT_TOML=""
    if [ "$WITH_CONTENT" -eq 1 ]; then
        CONTENT_TOML='
[content.extension_limits]
rs = 524288
py = 524288
js = 262144
ts = 262144
go = 524288
md = 131072
txt = 131072
"*" = 32768
'
    fi

    cat > "$CONFIG" <<EOF
watch_paths = ["$TARGET_DIR"]
data_dir    = "$WORKDIR/data"
log_dir     = "$WORKDIR/logs"

[archive_index]
enabled = false

[api]
rest_port    = $REST_PORT
grpc_port    = $GRPC_PORT
grpc_enabled = false
ipc_enabled  = false
auth_mode    = "writes"
$CONTENT_TOML
EOF

    echo "==> Validating config"
    "$BIN" --config "$CONFIG" validate-config

    # Removes the scratch directory on exit, unless it's kept.
    REMOVE_DIR="$([ "$KEEP_DB" -eq 1 ] || echo "$WORKDIR")"

    echo "==> Target:  $TARGET_DIR"
    echo "==> Content: $([ "$WITH_CONTENT" -eq 1 ] && echo enabled || echo disabled)"
    echo "==> Starting daemon"

    START_EPOCH=$(date +%s)
    "$BIN" --config "$CONFIG" daemon > "$WORKDIR/daemon.log" 2>&1 &
    DAEMON_PID=$!

    wait_health "$WORKDIR/daemon.log"

    # With an index already in --data-dir the daemon skips the first crawl (needs_crawl in
    # daemon.rs), and the wait below would time out: its log says so, and /reindex forces one.
    for _ in $(seq 1 20); do
        if grep -q "catch-up: \|index already built\|full crawl starting" "$WORKDIR/daemon.log" 2>/dev/null; then
            break
        fi
        sleep 0.5
    done
    if grep -q "catch-up: \|index already built" "$WORKDIR/daemon.log" 2>/dev/null; then
        echo "==> Existing index found; forcing a fresh crawl via /reindex to benchmark"
        START_EPOCH=$(date +%s)
        curl -s -X POST -H 'Content-Type: application/json' -d '{"full": true}' \
            "http://127.0.0.1:$REST_PORT/reindex" -o /dev/null
    fi

    echo "==> Waiting for full crawl to finish (timeout 600s)"
    STATS=""
    LAST_CRAWL=0
    for _ in $(seq 1 600); do
        if ! kill -0 "$DAEMON_PID" 2>/dev/null; then
            echo "daemon exited unexpectedly; log follows:" >&2
            cat "$WORKDIR/daemon.log" >&2
            exit 1
        fi
        STATS="$(curl -s "http://127.0.0.1:$REST_PORT/stats")"
        LAST_CRAWL="$(printf '%s' "$STATS" | sed -n 's/.*"last_crawl_secs":\([0-9]*\).*/\1/p')"
        # A kept index reports its previous crawl's time from the start.
        if [ -n "$LAST_CRAWL" ] && [ "$LAST_CRAWL" -ge "$START_EPOCH" ]; then
            break
        fi
        sleep 1
    done

    if [ -z "$LAST_CRAWL" ] || [ "$LAST_CRAWL" -lt "$START_EPOCH" ]; then
        echo "crawl did not finish within timeout" >&2
        exit 1
    fi

    ELAPSED=$((LAST_CRAWL - START_EPOCH))
    [ "$ELAPSED" -lt 1 ] && ELAPSED=1

    TOTAL_FILES="$(printf '%s' "$STATS" | sed -n 's/.*"total_files":\([0-9]*\).*/\1/p')"
    TOTAL_DIRS="$(printf '%s' "$STATS" | sed -n 's/.*"total_dirs":\([0-9]*\).*/\1/p')"
    CONTENT_INDEXED="$(printf '%s' "$STATS" | sed -n 's/.*"content_indexed":\([0-9]*\).*/\1/p')"

    FILES_PER_SEC=$(( TOTAL_FILES / ELAPSED ))
    ENTRIES_PER_SEC=$(( (TOTAL_FILES + TOTAL_DIRS) / ELAPSED ))

    echo ""
    echo "==================== Benchmark Results ===================="
    echo "Target directory:   $TARGET_DIR"
    echo "Content extraction: $([ "$WITH_CONTENT" -eq 1 ] && echo enabled || echo disabled)"
    echo "Elapsed:            ${ELAPSED}s"
    echo "Files indexed:      $TOTAL_FILES"
    echo "Dirs indexed:       $TOTAL_DIRS"
    echo "Content indexed:    $CONTENT_INDEXED"
    echo "Throughput:         ${FILES_PER_SEC} files/sec, ${ENTRIES_PER_SEC} entries/sec"
    if [ "$KEEP_DB" -eq 1 ]; then
        echo "Data dir kept at:   $WORKDIR"
        echo "Query it with:      scripts/bench.sh query $WORKDIR"
    fi
    echo "=============================================================="
}

bench_query() {
    DATA_DIR="${1:?usage: scripts/bench.sh query DATA_DIR [ITERATIONS]}"
    ITERATIONS="${2:-20}"
    DATA_DIR="$(cd "$DATA_DIR" && pwd)"
    CONFIG="$DATA_DIR/config.toml"

    if [ ! -f "$CONFIG" ]; then
        echo "no config.toml found in $DATA_DIR (run scripts/bench.sh --keep-db first)" >&2
        exit 1
    fi

    REST_PORT="$(sed -n 's/^rest_port *= *\([0-9]*\).*/\1/p' "$CONFIG" | head -1)"
    REST_PORT="${REST_PORT:-17700}"

    echo "==> Validating config"
    "$BIN" --config "$CONFIG" validate-config


    echo "==> Starting daemon against existing data dir: $DATA_DIR"
    "$BIN" --config "$CONFIG" daemon > "$DATA_DIR/daemon.query-bench.log" 2>&1 &
    DAEMON_PID=$!

    wait_health "$DATA_DIR/daemon.query-bench.log"

    # /stats can't tell a finished crawl from a kept index, so readiness comes from the log: the
    # crawl was skipped, or it completed.
    echo "==> Waiting for the daemon to be ready to serve queries (timeout 600s)"
    READY=0
    for _ in $(seq 1 600); do
        if ! kill -0 "$DAEMON_PID" 2>/dev/null; then
            echo "daemon exited unexpectedly; log follows:" >&2
            cat "$DATA_DIR/daemon.query-bench.log" >&2
            exit 1
        fi
        if grep -q "catch-up: \|index already built" "$DATA_DIR/daemon.query-bench.log" 2>/dev/null; then
            READY=1
            break
        fi
        if grep -q "full crawl complete" "$DATA_DIR/daemon.query-bench.log" 2>/dev/null; then
            READY=1
            break
        fi
        sleep 1
    done
    if [ "$READY" -ne 1 ]; then
        echo "daemon did not become ready within timeout; log follows:" >&2
        cat "$DATA_DIR/daemon.query-bench.log" >&2
        exit 1
    fi

    STATS="$(curl -s "http://127.0.0.1:$REST_PORT/stats")"
    CONTENT_INDEXED="$(printf '%s' "$STATS" | sed -n 's/.*"content_indexed":\([0-9]*\).*/\1/p')"
    TOTAL_FILES="$(printf '%s' "$STATS" | sed -n 's/.*"total_files":\([0-9]*\).*/\1/p')"
    if [ -z "$TOTAL_FILES" ] || [ "$TOTAL_FILES" = "0" ]; then
        # 0: not counted yet, which happens shortly after the start. A /search total won't do, as
        # search.max_limit (10000 by default) caps it.
        TOTAL_FILES="unknown (not counted yet; see search hits below for scale)"
    fi

    QUERIES=(
        "glob:*.rs|*.rs"
        "glob:*.toml|*.toml"
        "size:>1mb|size:>1mb"
        "date:today|dm:today"
        "ext:rs|ext:rs"
        "fuzzy:main|fuzzy:main"
        "content:fn|content:fn"
    )

    echo ""
    echo "==> Index: $TOTAL_FILES files, content_indexed=$CONTENT_INDEXED"
    echo "==================== Query Benchmark (${ITERATIONS} iters each) ===================="
    printf "%-14s %8s %8s %8s %10s %8s\n" "query" "min_ms" "avg_ms" "max_ms" "server_ms" "hits"

    for entry in "${QUERIES[@]}"; do
        name="${entry%%|*}"
        q="${entry#*|}"
        encoded_q="$(urlencode "$q")"

        min=-1
        max=0
        total=0
        server_total=0
        hits=0
        for _ in $(seq 1 "$ITERATIONS"); do
            start_ns=$(date +%s%N)
            resp="$(curl -s "http://127.0.0.1:$REST_PORT/search?q=$encoded_q&limit=50")"
            end_ns=$(date +%s%N)
            elapsed_ms=$(( (end_ns - start_ns) / 1000000 ))

            [ "$min" -eq -1 ] && min=$elapsed_ms
            [ "$elapsed_ms" -lt "$min" ] && min=$elapsed_ms
            [ "$elapsed_ms" -gt "$max" ] && max=$elapsed_ms
            total=$(( total + elapsed_ms ))

            took="$(printf '%s' "$resp" | sed -n 's/.*"took_ms":\([0-9]*\).*/\1/p')"
            server_total=$(( server_total + ${took:-0} ))
            hits="$(printf '%s' "$resp" | sed -n 's/.*"total":\([0-9]*\).*/\1/p')"
        done
        avg=$(( total / ITERATIONS ))
        server_avg=$(( server_total / ITERATIONS ))

        printf "%-14s %8s %8s %8s %10s %8s\n" "$name" "${min}" "${avg}" "${max}" "${server_avg}" "${hits:-0}"
    done
    echo "==================================================================================="
}

case "${1:-}" in
    query)
        shift
        bench_query "$@"
        ;;
    crawl)
        shift
        bench_crawl "$@"
        ;;
    live)
        shift
        exec python3 -I scripts/bench-live.py "$BIN" "$@"
        ;;
    *) bench_crawl "$@" ;;
esac
