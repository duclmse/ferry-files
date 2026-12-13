// Progress of a copy, move or upload, and copies and moves themselves: fsd streams their progress
// as server-sent events.
import { id, fmtSize } from "../utils/utils.js";
import { base, fsdHeaders } from "../server/server.js";
import { baseName, parentOf } from "../utils/path.js";

/**
 * fsd refused to replace `to` (409, or a move's rename that found it taken): something got there
 * after the page looked. Nothing was changed.
 */
const arrived = (to) =>
  new Error(
    `Something named "${baseName(to)}" appeared in ${baseName(parentOf(to)) || parentOf(to)} meanwhile, so nothing was replaced. Try again to be asked about it.`
  );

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
    if (res.status === 409) throw arrived(to);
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
      if (ev.error?.startsWith("already exists:")) throw arrived(to);
      if (ev.error) throw new Error(ev.error);
      if (label) {
        // Bytes when fsd sends them (one large file is one of one until it ends), else files.
        const bytes = ev.bytes_total > 0;
        const n = bytes
          ? ` ${fmtSize(ev.bytes_done)} of ${fmtSize(ev.bytes_total)}`
          : ev.total
            ? ` ${ev.processed}/${ev.total}`
            : "";
        const frac = bytes ? ev.bytes_done / ev.bytes_total : ev.total ? ev.processed / ev.total : 0;
        showProgress(`${label}${n}${ev.current ? ` · ${baseName(ev.current)}` : ""}`, frac);
      }
      if (ev.done) return;
    }
  }
}

/**
 * Sends `file` to fsd as `path` (`PUT /fs/write`), showing its bytes go: XMLHttpRequest, as
 * fetch can't tell how much of a body has been sent.
 */
export function putFile(path, file, label) {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open("PUT", `${base()}/fs/write?path=${encodeURIComponent(path)}`);
    for (const [k, v] of Object.entries(fsdHeaders())) xhr.setRequestHeader(k, v);
    xhr.upload.onprogress = (e) => {
      if (e.lengthComputable) showProgress(`${label} ${fmtSize(e.loaded)} of ${fmtSize(e.total)}`, e.loaded / e.total);
    };
    xhr.onload = () => {
      if (xhr.status >= 200 && xhr.status < 300) return resolve();
      let body = null;
      try {
        body = JSON.parse(xhr.responseText);
      } catch {}
      if (xhr.status === 401)
        return reject(new Error(`fsd wants its token for this: set it in Settings (${body?.error || "unauthorized"}).`));
      if (xhr.status === 409) return reject(arrived(path));
      reject(new Error(body?.error || `HTTP ${xhr.status}`));
    };
    xhr.onerror = () => reject(new Error("The upload didn't reach fsd"));
    xhr.send(file);
  });
}
