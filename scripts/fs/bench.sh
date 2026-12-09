#!/usr/bin/env bash
# Benchmarks fsd: a real daemon, from the release build (built first if
# missing), in an isolated scratch config.
#
# Usage:
#   scripts/fs/bench.sh [crawl] [TARGET_DIR] [--with-content] [--keep-db] [--data-dir DIR]
#                       [--store sqlite|memory|auto]
#   scripts/fs/bench.sh query DATA_DIR [ITERATIONS]
#   scripts/fs/bench.sh live [--backends notify,native] [--dirs 40] [--files 1000] ...
#
# crawl (the default) runs the daemon against a real directory tree, times the
# initial full crawl via GET /stats, and reports throughput. TARGET_DIR
# defaults to crates/, the fs crates' sources. --with-content turns on full-text content
# extraction for common source extensions; by default it's off, which
# isolates pure filesystem-crawl throughput (stat + SQLite upsert only).
# Archive-inner-file indexing is always off, so results are comparable across
# runs regardless of how many archives happen to live under TARGET_DIR.
#
# --store defaults to sqlite, as scripts/fs/bench.ps1's -Store does, not the
# daemon's default (auto, the memory store), so the two time the same store.
#
# --keep-db leaves the scratch config/data/logs directory in place instead of
# deleting it on exit (its path is printed at the end). --data-dir DIR uses a
# specific directory instead of a fresh mktemp one (implies --keep-db); reuse
# the same DIR across runs to re-crawl on top of an existing index.
#
# query reuses such a kept directory (a config.toml plus its already-crawled
# index), starts a daemon against it, waits for the daemon's startup
# (re)crawl to finish, then times a fixed set of queries chosen to cover each
# evaluator strategy (glob, size, date, ext, fuzzy, and content when the
# index has one) via GET /search. ITERATIONS defaults to 20 per query.
#
# live runs bench-live.py with Python 3: how fast and how completely each
# watcher backend gets changes made while fsd runs into the index. Its options
# are in that file. On Windows, scripts/fs/bench.ps1 also has the windows,
# drives and everything benchmarks.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
REPO_ROOT="$(pwd)"

if [ ! -x "target/release/fsd" ]; then
    echo "==> Building release binary first"
    scripts/fs/setup.sh build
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

# Waits up to 10 s for the daemon's REST API to answer.
wait_health() {
    for _ in $(seq 1 50); do
        if curl -s -o /dev/null "http://127.0.0.1:$REST_PORT/health"; then
            break
        fi
        sleep 0.2
    done
}

# Pure-bash percent-encoding; the fixed query list below only ever uses
# ASCII, but this keeps the script correct if queries are edited later.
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
    STORE=sqlite
    while [ $# -gt 0 ]; do
        case "$1" in
            --with-content) WITH_CONTENT=1 ;;
            --store)
                shift
                STORE="${1:?--store requires sqlite, memory or auto}"
                case "$STORE" in
                    sqlite|memory|auto) ;;
                    *) echo "--store: sqlite, memory or auto, not $STORE" >&2; exit 1 ;;
                esac
                ;;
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

[store]
mode = "$STORE"

[api]
rest_port    = $REST_PORT
grpc_port    = $GRPC_PORT
grpc_enabled = false
ipc_enabled  = false
$CONTENT_TOML
EOF

    echo "==> Validating config"
    "$BIN" --config "$CONFIG" validate-config

    # Removes the scratch directory on exit, unless it's kept.
    REMOVE_DIR="$([ "$KEEP_DB" -eq 1 ] || echo "$WORKDIR")"

    echo "==> Target:  $TARGET_DIR"
    echo "==> Content: $([ "$WITH_CONTENT" -eq 1 ] && echo enabled || echo disabled)"
    echo "==> Store:   $STORE"
    echo "==> Starting daemon"

    START_EPOCH=$(date +%s)
    "$BIN" --config "$CONFIG" daemon > "$WORKDIR/daemon.log" 2>&1 &
    DAEMON_PID=$!

    wait_health

    # daemon.rs skips the initial crawl entirely when the data dir already has a
    # built index (see "needs_crawl" there), which is exactly the --data-dir
    # reuse case this script documents. Detect that from the daemon's own log and
    # force a fresh crawl via the reindex API so there's actually something to
    # time; otherwise the wait below for a crawl after START_EPOCH hangs until
    # timeout.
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
        echo "Query it with:      scripts/fs/bench.sh query $WORKDIR"
    fi
    echo "=============================================================="
}

bench_query() {
    DATA_DIR="${1:?usage: scripts/fs/bench.sh query DATA_DIR [ITERATIONS]}"
    ITERATIONS="${2:-20}"
    DATA_DIR="$(cd "$DATA_DIR" && pwd)"
    CONFIG="$DATA_DIR/config.toml"

    if [ ! -f "$CONFIG" ]; then
        echo "no config.toml found in $DATA_DIR (run scripts/fs/bench.sh --keep-db first)" >&2
        exit 1
    fi

    REST_PORT="$(sed -n 's/^rest_port *= *\([0-9]*\).*/\1/p' "$CONFIG" | head -1)"
    REST_PORT="${REST_PORT:-17700}"

    echo "==> Validating config"
    "$BIN" --config "$CONFIG" validate-config


    echo "==> Starting daemon against existing data dir: $DATA_DIR"
    "$BIN" --config "$CONFIG" daemon > "$DATA_DIR/daemon.query-bench.log" 2>&1 &
    DAEMON_PID=$!

    wait_health

    # /stats cannot tell a finished crawl from a kept index: both report a last
    # crawl time and counts from the start. The only reliable readiness signal is
    # which branch the daemon actually logged: either it skipped the crawl (ready
    # as soon as it logged that), or it ran one (ready once it logs completion).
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
        # total_files is counted from the index shortly after start, so 0 means
        # that count has not run yet. A /search total isn't a substitute: it's
        # capped by config search.max_limit (10000 by default), so it silently
        # undercounts larger indices.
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
        exec python3 -I scripts/fs/bench-live.py "$BIN" "$@"
        ;;
    *) bench_crawl "$@" ;;
esac
