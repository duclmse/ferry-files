#!/usr/bin/env bash
# Formats one Rust file from stdin to stdout with rustfmt (rustfmt.toml). Used by the pre-commit
# hook and by the editor (rust-analyzer.rustfmt.overrideCommand in .vscode/settings.json).

set -o pipefail
root=$(cd "$(dirname "$0")/.." && pwd) || exit 1

command -v rustfmt >/dev/null 2>&1 || { echo "rustfmt isn't installed (rustup component add rustfmt)." >&2; exit 1; }

rustfmt --config-path "$root/rustfmt.toml" --emit stdout
