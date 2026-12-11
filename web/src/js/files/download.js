import { debug, elementEvt, showToast } from "../utils/utils.js";
import { downloadUrl, fetchResults } from "../server/fetch.js";
import { openZip, extractEntry } from "../archive/zip.js";
import { openTar, extractTarEntry } from "../archive/tar.js";
import { fullPath } from "../utils/path.js";
import { selection } from "./selection.js";

elementEvt(document, "click", (e) => {
  if (e.target.closest("#sel-save-btn")) startDownload();
});

export async function startDownload() {
  if (!selection.size) return;
  if (!window.showDirectoryPicker) {
    showToast("File System API not supported in this browser");
    return;
  }
  let dirHandle;
  try {
    dirHandle = await window.showDirectoryPicker({ mode: "readwrite" });
  } catch (e) {
    if (e.name !== "AbortError") showToast("Could not open folder: " + e.message);
    return;
  }

  const items = [...selection.values()];
  const prefix = _commonPrefix(items);
  let done = 0;
  let errors = 0;

  showToast(`Saving ${items.length} item${items.length !== 1 ? "s" : ""}…`);
  debug("[download] startDownload", { count: items.length, prefix });

  for (const item of items) {
    try {
      const relParts = _relPath(item, prefix);
      const targetDir = relParts.length > 1 ? await _ensureDir(dirHandle, relParts.slice(0, -1)) : dirHandle;
      if (item.type === "folder") {
        const folderDir = await targetDir.getDirectoryHandle(item.name, { create: true });
        await _writeFolder(folderDir, item);
      } else {
        await _writeItem(targetDir, item.name, downloadUrl(item));
      }
      done++;
    } catch (e) {
      debug("[download] error", { item, error: e.message });
      errors++;
    }
  }

  showToast(errors ? `Saved ${done}, ${errors} failed` : `Saved ${done} item${done !== 1 ? "s" : ""}`);
}

async function _writeItem(dirHandle, name, url) {
  const lname = name.toLowerCase();
  if (lname.endsWith(".zip")) {
    const stem = name.replace(/\.zip$/i, "");
    const archDir = await dirHandle.getDirectoryHandle(stem, { create: true });
    await _writeZip(archDir, url);
  } else if (lname.endsWith(".tar.gz") || lname.endsWith(".tgz") || lname.endsWith(".tar")) {
    const stem = name.replace(/\.(tar\.gz|tgz|tar)$/i, "");
    const archDir = await dirHandle.getDirectoryHandle(stem, { create: true });
    await _writeTar(archDir, url);
  } else if (lname.endsWith(".gz")) {
    const outName = name.slice(0, -3);
    const bytes = await _gunzip(url);
    await _saveBytes(dirHandle, outName, bytes);
  } else {
    await _streamToFile(dirHandle, name, url);
  }
}

/** A .gz file unpacked by the browser as it streams. */
async function _gunzip(url) {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`HTTP ${res.status} fetching ${url}`);
  return new Uint8Array(await new Response(res.body.pipeThrough(new DecompressionStream("gzip"))).arrayBuffer());
}

async function _writeFolder(dirHandle, item) {
  const folderPath = fullPath(item);
  debug("[download] writeFolder", { folderPath });
  let offset = 0;
  for (;;) {
    const { results, totalResults, error } = await fetchResults("", offset, folderPath);
    if (error) throw new Error(error);
    for (const child of results) {
      if (child.type === "folder") {
        const subDir = await dirHandle.getDirectoryHandle(child.name, { create: true });
        await _writeFolder(subDir, child);
      } else {
        await _writeItem(dirHandle, child.name, downloadUrl(child));
      }
    }
    offset += results.length;
    if (!results.length || offset >= totalResults) break;
  }
}

async function _writeZip(dirHandle, url) {
  const { entries } = await openZip(url);
  for (const entry of entries) {
    const parts = entry.filename.split("/").filter(Boolean);
    if (!parts.length) continue;
    if (entry.filename.endsWith("/") || entry.compressedSize === 0 && entry.filename.endsWith("/")) {
      await _ensureDir(dirHandle, parts);
    } else {
      const dir = parts.length > 1 ? await _ensureDir(dirHandle, parts.slice(0, -1)) : dirHandle;
      const bytes = await extractEntry(url, entry);
      await _saveBytes(dir, parts[parts.length - 1], bytes);
    }
  }
}

async function _writeTar(dirHandle, url) {
  const { entries } = await openTar(url);
  for (const entry of entries) {
    const parts = entry.name.split("/").filter(Boolean);
    if (!parts.length) continue;
    if (entry.type === "5" || entry.name.endsWith("/")) {
      await _ensureDir(dirHandle, parts);
    } else {
      const dir = parts.length > 1 ? await _ensureDir(dirHandle, parts.slice(0, -1)) : dirHandle;
      const bytes = await extractTarEntry(url, entry);
      await _saveBytes(dir, parts[parts.length - 1], bytes);
    }
  }
}

async function _streamToFile(dirHandle, name, url) {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  const fh = await dirHandle.getFileHandle(name, { create: true });
  const w = await fh.createWritable();
  await res.body.pipeTo(w);
}

async function _saveBytes(dirHandle, name, bytes) {
  const fh = await dirHandle.getFileHandle(name, { create: true });
  const w = await fh.createWritable();
  await w.write(bytes);
  await w.close();
}

function _commonPrefix(items) {
  if (!items.length) return [];
  const paths = items.map((it) => (it.path ? it.path.split(/[\\/]/).filter(Boolean) : []));
  const first = paths[0];
  let len = first.length;
  for (const p of paths.slice(1)) {
    let i = 0;
    while (i < len && i < p.length && first[i] === p[i]) i++;
    len = i;
  }
  return first.slice(0, len);
}

function _relPath(item, prefix) {
  const parts = item.path ? item.path.split(/[\\/]/).filter(Boolean) : [];
  return [...parts.slice(prefix.length), item.name];
}

async function _ensureDir(root, parts) {
  let dir = root;
  for (const part of parts) {
    if (part) dir = await dir.getDirectoryHandle(part, { create: true });
  }
  return dir;
}
