// Settings: the server's address and kind, fsd's token and index, hidden files.
import { persist, debug, id, elementEvt, idEvt, showToast, idAddClass, idRemoveClass } from "../utils/utils.js";
import { state } from "../state.js";
import { doSearch } from "../search.js";
import { serverChanged } from "../server/fetch.js";
import { renderPlaces } from "../sidebar.js";
import { detectServer, fsdJson, isFsd, serverKind } from "../server/server.js";
import { html } from "../utils/html.js";
import { escHtml } from "../utils/xml.js";

const serverUrl = id("server-url");
serverUrl.value = state.serverUrl;

// ─── Settings modal
export function openSettings() {
  idAddClass("settings-overlay", "open");
  if (isFsd()) showIndex();
}

// ─── fsd's index: what /stats and /watch_paths say
const num = (n) => (typeof n === "number" ? n.toLocaleString() : "—");

async function showIndex() {
  const box = id("index-status");
  if (!box) return;
  box.innerHTML = html`<dt>…</dt><dd></dd>`;
  const [stats, watched] = await Promise.allSettled([fsdJson("/stats"), fsdJson("/watch_paths")]);
  const rows = [];
  if (watched.status === "fulfilled") {
    const w = watched.value;
    rows.push(["State", w.crawled ? "Indexed, following changes" : "Indexing for the first time…"]);
    rows.push(["Watched", (w.watch_paths || []).join("\n") || "Nothing"]);
  }
  if (stats.status === "fulfilled") {
    const s = stats.value;
    rows.push(["Files", num(s.total_files)], ["Folders", num(s.total_dirs)]);
    rows.push(["Contents indexed", num(s.content_indexed)], ["In archives", num(s.archive_entries_indexed)]);
    rows.push(["Changes seen", num(s.events_processed)]);
    rows.push(["Last crawl", s.last_crawl_secs ? new Date(s.last_crawl_secs * 1000).toLocaleString() : "Not yet"]);
  } else {
    rows.push(["Counts", stats.reason?.message || "Not available"]);
  }
  box.innerHTML = rows
    .map(([k, v]) => html`<dt>${escHtml(k)}</dt><dd>${escHtml(v).replaceAll("\n", "<br>")}</dd>`)
    .join("");
}

idEvt("index-refresh", "click", () => showIndex());
idEvt("index-reindex", "click", async () => {
  try {
    await fsdJson("/reindex", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ full: false }),
    });
    showToast("fsd is looking over its folders again");
  } catch (e) {
    showToast(e.message);
  }
  setTimeout(showIndex, 1000);
});

export function closeSettings() {
  idRemoveClass("settings-overlay", "open");
}

idEvt("settings-btn", "click", () => {
  debug("[ui] settings open");
  openSettings();
});

idEvt("settings-close", "click", () => {
  debug("[ui] settings close");
  closeSettings();
});

idEvt("settings-overlay", "click", (e) => {
  if (e.target === e.currentTarget) closeSettings();
});

// ─── Server URL, kind and token
function showServerType() {
  document.querySelectorAll("[data-server-type]").forEach((b) => {
    b.classList.toggle("active", b.dataset.serverType === state.serverType);
  });
  const kind = serverKind();
  const found = id("server-type-found");
  if (found)
    found.textContent =
      state.serverType === "auto"
        ? `Found: ${kind === "fsd" ? "fsd" : "Everything (or no answer)"}.`
        : "";
  id("token-field")?.classList.toggle("hidden", kind !== "fsd");
  id("index-field")?.classList.toggle("hidden", kind !== "fsd");
  document.body.classList.toggle("fsd", kind === "fsd");
  const logo = id("logo-text");
  if (logo) logo.innerHTML = kind === "fsd" ? "fs<span>d</span>" : "Every<span>thing</span>";
  document.title = kind === "fsd" ? "fsd" : "Everything Search";
}

async function serverMoved() {
  await serverChanged();
  showServerType();
  renderPlaces();
  if (state.search.query || state.search.folderPath) doSearch(0);
}

elementEvt(serverUrl, "change", () => {
  state.serverUrl = serverUrl.value.trim();
  debug("[ui] server URL change", { url: state.serverUrl });
  persist("serverUrl", state.serverUrl);
  serverMoved();
});

document.querySelectorAll("[data-server-type]").forEach((b) => {
  elementEvt(b, "click", () => {
    state.serverType = b.dataset.serverType;
    persist("serverType", state.serverType);
    serverMoved();
  });
});

const tokenInput = id("server-token");
tokenInput.value = state.token;
elementEvt(tokenInput, "change", () => {
  state.token = tokenInput.value.trim();
  persist("token", state.token);
});

const hiddenToggle = id("hidden-toggle");
hiddenToggle.checked = state.showHidden;
elementEvt(hiddenToggle, "change", () => {
  state.showHidden = hiddenToggle.checked;
  persist("showHidden", state.showHidden);
  if (state.search.folderPath || state.search.query) doSearch(0);
});

detectServer().then(showServerType);
