#!/bin/bash
# Signs the fsd the macOS bundle carries (src-tauri/libs/fsd/bin/fsd, MacOS/ferry-fsd in the
# app) as Tauri signs the app: with APPLE_SIGNING_IDENTITY, the hardened runtime and a secure
# timestamp, which notarizing asks of every program in the bundle. Tauri then notarizes the
# app with it inside. "-" signs it ad hoc; without an identity it keeps the linker's ad hoc
# signature, as the app does.
set -euo pipefail
[ "$(uname)" = Darwin ] || exit 0
root="$(cd "$(dirname "$0")/.." && pwd)"
fsd="${1:-$root/src-tauri/libs/fsd/bin/fsd}"
id="${APPLE_SIGNING_IDENTITY:-}"
if [ -z "$id" ]; then
  echo "APPLE_SIGNING_IDENTITY isn't set: ferry-fsd stays signed ad hoc."
  exit 0
fi
if [ "$id" = - ]; then
  codesign --force --options runtime --sign - "$fsd"
else
  codesign --force --options runtime --timestamp --sign "$id" "$fsd"
fi
codesign --verify --strict --verbose=2 "$fsd"
