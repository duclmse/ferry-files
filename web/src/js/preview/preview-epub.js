import { openZip, extractEntry } from "../archive/zip.js";
import { q } from "../utils/dom.js";

function _norm(path) { return path.replace(/\\/g, "/"); }

async function _getText(url, entries, path) {
  const norm = _norm(path).toLowerCase();
  const e = entries.find(e => _norm(e.filename).toLowerCase() === norm);
  if (!e) return null;
  return new TextDecoder("utf-8").decode(await extractEntry(url, e));
}

function _extractBody(html) {
  return (html.match(/<body[^>]*>([\s\S]*?)<\/body>/i)?.[1] ?? html)
    .replace(/<script[\s\S]*?<\/script>/gi, "")
    .replace(/<link[^>]+>/gi, "")
    .replace(/<img([^>]+)src="(?!data:)([^"]+)"/gi, "<img$1src=\"\""); // strip relative img src
}

export async function loadEpub(url, body) {
  const { entries } = await openZip(url);

  // 1. container.xml → OPF path
  const containerXml = await _getText(url, entries, "META-INF/container.xml");
  if (!containerXml) throw new Error("Not a valid EPUB (missing META-INF/container.xml)");

  const opfPath = containerXml.match(/full-path="([^"]+)"/i)?.[1];
  if (!opfPath) throw new Error("Cannot find OPF path in container.xml");

  const opfDir = opfPath.includes("/") ? opfPath.slice(0, opfPath.lastIndexOf("/") + 1) : "";

  // 2. OPF → manifest + spine
  const opfXml = await _getText(url, entries, opfPath);
  if (!opfXml) throw new Error(`Cannot find OPF file: ${opfPath}`);

  const manifest = {};
  for (const m of opfXml.matchAll(/<item\s[^>]*\bid="([^"]+)"[^>]+href="([^"]+)"/gi))
    manifest[m[1]] = m[2].split("#")[0];

  const spine = [...opfXml.matchAll(/<itemref\s[^>]*\bidref="([^"]+)"/gi)]
    .map(m => manifest[m[1]])
    .filter(Boolean);

  if (!spine.length) throw new Error("EPUB spine is empty");

  // 3. Extract first 3 chapters
  const MAX_CHAPTERS = 3;
  const chapters = [];
  for (const href of spine.slice(0, MAX_CHAPTERS)) {
    const text = await _getText(url, entries, opfDir + href);
    if (text) chapters.push(_extractBody(text));
  }

  if (!body.isConnected) return;
  body.innerHTML = `<div class="fcp-epub">${
    chapters.map(c => `<div class="fcp-epub-chapter">${c}</div>`)
      .join('<hr class="fcp-epub-sep">')
  }</div>`;

  if (spine.length > MAX_CHAPTERS) {
    const note = document.createElement("div");
    note.className = "fcp-hex-notice";
    note.textContent = `Showing ${MAX_CHAPTERS} of ${spine.length} chapters`;
    q(".fcp-epub", body).appendChild(note);
  }
}
