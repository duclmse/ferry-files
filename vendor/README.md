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
