import { html } from "./html.js";
import { escHtml } from "./xml.js";

export function getFileExt(name) {
  return (name.split(".").pop() || "").toLowerCase();
}

export function fmtSize(bytes) {
  if (bytes == null || bytes === "") return "—";
  bytes = Number.parseInt(bytes, 10);
  if (Number.isNaN(bytes)) return "—";
  if (bytes === 0) return "0 B";
  const u = ["B", "KB", "MB", "GB", "TB"];
  const i = Math.floor(Math.log(bytes) / Math.log(1024));
  return (bytes / Math.pow(1024, i)).toFixed(i > 0 ? 1 : 0) + " " + u[i];
}

export function fmtDate(ts) {
  if (!ts) return "—";
  try {
    const d = new Date(ts / 100000);
    return (
      d.toLocaleDateString(undefined, { year: "2-digit", month: "short", day: "numeric" }) +
      " " +
      d.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" })
    );
  } catch {
    return "—";
  }
}

export function highlight(text, query) {
  if (!query) return escHtml(text);
  const idx = text.toLowerCase().indexOf(query.toLowerCase());
  if (idx === -1) return escHtml(text);
  return (
    escHtml(text.slice(0, idx)) +
    html`<mark class="highlight">${escHtml(text.slice(idx, idx + query.length))}</mark>` +
    escHtml(text.slice(idx + query.length))
  );
}
