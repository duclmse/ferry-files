#!/usr/bin/env bash
# Builds fsd's web page into crates/fs-daemon/web: ferry-logic as WebAssembly (logic.wasm, shrunk
# with wasm-opt), then the page (index.html), then runs the page's tests. fsd builds both files in
# and cargo doesn't run npm, so run this after a change to web/src, crates/ferry-logic or
# crates/ferry-wasm, and commit the two files. scripts/build-web.ps1 does the same on Windows.
#
# Needs Node.js with npm, and Rust's wasm32-unknown-unknown target
# (rustup target add wasm32-unknown-unknown). npm install runs first when web/node_modules is
# missing or older than web/package.json.
#
# usage: scripts/build-web.sh [--no-test]
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
web="$root/web"
out="$root/crates/fs-daemon/web"

test=1
for a in "$@"; do
  case "$a" in
    --no-test) test=0 ;;
    -h|--help) sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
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
done
