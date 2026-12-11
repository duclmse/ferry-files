// An EPUB book, read by ferry-logic (`books::epub`, in WebAssembly) as Ferry reads it: its title
// and authors, the chapters with the contents' names, and one chapter at a time with its
// pictures, each fetched as it's shown. A chapter is shown in a sandboxed frame, so nothing in
// the book runs in the page.
import { openEpub } from "../wasm/logic.js";
import { escHtml } from "../utils/xml.js";
import { q } from "../utils/dom.js";

// The book shown: one at a time stays open in the module.
let _book = null;

/** The frame's page: the chapter in the page's colours and a reading face. */
function _page(body) {
  const css = getComputedStyle(document.documentElement);
  const v = (name) => css.getPropertyValue(name).trim();
  return `<!DOCTYPE html><html><head><meta charset="utf-8"><style>
    body { margin: 20px 24px; background: ${v("--bg")}; color: ${v("--text")};
      font: 15px/1.7 Georgia, "Iowan Old Style", serif; word-break: break-word; }
    a { color: ${v("--accent")}; }
    img, svg, video { max-width: 100%; height: auto; }
    h1, h2, h3 { line-height: 1.3; }
    table { border-collapse: collapse; }
    td, th { border: 1px solid ${v("--border2")}; padding: 4px 8px; }
  </style></head><body>${body}</body></html>`;
}

export async function loadEpub(url, body) {
  const book = await openEpub(url);
  _book?.close();
  _book = book;
  if (!body.isConnected) return;
  const by = book.creators?.length ? ` — ${escHtml(book.creators.join(", "))}` : "";
  const options = book.chapters
    .map((c, i) => `<option value="${i}">${" ".repeat(Math.max(0, c.depth - 1))}${escHtml(c.label)}</option>`)
    .join("");
  body.innerHTML = `<div class="fcp-epub">
    <div class="fcp-epub-about"><strong>${escHtml(book.title || "Untitled")}</strong>${by}</div>
    <div class="fcp-epub-bar">
      <button class="fcp-action" data-step="-1" title="Previous chapter">‹</button>
      <select class="fcp-epub-chapters" title="Chapter">${options}</select>
      <button class="fcp-action" data-step="1" title="Next chapter">›</button>
    </div>
    <iframe class="fcp-epub-page" sandbox="" title="Chapter"></iframe>
  </div>`;

  const pick = q(".fcp-epub-chapters", body);
  const frame = q(".fcp-epub-page", body);
  // The chapter asked for last: an earlier one still fetching doesn't replace it.
  let shown = 0;
  const show = async (i) => {
    const n = Math.min(Math.max(i, 0), book.chapters.length - 1);
    shown = n;
    pick.value = String(n);
    q('[data-step="-1"]', body).disabled = n === 0;
    q('[data-step="1"]', body).disabled = n === book.chapters.length - 1;
    let page;
    try {
      page = _page(await book.chapter(book.chapters[n].path));
    } catch (e) {
      page = _page(`<p>${escHtml(e.message)}</p>`);
    }
    if (shown === n && body.isConnected) frame.srcdoc = page;
  };
  pick.addEventListener("change", () => show(Number(pick.value)));
  for (const b of body.querySelectorAll("[data-step]"))
    b.addEventListener("click", () => show(Number(pick.value) + Number(b.dataset.step)));
  await show(0);
}
