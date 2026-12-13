import { readFileSync } from "node:fs";
import { resolve } from "path";
import { defineConfig } from "vite";
import { viteSingleFile } from "vite-plugin-singlefile";
import { createHtmlPlugin } from "vite-plugin-html";

let dir = (d) => resolve(import.meta.dirname, ...d);

// Minify whitespace inside html`...` tagged template literals.
// Uses a recursive descent parser so nested ${html`...`} are handled correctly.
function minifyHtmlLiterals() {
  return {
    name: "minify-html-literals",
    transform(code, id) {
      if (!/\.(?:[jt]sx?)$/.test(id) || !code.includes("html`")) return null;
      try {
        const result = rewriteCode(code);
        return result === code ? null : { code: result };
      } catch {
        return null;
      }
    },
  };
}

function rewriteCode(src) {
  let out = "",
    i = 0;
  while (i < src.length) {
    if (src.slice(i, i + 5) === "html`") {
      out += "html`";
      i += 5;
      const [body, next] = rewriteTemplate(src, i);
      out += body + "`";
      i = next;
    } else {
      out += src[i++];
    }
  }
  return out;
}

function rewriteTemplate(src, i) {
  const quasis = [];
  const exprs = [];
  let cur = "";
  while (i < src.length) {
    const ch = src[i];
    if (ch === "\\") {
      cur += ch + src[i + 1];
      i += 2;
    } else if (ch === "`") {
      quasis.push(cur);
      return [rebuild(quasis, exprs), i + 1];
    } else if (ch === "$" && src[i + 1] === "{") {
      quasis.push(cur);
      cur = "";
      i += 2;
      const [expr, next] = readExpr(src, i);
      exprs.push(expr);
      i = next;
    } else {
      cur += ch;
      i++;
    }
  }
  quasis.push(cur);
  return [rebuild(quasis, exprs), i];
}

function readExpr(src, i) {
  let out = "",
    depth = 1;
  while (i < src.length && depth > 0) {
    const ch = src[i];
    if (ch === "{") {
      depth++;
      out += ch;
      i++;
    } else if (ch === "}") {
      depth--;
      if (depth > 0) out += ch;
      i++;
    } else if (ch === "`") {
      i++;
      if (out.endsWith("html")) {
        out = out.slice(0, -4);
        const [body, next] = rewriteTemplate(src, i);
        out += "html`" + body + "`";
        i = next;
      } else {
        out += "`";
        const [body, next] = passTemplate(src, i);
        out += body + "`";
        i = next;
      }
    } else if (ch === '"' || ch === "'") {
      const [str, next] = readString(src, i, ch);
      out += str;
      i = next;
    } else {
      out += ch;
      i++;
    }
  }
  return [out, i];
}

function passTemplate(src, i) {
  let out = "";
  while (i < src.length) {
    const ch = src[i];
    if (ch === "\\") {
      out += ch + src[i + 1];
      i += 2;
    } else if (ch === "`") {
      return [out, i + 1];
    } else if (ch === "$" && src[i + 1] === "{") {
      out += "${";
      i += 2;
      const [expr, next] = readExpr(src, i);
      out += expr + "}";
      i = next;
    } else {
      out += ch;
      i++;
    }
  }
  return [out, i];
}

function readString(src, i, quote) {
  let out = quote;
  i++;
  while (i < src.length) {
    const ch = src[i];
    if (ch === "\\") {
      out += ch + src[i + 1];
      i += 2;
    } else if (ch === quote) {
      out += ch;
      i++;
      break;
    } else {
      out += ch;
      i++;
    }
  }
  return [out, i];
}

function rebuild(quasis, exprs) {
  return quasis
    .map((q, i) => {
      const m = q.replaceAll(/>\s+</g, "><").replaceAll(/\n\s*/g, " ").replaceAll(/ {2,}/g, " ");
      return m + (exprs[i] !== undefined ? "${" + exprs[i] + "}" : "");
    })
    .join("");
}

// `npm run dev` serves the module as fsd does, from where `npm run wasm` writes it.
function serveWasm() {
  return {
    name: "serve-logic-wasm",
    configureServer(server) {
      server.middlewares.use("/logic.wasm", (_req, res) => {
        res.setHeader("Content-Type", "application/wasm");
        res.end(readFileSync(dir(["..", "crates", "fs-daemon", "web", "logic.wasm"])));
      });
    },
  };
}

// One page, built to a single HTML file in fs-daemon's `web/`, which fsd embeds and serves at
// `/` (when `api.web_dir` isn't set), beside the module it fetches (`npm run wasm`). Cargo runs npm only when the page is missing: after a change, build here, then rebuild fsd.
export default defineConfig(({ mode }) => {
  const htmlRoot = dir(["src", "html"]);
  return {
    root: htmlRoot,
    define: {
      // Set VITE_DEBUG=1 to build with debug logs enabled.
      // In dev mode (vite serve) debug logs are always on.
      __DEBUG__: JSON.stringify(process.env.VITE_DEBUG === "1" || mode === "development"),
    },
    plugins: [
      viteSingleFile({
        useRecommendedBuildConfig: false,
      }),
      minifyHtmlLiterals(),
      serveWasm(),
      createHtmlPlugin({
        minify: {
          removeComments: true,
          collapseWhitespace: true,
        },
      }),
    ],
    build: {
      outDir: dir(["..", "crates", "fs-daemon", "web"]),
      emptyOutDir: false,
      rollupOptions: {
        external: [/^https:\/\//],
        input: resolve(htmlRoot, "index.html"),
        output: { codeSplitting: false },
      },
    },
  };
});
