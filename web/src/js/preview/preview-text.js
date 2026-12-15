import { getFileExt } from "../utils/utils.js";

// CodeMirror comes from esm.sh, imported the first time a text preview opens: imported at the top
// of this file, the page couldn't start without the internet (a browser loads a module's imports
// before running any of it). Without it, a text preview is plain text (`createEditorView`).
//
// These URLs must stay byte-for-byte identical to the "@codemirror/view" /
// "@codemirror/state" entries in index.html's importmap — the browser's module
// cache is keyed by exact URL, so matching them (including ?external=) is what
// makes this share one instance with every other package that imports those
// bare specifiers (lang packs, basicSetup, oneDark, etc). Without a matching
// ?external= here, esm.sh bundles this file's own unpinned copy of its peer
// deps, and CodeMirror's instanceof-based extension checks silently break (no
// syntax highlighting, or a thrown "Unrecognized extension value" error).
let _core = null;
function loadCore() {
  _core ??= Promise.all([
    import("https://esm.sh/@codemirror/view@6.41.1?external=@codemirror/state,@codemirror/view"),
    import("https://esm.sh/@codemirror/state@6.6.0?external=@codemirror/state"),
    import(
      "https://esm.sh/codemirror@6.0.2?external=@codemirror/state,@codemirror/view,@codemirror/language,@codemirror/commands,@codemirror/search,@codemirror/autocomplete,@codemirror/lint"
    ),
    import(
      "https://esm.sh/@codemirror/theme-one-dark@6.1.3?external=@codemirror/state,@codemirror/view,@codemirror/language,@lezer/highlight"
    ),
  ]).then(([view, state, setup, dark]) => ({
    EditorView: view.EditorView,
    EditorState: state.EditorState,
    basicSetup: setup.basicSetup,
    oneDark: dark.oneDark,
  }));
  // Failed (offline): asked again next time.
  _core.catch(() => (_core = null));
  return _core;
}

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

// langCache is a pure extension→LanguageSupport cache, safely shared across both panes.
export const textViewer = {
  langCache: {},
};

async function getLangExtension(ext) {
  if (ext in textViewer.langCache) return textViewer.langCache[ext];
  const loader = LANG_LOADERS[ext];
  if (!loader) {
    textViewer.langCache[ext] = null;
    return null;
  }
  // Offline, or the pack missing: the text without its colours, asked again next time.
  const langExt = await loader().catch(() => null);
  if (langExt) textViewer.langCache[ext] = langExt;
  return langExt;
}

/**
 * `text` in a read-only CodeMirror in `parent`; plain text when CodeMirror can't be fetched.
 * Returns what `.destroy()` takes away.
 */
export async function createEditorView(text, parent, ext) {
  let cm;
  try {
    cm = await loadCore();
  } catch {
    const pre = document.createElement("pre");
    pre.className = "fcp-plain";
    pre.textContent = text;
    parent.append(pre);
    return { destroy: () => pre.remove() };
  }
  const { EditorView, EditorState, basicSetup, oneDark } = cm;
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
