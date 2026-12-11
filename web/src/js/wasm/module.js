// The compiled module, fetched beside the page (fsd's `/logic.wasm`): it's compiled as it
// downloads, and the browser keeps it while only the page changes. Fetched as the page starts,
// so the calls in logic.js stay synchronous (search words are built as one types). Without it the
// page still browses; what needs it says it couldn't load.
async function load() {
  const res = await fetch(new URL("logic.wasm", document.baseURI));
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  // compileStreaming takes only a response sent as application/wasm.
  return res.headers.get("Content-Type")?.startsWith("application/wasm")
    ? WebAssembly.compileStreaming(res)
    : WebAssembly.compile(await res.arrayBuffer());
}

export const wasmModule = await load().catch((e) => {
  console.error("ferry-logic didn't load:", e);
  return null;
});
