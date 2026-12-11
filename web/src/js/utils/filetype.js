import { html } from "./html.js";
import { pdf } from "../preview/preview-pdf.js";
import { getFileExt } from "./format.js";

export const ICON_MAP = {
  folder: ["icon-folder", "📁"],
  image: ["icon-image", "🖼️"],
  video: ["icon-video", "🎬"],
  audio: ["icon-audio", "🎵"],
  code: ["icon-code", "📄"],
  font: ["icon-font", "🔤"],
  doc: ["icon-doc", "📝"],
  arch: ["icon-arch", "📦"],
  zip: ["icon-zip", "🗃️"],
  pdf: ["icon-pdf", "📕"],
  file: ["icon-file", "📄"],
};

// prettier-ignore
// Preview capability — what the pane can actively render.
// Order matters: first match wins, so specific types (markdown, csv, epub…) come before generic text.
export const PREVIEW_EXTS = {
  image:    ["jpg", "jpeg", "png", "gif", "bmp", "webp", "svg", "ico", "tiff", "avif"],
  video:    ["mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "m4v", "ts", "m2ts"],
  audio:    ["mp3", "flac", "wav", "ogg", "m4a", "aac", "wma", "opus"],
  pdf:      ["pdf"],
  font:     ["ttf", "otf", "woff", "woff2"],
  epub:     ["epub"],
  docx:     ["docx", "odt"],
  xlsx:     ["xlsx", "xlsm"],
  tar:      ["tar", "tgz", "gz"],
  markdown: ["md", "markdown", "mdx"],
  csv:      ["csv", "tsv", "tab", "psv"],
  text: [
    "bat", "c", "cc", "cjs", "cpp", "cs", "css", "csv", "env", "go", "h", "hpp",
    "htm", "html", "ini", "java", "js", "json", "jsonc", "jsx", "kt", "less",
    "log", "lua", "mjs", "php", "ps1", "py", "pyw", "rb", "rs", "rst", "scss",
    "sh", "sql", "toml", "ts", "tsx", "txt", "vim", "xml", "yaml", "yml",
  ],
};

// prettier-ignore
// Visual/organisational categories — used for icons, filter chips, and stack grouping.
export const EXT_TYPES = {
  image: [...PREVIEW_EXTS.image, "heic"],
  video: [...PREVIEW_EXTS.video],
  audio: [...PREVIEW_EXTS.audio],
  code: [...PREVIEW_EXTS.text, ...PREVIEW_EXTS.markdown, ...PREVIEW_EXTS.csv, "txt"],
  doc: ["doc", "docx", "epub", "odp", "ods", "odt", "pdf", "ppt", "pptx", "rtf", "xls", "xlsx"],
  arch: ["zip", "rar", "7z", "tar", "tgz", "gz", "bz2", "xz", "cab", "iso", "dmg"],
  font: ["ttf", "otf", "woff", "woff2", "eot"],
  zip: ["zip", "jar", "war", "ear", "cbz", "docx", "xlsx", "pptx"],
  pdf: ["pdf"],
};

export function getFileType(name, isFolder, typeSet) {
  if (isFolder) return "folder";
  const ext = getFileExt(name);
  let keys = typeSet ?? Object.keys(EXT_TYPES);
  for (const key of keys) {
    if (EXT_TYPES[key]?.includes(ext)) return key;
  }
  return "file";
}

export function getIcon(name, isFolder, large = false) {
  const type = getFileType(name, isFolder);
  let icon = ICON_MAP[type];
  const [cls, emoji] = icon || ICON_MAP.file;
  return large
    ? html`<span class="file-icon-lg">${emoji}</span>`
    : html`<span class="file-icon ${cls}">${emoji}</span>`;
}

export function is(name, type) {
  return EXT_TYPES[type]?.includes(getFileExt(name));
}

export function getPreviewType(name) {
  const ext = getFileExt(name);
  for (const [type, exts] of Object.entries(PREVIEW_EXTS)) {
    if (exts.includes(ext)) return type;
  }
  return null;
}

export function typeOf(name) {
  let types = ["image", "video", "audio", "pdf"];
  for (const type of types) {
    if (is(name, type)) {
      return type;
    }
  }
  return "file";
}
