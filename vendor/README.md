# vendor

`candle-core` and `candle-kernels` 0.11.1 from crates.io, used through `[patch.crates-io]` in
the root `Cargo.toml` and in `crates/ferry-ui/Cargo.toml`. They differ only where a `cuda` build
links CUDA, so that a program built with it starts on a computer without CUDA's libraries and
runs the AI model on the CPU there (`fs_protocol::pictures::dino::device`):

- `candle-core/Cargo.toml`: cudarc's `dynamic-linking` is `dynamic-loading`. The driver's
  library, cuBLAS, cuBLASLt, cuRAND and NVRTC are opened when first used, not when the program
  starts.
- `candle-kernels/build.rs`: CUDA's runtime is linked statically (`cudart_static`, with `dl`,
  `rt` and `pthread` off Windows) instead of `libcudart`. It finds the driver when first used.
  With MSVC, nvcc passes `/Zc:preprocessor` to `cl.exe`: CUDA 13.5's headers refuse its older
  preprocessor.

Builds without `cuda` compile the same code as the crates.io release. To move to a new candle,
copy its two crates here from `~/.cargo/registry/src` (and the `.crate` of candle-kernels, which
only a `cuda` build downloads) and make the changes again.

## hello_core

`hello_core` is hello_api's parser crate (`crate/hello_core` there, commit `9edad7c`), copied
whole: its `src` as it is, and a `Cargo.toml` with hello_api's workspace dependencies written
out. ferry-core links it (`api`), for the request files it reads (`.http`, Postman, Bruno,
OpenCollection, OpenAPI, HAR and curl). Only it, of hello_api's crates: the runner
(`hello_client`) links its own SQLite and Luau, which clash with Ferry's. To move to a newer
one, copy its `src` here again (`cargo test` in `vendor/hello_core` runs its tests).

`hello_client/assert_framework.lua` is the runner's assertions for Lua post-scripts
(`crate/hello_client/src` there, the same commit), as it is: ferry-core's `api/lua.rs` loads it
into Lua 5.4, which runs it as Luau does.
