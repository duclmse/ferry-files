// Builds ferry-wasm (ferry-logic for this page) into fs-daemon's `web/logic.wasm`, beside the page:
// fsd serves it at `/logic.wasm` (gzipped, kept by the browser until it changes) and the page
// compiles it as it downloads. Needs Rust's wasm32 target: `rustup target add
// wasm32-unknown-unknown`. Paths of this computer are taken out of the binary.
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..", "..");
const target = "wasm32-unknown-unknown";
const flags = [
  `--remap-path-prefix=${root}=ferry`,
  `--remap-path-prefix=${resolve(homedir(), ".cargo")}=cargo`,
  `--remap-path-prefix=${resolve(homedir(), ".rustup")}=rustup`,
].join(" ");
execFileSync("cargo", ["build", "-p", "ferry-wasm", "--profile", "web", "--target", target], {
  cwd: root,
  stdio: "inherit",
  env: { ...process.env, CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS: flags },
});
const built = resolve(root, "target", target, "web", "ferry_wasm.wasm");
const wasm = readFileSync(built);
writeFileSync(resolve(root, "crates", "fs-daemon", "web", "logic.wasm"), wasm);
console.log(`ferry-wasm: ${wasm.length} bytes`);
