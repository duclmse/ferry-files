# GPUI 0.2.2, patched for Ferry

This is the `gpui` 0.2.2 crate as published on crates.io (Apache-2.0, `LICENSE-APACHE`),
used by `crates/ferry-ui` through `[patch.crates-io]` in its `Cargo.toml`. Its examples are
left out (and their `[[example]]` tables from `Cargo.toml`, which crates.io wrote with
`autoexamples = false`); nothing else differs but the changes below.

## The change

`src/platform/mac/metal_atlas.rs`, `MetalAtlas::remove`: the key leaves `tiles_by_key`
every time, as the Blade (Linux) and DirectX (Windows) atlases already do. Upstream it left
only when its texture became unreferenced, so an image drawn after `drop_image` reused a
tile no longer counted, and freeing it again took a second count off its texture. The
texture was then freed while other tiles still used it, and the next frame panicked at
`metal_atlas.rs:185` (`texture()` unwrapping `None`).

`src/taffy.rs:312`: `0.0_f32` and `1.0_f32` for `0.0` and `1.0`, the type they fell back to
already. A path dependency's warnings are shown (a registry crate's aren't), and Ferry's
builds are kept free of them.

Its test, `ferry_tests` at the end of `metal_atlas.rs`, draws an image again after freeing
it and frees it twice (it fails on the unpatched code). It needs a Metal device. Run it
from this folder, with the app's lock and a target of its own (the crate is outside the
app's workspace), then delete the lock it leaves:

```sh
cp ../../Cargo.lock . && CARGO_TARGET_DIR=/tmp/gpui-target cargo test --lib --features runtime_shaders ferry_tests; rm Cargo.lock
```

## Updating GPUI

Updating GPUI is a change of its own: copy the new version's crate here (without its
examples), make this change again if upstream hasn't, and update the pin (`=0.2.2`) in
`crates/ferry-ui/Cargo.toml`. If upstream has the fix, remove this folder and the patch.
