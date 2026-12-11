// Builds ferry-wasm (ferry-logic for this page) and writes it into src/js/wasm/logic.wasm.js as
// base64, so the single-file page carries it. Needs Rust's wasm32 target:
// `rustup target add wasm32-unknown-unknown`. Paths of this computer are taken out of the binary.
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
const wasm = readFileSync(resolve(root, "target", target, "web", "ferry_wasm.wasm"));
writeFileSync(
  resolve(import.meta.dirname, "..", "src", "js", "wasm", "logic.wasm.js"),
  `// Built by scripts/wasm.mjs from crates/ferry-wasm: don't edit.\nexport const WASM = "${wasm.toString("base64")}";\n`,
);
console.log(`ferry-wasm: ${wasm.length} bytes`);
