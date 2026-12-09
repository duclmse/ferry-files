#!/usr/bin/env bash
# Builds fs for macOS or Linux (fsd, fs and the sftpd extension, release mode) and bundles it in
# a folder to copy to another computer and install there: scripts/build-fs.ps1 does the same on
# Windows.
#
# The build is scripts/fs/setup.sh build's, which stops an fsd running from target/release first
# and starts it again after (--no-restart leaves it stopped). The bundle is
# target/release/bundle/fs:
#   fsd, fs
#   extensions/sftpd     the extension with its extension.toml
#   setup.sh             scripts/fs/setup.sh, whose install installs from the folder it's in
#                        (setup.sh install, for this user; --system for every user, with sudo)
#   config.example.toml  every setting at its default (scripts/fs/config.default.toml)
#   USAGE.md             docs/fs/USAGE.md
# With --zip, the folder is also packed as fs-<version>-<os>-<arch>.tar.gz beside it.
#
# usage: scripts/build-fs.sh [--no-restart] [--zip]
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
release="$root/target/release"

no_restart=0
zip=0
for a in "$@"; do
  case "$a" in
    --no-restart) no_restart=1 ;;
    --zip) zip=1 ;;
    -h|--help) sed -n '2,17p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $a" >&2; exit 2 ;;
  esac
done

if [ "$no_restart" = 1 ]; then
  FS_NO_RESTART=1 "$root/scripts/fs/setup.sh" build -p fs-ext-sftpd
else
  "$root/scripts/fs/setup.sh" build -p fs-ext-sftpd
fi

version="$(sed -nE 's/^version = "(.*)"/\1/p' "$root/crates/fs-daemon/Cargo.toml" | head -1)"
dir="$release/bundle/fs"
echo "==> Bundling fs $version in $dir"
rm -rf "$dir"
mkdir -p "$dir/extensions/sftpd"
cp "$release/fsd" "$release/fs" "$dir/"
cp "$release/fs-ext-sftpd" "$root/crates/fs-ext-sftpd/extension.toml" "$dir/extensions/sftpd/"
cp "$root/scripts/fs/setup.sh" "$dir/"
cp "$root/scripts/fs/config.default.toml" "$dir/config.example.toml"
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
fi
