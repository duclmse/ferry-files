#!/usr/bin/env bash
# Formats one Rust file from stdin to stdout: leptosfmt for the view! macros (leptosfmt.toml),
# then rustfmt for the rest (rustfmt.toml). Used by the pre-commit hook and by the editor
# (rust-analyzer.rustfmt.overrideCommand in .vscode/settings.json).
#
# leptosfmt's own --rustfmt flag isn't used: 0.1.34 passes rustfmt an empty file name.

set -o pipefail
root=$(cd "$(dirname "$0")/.." && pwd) || exit 1

command -v leptosfmt >/dev/null 2>&1 || { echo "leptosfmt isn't installed (cargo install leptosfmt)." >&2; exit 1; }
command -v rustfmt >/dev/null 2>&1 || { echo "rustfmt isn't installed (rustup component add rustfmt)." >&2; exit 1; }

# Twice: the first pass can leave code that a second pass changes again; the second is stable.
pass() {
    leptosfmt --stdin --quiet --config-file "$root/leptosfmt.toml" \
        | rustfmt --config-path "$root/rustfmt.toml" --emit stdout
}
pass | pass
