// Builds ferry-logic's `web` feature (its exports for this page) into fs-daemon's `web/logic.wasm`, beside the page:
// fsd serves it at `/logic.wasm` (gzipped, kept by the browser until it changes) and the page
// compiles it as it downloads. Needs Rust's wasm32 target: `rustup target add
// wasm32-unknown-unknown`. Paths of this computer are taken out of the binary, and binaryen's
// wasm-opt (the `binaryen` package, pinned so every build gives the same file) shrinks it by about
// a sixth: less for the browser to compile, though gzip had already taken most of it off the wire.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..", "..");
const target = "wasm32-unknown-unknown";
const flags = [
  `--remap-path-prefix=${root}=ferry`,
  `--remap-path-prefix=${resolve(homedir(), ".cargo")}=cargo`,
  `--remap-path-prefix=${resolve(homedir(), ".rustup")}=rustup`,
].join(" ");
// `cargo rustc` makes this one build a cdylib: ferry-logic is a plain library everywhere else.
const args = ["rustc", "-p", "ferry-logic", "--lib", "--features", "web", "--crate-type", "cdylib"];
execFileSync("cargo", [...args, "--profile", "web", "--target", target], {
  cwd: root,
  stdio: "inherit",
  env: { ...process.env, CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS: flags },
});
const built = resolve(root, "target", target, "web", "ferry_logic.wasm");
const out = resolve(root, "crates", "fs-daemon", "web", "logic.wasm");
const before = readFileSync(built).length;
// A Node script (binaryen built as WebAssembly), so it runs the same on every system.
const wasmOpt = resolve(import.meta.dirname, "..", "node_modules", "binaryen", "bin", "wasm-opt");
if (!existsSync(wasmOpt)) {
  console.error("wasm-opt is missing: run `npm install` in web/.");
  process.exit(1);
}
// The features rustc's wasm32 target uses; anything else fails validation, naming what's new.
const features = ["bulk-memory", "nontrapping-float-to-int", "sign-ext", "mutable-globals", "multivalue", "reference-types"];
execFileSync(process.execPath, [wasmOpt, "-Oz", ...features.map((f) => `--enable-${f}`), built, "-o", out], {
  stdio: "inherit",
});
console.log(`logic.wasm: ${readFileSync(out).length} bytes (${before} before wasm-opt)`);
