# Scripts, request scripts and formatters

Paths are in `crates/ferry-core/src` unless they say otherwise. The root
`AGENTS.md` applies here too.

- **Scripts** (`crates/ferry-core/src/scripts.rs`) get only the `ferry` table
  and Lua's string, table, math, utf8 and coroutine libraries. Don't give them
  `io`, `os`, `package` or `debug`: their writes must go through `Device`, like
  everything else.
- **Request scripts in Lua** (`api/lua.rs`) have the same limits, without
  `coroutine`. Their `require` is Ferry's own and takes only `.lua` text from the
  request file's folder (`api/imports.rs`): don't load Lua's `package` for it.
- **Request scripts in JavaScript** (`api/bun.rs`, feature `bun`, on in ferry-ui and
  off in ferry-core) run in the installed `bun`, which has no permissions of its
  own: start it only through `platform::confined`, and where that refuses, don't
  run them. Their requests are sent by Ferry (`send_for`), never by Bun, and the
  files they import are read by Ferry (`api/imports.rs`), from the request file's
  folder only. Ferry also watches the memory Bun holds (`platform::memory_of`).
  macOS's profile must not import `system.sb`: it lets a script read other programs'
  arguments and environment. Add only the rule something needs, and keep
  `a_script_learns_nothing_of_other_programs` passing.
- **Format** (`crates/ferry-core/src/code/tools.rs`) runs installed formatters
  only, never a program or settings that run code from the file's folder. The
  user's own commands (`code/own.rs`, Settings > Formatters) are run as typed,
  without a shell, on the text alone: they never write the file.
