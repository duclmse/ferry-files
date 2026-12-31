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
- **Request scripts in JavaScript** (`api/js.rs`, its runner `api/js.js`, feature
  `js`, on in ferry-ui and off in ferry-core) run in QuickJS (rquickjs), inside
  Ferry, each on its own thread with its own runtime. A script has only what the
  runner and `install` give it: never add a QuickJS module (`os`, `std`) or
  anything that reaches files, programs or the network. Its requests are sent by
  Ferry (`send_for`), the files it imports are read by Ferry (`api/imports.rs`),
  from the request file's folder only, and its `sandbox:sqlite` is an in-memory
  database that can't attach another. TypeScript is made into JavaScript by oxc
  (`api/typescript.rs`), which keeps unused imports and maps lines back. QuickJS's
  callbacks can't unwind: Rust called from one must not panic. Keep
  `a_script_gets_no_files_programs_or_network` passing.
- **Format** (`crates/ferry-core/src/code/tools.rs`) runs installed formatters
  only, never a program or settings that run code from the file's folder. The
  user's own commands (`code/own.rs`, Settings > Formatters) are run as typed,
  without a shell, on the text alone: they never write the file.
