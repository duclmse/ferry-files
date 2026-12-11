// Progress of a copy, move or upload, and copies and moves themselves: fsd streams their progress
// as server-sent events.
import { id } from "../utils/utils.js";
import { base, fsdHeaders } from "../server/server.js";
import { baseName } from "../utils/path.js";

const progress = id("op-progress");

export function showProgress(text, frac) {
  if (!progress) return;
  progress.classList.add("open");
  progress.querySelector(".op-progress-text").textContent = text;
  progress.querySelector(".op-progress-bar span").style.width = `${Math.round((frac || 0) * 100)}%`;
}

export function hideProgress() {
  progress?.classList.remove("open");
}

/**
 * Copies or moves `from` to `to` with fsd streaming its progress: `{processed, total, current,
 * done, error}` events, the last with `done`. `label` heads the progress shown.
 */
export async function fromTo(op, from, to, label) {
  const res = await fetch(`${base()}/fs/${op}?stream=true`, {
    method: "POST",
    headers: fsdHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify({ from, to }),
  });
  if (!res.ok || !res.body) {
    // Refused before it began: the answer is JSON, as any of fsd's errors.
    let body = null;
    try {
      body = await res.json();
    } catch {}
    if (res.status === 401) throw new Error(`fsd wants its token for this: set it in Settings (${body?.error || "unauthorized"}).`);
    throw new Error(body?.error || `HTTP ${res.status}`);
  }
  const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
  let buf = "";
  for (;;) {
    const { value, done } = await reader.read();
    if (done) break;
    buf += value;
    let end;
    while ((end = buf.indexOf("\n\n")) >= 0) {
      const chunk = buf.slice(0, end);
      buf = buf.slice(end + 2);
      const data = chunk
        .split("\n")
        .filter((l) => l.startsWith("data:"))
        .map((l) => l.slice(5).trim())
        .join("\n");
      if (!data) continue;
      let ev;
      try {
        ev = JSON.parse(data);
      } catch {
        continue;
      }
      if (ev.error) throw new Error(ev.error);
      if (label) {
        const n = ev.total ? ` ${ev.processed}/${ev.total}` : "";
        showProgress(`${label}${n}${ev.current ? ` · ${baseName(ev.current)}` : ""}`, ev.total ? ev.processed / ev.total : 0);
      }
      if (ev.done) return;
    }
  }
}
