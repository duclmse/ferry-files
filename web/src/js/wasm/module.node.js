// module.js for the tests (vitest.config.js), from the file `npm run wasm` writes.
import { readFileSync } from "node:fs";

export const wasmModule = new WebAssembly.Module(readFileSync(new URL("../../../../crates/fs-daemon/web/logic.wasm", import.meta.url)));
