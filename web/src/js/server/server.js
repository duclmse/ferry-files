// Which server the page talks to (fsd or voidtools Everything), and fsd's token and errors.
import { debug, persist } from "../utils/utils.js";
import { state } from "../state.js";

// ── Which server ──────────────────────────────────────────────────────────────
// The page talks to fsd (its own server, which serves this page) or to voidtools Everything's
// HTTP server. fsd answers GET /health with JSON; Everything answers it with a page or 404.

export const base = () => (state.serverUrl || "").replace(/\/$/, "");

/** "fsd" or "everything": the one chosen in Settings, else the one found at the address. */
export function serverKind() {
  return state.serverType === "auto" ? state.detectedType || "everything" : state.serverType;
}

export const isFsd = () => serverKind() === "fsd";

let _detecting = null;

/** Finds which server is at the address, once per address (Settings' choice wins), and what fsd can do. */
export function detectServer(force = false) {
  if (force) _detecting = null;
  _detecting ??= (async () => {
    if (!state.serverUrl || state.serverType === "everything") return serverKind();
    let body = null;
    try {
      const res = await fetch(`${base()}/health`, { signal: AbortSignal.timeout(3000) });
      body = res.ok ? await res.json() : null;
    } catch {}
    // An fsd before the Trash ignores `trash=true` and deletes for good: offered only when it says so.
    state.fsdTrash = body?.trash === true;
    state.fsdRestore = body?.restore === true;
    if (state.serverType === "auto") {
      const kind = body && typeof body.status === "string" ? "fsd" : "everything";
      state.detectedType = kind;
      persist("detectedType", kind);
    }
    debug("[fetch] server detected", { url: state.serverUrl, kind: serverKind(), trash: state.fsdTrash });
    return serverKind();
  })();
  return _detecting;
}

/** Headers for fsd's API: the token, when one is set in Settings. */
export function fsdHeaders(extra = {}) {
  return state.token ? { ...extra, Authorization: `Bearer ${state.token}` } : extra;
}

/** fsd's answer to `path` (`/search?…`) as JSON; its error words when it fails. */
export async function fsdJson(path, init = {}) {
  const res = await fetch(base() + path, { ...init, headers: fsdHeaders(init.headers) });
  let body = null;
  try {
    body = await res.json();
  } catch {}
  if (!res.ok) {
    if (res.status === 401)
      throw new Error(`fsd wants its token for this: set it in Settings (${body?.error || "unauthorized"}).`);
    throw new Error(body?.error || `HTTP ${res.status}`);
  }
  return body;
}
