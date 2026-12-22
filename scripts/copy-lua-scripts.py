#!/usr/bin/env python3
"""Copies the example Lua scripts (scripts/lua/*.lua, and the modules in its lib folder) into Ferry Files' scripts folder.

The folder is the app's own (platform::scripts_dir in crates/ferry-core/src/platform.rs):
  Windows  %APPDATA%\\ferry-files\\scripts
  macOS    ~/Library/Application Support/ferry-files/scripts
  Linux    $XDG_DATA_HOME/ferry-files/scripts (~/.local/share/ferry-files/scripts)
or the one given with --to (for a scripts folder picked in Settings > Scripts).

A script already there with the same text is left alone. One that differs is yours, and is
skipped unless --force, which first keeps it as "<name>.lua.bak". --dry-run only says what it
would do. The app finds the scripts the next time its Run script menu opens.
"""

import argparse
import os
import shutil
import sys
from pathlib import Path


def default_dir() -> Path:
    """The app's scripts folder, as `dirs::data_dir()` has it on this system."""
    if sys.platform == "win32":
        base = os.environ.get("APPDATA") or Path.home() / "AppData" / "Roaming"
    elif sys.platform == "darwin":
        base = Path.home() / "Library" / "Application Support"
    else:
        base = os.environ.get("XDG_DATA_HOME") or Path.home() / ".local" / "share"
    return Path(base) / "ferry-files" / "scripts"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--to", type=Path, help="the scripts folder (default: the app's own)")
    ap.add_argument("--force", action="store_true",
                    help="replace scripts that differ, keeping each as <name>.lua.bak first")
    ap.add_argument("--dry-run", action="store_true", help="say what would be copied, copy nothing")
    args = ap.parse_args()

    src = Path(__file__).resolve().parent / "lua"
    scripts = sorted(src.rglob("*.lua"))
    if not scripts:
        print(f"No scripts in {src}.", file=sys.stderr)
        return 1
    to = (args.to or default_dir()).expanduser()
    if args.to and not to.is_dir():
        print(f"{to} isn't a folder. Give the scripts folder Settings > Scripts shows.", file=sys.stderr)
        return 1
    if not args.dry_run:
        to.mkdir(parents=True, exist_ok=True)

    would = "Would copy" if args.dry_run else "Copied"
    copied = same = skipped = 0
    for s in scripts:
        name = s.relative_to(src).as_posix()
        dest = to / s.relative_to(src)
        if dest.exists():
            if dest.read_bytes() == s.read_bytes():
                same += 1
                continue
            if not args.force:
                print(f"Skipped {name}: the one there differs (yours?). --force replaces it, keeping a .bak.")
                skipped += 1
                continue
            bak = dest.with_name(dest.name + ".bak")
            if not args.dry_run:
                shutil.copy2(dest, bak)
            print(f"{'Would keep' if args.dry_run else 'Kept'} the one there as {bak.name}")
        if not args.dry_run:
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(s, dest)
        print(f"{would} {name}")
        copied += 1

    print(f"{copied} {'to copy' if args.dry_run else 'copied'}, {same} already there, {skipped} skipped, in {to}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
