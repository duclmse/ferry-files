#!/usr/bin/env bash
# Formats one Rust file from stdin to stdout with rustfmt (rustfmt.toml). Used by the pre-commit
# hook and by the editor (rust-analyzer.rustfmt.overrideCommand in .vscode/settings.json).

set -o pipefail
root=$(cd "$(dirname "$0")/.." && pwd) || exit 1

command -v rustfmt >/dev/null 2>&1 || { echo "rustfmt isn't installed (rustup component add rustfmt)." >&2; exit 1; }

tmp=$(mktemp -d) || exit 1
trap 'rm -rf "$tmp"' EXIT
cat > "$tmp/in"
# A file from stdin has no crate to say its edition: Rust 2021, else 2024 (ferry-request's), whose
# syntax 2021 refuses. When neither reads it, 2021's errors are the ones shown.
fmt() {
    rustfmt --config-path "$root/rustfmt.toml" --edition "$1" --emit stdout < "$tmp/in" > "$tmp/out"
}
fmt 2021 2> "$tmp/errors" || fmt 2024 2>/dev/null || { cat "$tmp/errors" >&2; exit 1; }
cat "$tmp/out"
