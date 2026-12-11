// fsd, the server the page talks to: its address, what it can do, its token and errors.
import { debug } from "../utils/utils.js";
import { state } from "../state.js";

export const base = () => (state.serverUrl || "").replace(/\/$/, "");

let _asking = null;

/** Asks fsd's /health, once per address, what it can do: put in the Trash and take back out. */
export function detectServer(force = false) {
  if (force) _asking = null;
  _asking ??= (async () => {
    let body = null;
    try {
      const res = await fetch(`${base()}/health`, { signal: AbortSignal.timeout(3000) });
      body = res.ok ? await res.json() : null;
    } catch {}
    // An fsd before the Trash ignores `trash=true` and deletes for good: offered only when it says so.
    state.fsdTrash = body?.trash === true;
    state.fsdRestore = body?.restore === true;
    debug("[fetch] server asked", { url: state.serverUrl, trash: state.fsdTrash, restore: state.fsdRestore });
  })();
  return _asking;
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
