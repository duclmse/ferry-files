import { getFileExt } from "../utils/utils.js";

// These URLs must stay byte-for-byte identical to the "@codemirror/view" /
// "@codemirror/state" entries in index.html's importmap — the browser's module
// cache is keyed by exact URL, so matching them (including ?external=) is what
// makes this share one instance with every other package that imports those
// bare specifiers (lang packs, basicSetup, oneDark, etc). Without a matching
// ?external= here, esm.sh bundles this file's own unpinned copy of its peer
// deps, and CodeMirror's instanceof-based extension checks silently break (no
// syntax highlighting, or a thrown "Unrecognized extension value" error).
import { EditorView } from "https://esm.sh/@codemirror/view@6.41.1?external=@codemirror/state,@codemirror/view";
import { EditorState } from "https://esm.sh/@codemirror/state@6.6.0?external=@codemirror/state";
import { basicSetup } from "https://esm.sh/codemirror@6.0.2?external=@codemirror/state,@codemirror/view,@codemirror/language,@codemirror/commands,@codemirror/search,@codemirror/autocomplete,@codemirror/lint";
import { oneDark } from "https://esm.sh/@codemirror/theme-one-dark@6.1.3?external=@codemirror/state,@codemirror/view,@codemirror/language,@lezer/highlight";

// Lang packs are fetched on demand from the CDN.
// ?external= ensures they share the same @codemirror/state instance as the core above.
const CDN = "https://esm.sh";
const EXT =
  "external=@codemirror/state,@codemirror/view,@codemirror/language,@lezer/highlight,@lezer/common,@lezer/lr";
const _lang = (pkg, opts) => () =>
  import(`${CDN}/@codemirror/lang-${pkg}?${EXT}`).then((m) => m[pkg](opts));

// Maps file extension → () => Promise<LanguageSupport>
const js = "javascript";
const LANG_LOADERS = {
  js: _lang(js),
  mjs: _lang(js),
  cjs: _lang(js),
  jsx: _lang(js, { jsx: true }),
  ts: _lang(js, { typescript: true }),
  tsx: _lang(js, { typescript: true, jsx: true }),
  py: _lang("python"),
  pyw: _lang("python"),
  rs: _lang("rust"),
  go: _lang("go"),
  java: _lang("java"),
  kt: _lang("java"),
  sql: _lang("sql"),
  html: _lang("html"),
  htm: _lang("html"),
  css: _lang("css"),
  scss: _lang("css"),
  less: _lang("css"),
  json: _lang("json"),
  jsonc: _lang("json"),
  xml: _lang("xml"),
  svg: _lang("xml"),
  md: _lang("markdown"),
  cpp: _lang("cpp"),
  cc: _lang("cpp"),
  c: _lang("cpp"),
  h: _lang("cpp"),
  hpp: _lang("cpp"),
  php: _lang("php"),
  yaml: _lang("yaml"),
  yml: _lang("yaml"),
};

export const textViewer = {
  langCache: {},
  paneView: null,
  textCache: {},
};

async function getLangExtension(ext) {
  if (ext in textViewer.langCache) return textViewer.langCache[ext];
  const loader = LANG_LOADERS[ext];
  if (!loader) {
    textViewer.langCache[ext] = null;
    return null;
  }
  const langExt = await loader();
  textViewer.langCache[ext] = langExt;
  return langExt;
}

export async function createEditorView(text, parent, ext) {
  const langExt = await getLangExtension(ext);
  const dt = document.documentElement.dataset.theme;
  const useDark =
    dt === "dark" ||
    (dt !== "light" && !globalThis.matchMedia("(prefers-color-scheme: light)").matches);
  return new EditorView({
    state: EditorState.create({
      doc: text,
      extensions: [
        basicSetup,
        EditorState.readOnly.of(true),
        EditorView.lineWrapping,
        ...(useDark ? [oneDark] : []),
        ...(langExt ? [langExt] : []),
      ],
    }),
    parent,
  });
}
