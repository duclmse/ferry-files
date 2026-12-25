# vendor

`candle-core` and `candle-kernels` 0.11.1 from crates.io, used through
`[patch.crates-io]` in the root `Cargo.toml`. They differ where a `cuda` build links CUDA,
so that a program built with it starts on a computer without CUDA's libraries
and runs the AI model on the CPU there (`fs_protocol::pictures::dino::device`):

- `candle-core/Cargo.toml`: cudarc's `dynamic-linking` is `dynamic-loading`. The
  driver's library, cuBLAS, cuBLASLt, cuRAND and NVRTC are opened when first
  used, not when the program starts.
- `candle-kernels/build.rs`: CUDA's runtime is linked statically
  (`cudart_static`, with `dl`, `rt` and `pthread` off Windows) instead of
  `libcudart`. It finds the driver when first used. With MSVC, nvcc passes
  `/Zc:preprocessor` to `cl.exe`: CUDA 13.5's headers refuse its older
  preprocessor.

- `candle-core`: without `tokenizers` and its `quantized::tokenizer` (text for
  GGUF language models), which Ferry's picture model doesn't use.

Builds without `cuda` compile the same code as the crates.io release, less the
tokenizer. To move to
a new candle, copy its two crates here from `~/.cargo/registry/src` (and the
`.crate` of candle-kernels, which only a `cuda` build downloads) and make the
changes again.

## accesskit_windows

`accesskit_windows` 0.34.0 from crates.io (MIT or Apache-2.0, The AccessKit
contributors), which GPUI tells Windows' screen readers with. It panicked, which
ended the app, when a screen reader asked about a window being closed; 0.35.3,
the newest in December 2026, still does. Changed, as RustyFiles did for its own copy:

- `src/util.rs`, `client_top_left`: a window that's gone is at 0, 0.
- `src/adapter.rs`, `QueuedEvents::raise`: an event that can't be told is
  dropped.

Its example and dev-dependencies are left out. Only builds for Windows use it.
When GPUI moves to another AccessKit, copy that version here and make the
changes again, or drop the patch if it no longer unwraps in those two places.
