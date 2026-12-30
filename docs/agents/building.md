# Building

The build scripts, the cargo features, and what goes in the bundle. The root
`AGENTS.md` applies here too.

`scripts/ferry.sh` is every build and run script in one
(`scripts/ferry.sh COMMAND --help`); `scripts/ferry.ps1` is the same on Windows,
with the same commands and `-Name` options: change the two together. A new crate
in `crates/ext/fs-ext-*` (with an `extension.toml`) or `crates/db/ferry-db-*`
(with a `src/main.rs`) is found by `build ext` or `build db` without a change
there. `ferry.sh clean` deletes this repo's build output (`target`, `libs`...),
which takes long to build again: run it only when asked. Scripts touch this repo
and where Ferry and fs are installed, never other projects or the computer's
shared caches. `fmt-stdin.sh`, `free-mtp.sh` and `copy-lua-scripts.py` stay on
their own.

fsd searches are the `fsd` cargo feature of ferry-core. It's on by default in
`crates/ferry-ui` (`cargo build -p ferry-ui --no-default-features` leaves it
off); in ferry-core it's off, so add `--features fsd` to build and test it. RAR, 7z,
tar and ISO archives are ferry-core's `archive` feature the same way (on in ferry-ui,
off in ferry-core), and so is `libav`, ffmpeg's libraries in the app, and
`grpc`, a Ferry server reached through fsd's gRPC API (`servers/fsd_grpc.rs`,
its client built from `crates/fs-protocol/proto/fs.proto` with a bundled
protoc), which also changes that computer's files; its REST connection
(`fsd_remote.rs`) only reads them. `grpc` also sends the editor's gRPC requests
(`api/grpc.rs`, their `.proto` compiled with protox). Keep both ways building without warnings.
`cuda` (off in both) runs the `ai` feature's model on an NVIDIA GPU on Windows
and Linux (`scripts/ferry.sh build --cuda`, `run --cuda`); it needs NVIDIA's
CUDA toolkit to build and can't be built on a Mac (CI doesn't build it). A
`cuda` build starts anywhere: candle comes from `vendor/` (`[patch.crates-io]`
in the root `Cargo.toml`, `vendor/README.md`), changed to link CUDA's runtime in
and load its other libraries when the model first runs, and `dino::device` uses the
CPU where NVIDIA's driver or one of those libraries is missing. Keep that patch
when moving to another candle. `vendor/accesskit_windows` is there so that a
window closed while a screen reader asks about it doesn't end the app.

`scripts/ferry.sh build` bundles the app with `ferry-rules` (ferry-ui's second
program, `src/bin/ferry-rules.rs`: the script rules as fsd's extension `rules`,
which Settings > Search installs; `scripts::service` is its side of fsd's
extension protocol, and the app asks an fsd of the whole computer's as an
administrator, `platform::run_as_admin`) and fsd as `ferry-fsd`:

- fsd is built from `crates/fs-daemon` into `libs/fsd` only when it's missing,
  older than its crates, or built with other features. `FERRY_FSD=path` bundles
  another; `--rebuild-fsd` forces a build.
- It has `ipc` and `http` (fsd's HTTP server). `--fsd-features LIST` names the
  others instead of `http`: `http,grpc` adds gRPC, `none` leaves `ipc` alone.
  Off a Mac with CUDA's toolkit (`nvcc` on the PATH), it has `cuda` too (gRPC's
  picture vectors on an NVIDIA GPU), as do `run`'s and `build fs`'s fsd;
  `FERRY_FSD_CUDA=0` leaves it out, `=1` asks for it.
- `fsd --version` names the commit it was built from, "-dirty" when fsd's crates
  had changes (`build/version.rs`, which `fs` and `fs-ext-sftpd` use too;
  `BUILD_COMMIT` sets it).
- It goes in `Ferry.app/Contents/MacOS` on macOS, beside the program in the
  `Ferry/` folder elsewhere. The bundle is kept between builds: only a changed
  file is copied in (on macOS, a source newer than its signed copy, and the app
  is signed again only then), and what it no longer gets is removed. PDFium and
  ffmpeg are hard links to `libs/` (copies on macOS, which signs them); the
  programs are copies, as one running from the bundle would block the next
  build.
- When the installed service runs the bundle's `ferry-fsd` and that changed, the
  build restarts it on the new one (on Windows through one administrator
  prompt). `ferry.sh build` on Git Bash runs `ferry.ps1 build`.
- `scripts/ferry.ps1 build` does the same on Windows, with its own copies of the
  PDFium and ffmpeg fetches: change the two scripts together.
- A debug build of ferry-core looks for fsd in `target/debug`, then
  `libs/fsd/bin`; plain `cargo build` needs none. Settings > Search
  (`fsd_service.rs`) installs it with fsd's own `install-service`, and only ever
  changes the service it installed: the one started with Ferry's config in
  `platform::fsd_dir()`.
