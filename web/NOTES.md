# fsd's web page — notes

## What it does

A file browser served by fsd at `/` (built into the binary from `crates/fs-daemon/web/index.html`). It
started as the Everything browser (github.com/duclmse/everything) and still talks to voidtools
[Everything's HTTP server](https://www.voidtools.com/support/everything/http/) too: search,
list/thumb/stack/finder views, previews (images, video, audio, PDF, code via CodeMirror, zip and tar),
keyboard navigation.

## Build

`npm install`, then `npm run build`: Vite with `vite-plugin-singlefile` writes one
`../crates/fs-daemon/web/index.html`, which `rest.rs` takes in with `include_str!` (cargo doesn't run
npm, so rebuild the page and commit it with a change to `src/`). `npm test` runs vitest; `npm run dev`
serves the page from Vite, where it talks to the address in Settings.

Some of the page is Ferry's Rust: `crates/ferry-logic` (the logic the app and the page share), built
for WebAssembly through `crates/ferry-wasm`. `npm run wasm` (Rust's `wasm32-unknown-unknown` target)
writes it into `src/js/wasm/logic.wasm.js` as base64, so the one HTML file carries it; run it, then
`npm run build`, after a change to either crate, and commit the file. `wasm/logic.js` starts it on
first use and calls it with text or a file's bytes in and JSON out, without wasm-bindgen. It gives the
search's words for fsd (`fsdWords`, in `server/query.js`'s `fsdQuery`), names in Ferry's order
(`nameOrder`, in `sortedItems`), the search box's suggestions (`complete`), a Word document as HTML
(`docxHtml`, `preview/preview-docx.js`) and EPUB books (`openEpub`, `preview/preview-epub.js`: a
chapter at a time, in a sandboxed frame). zip links getrandom's browser backend, whose wasm-bindgen
imports nothing calls; `logic.js` fills them with functions that throw.

## Two servers

`server/server.js` asks `GET /health`: fsd answers JSON `{status}`, so the page knows which it talks to
(Settings can say instead). Every call goes through `fetchResults`, `downloadUrl` and `probeDrives`,
which send it to the server's own API:

| | fsd | Everything |
| --- | --- | --- |
| search | `/search?q=` with the choices written into the query (`fsdQuery` in `server/query.js`) | `/?search=&json=1` |
| a folder | `/fs/read?path=` (whole; narrowed, sorted, paged here) | `/<path>/?json=1` |
| a file | `/fs/read?path=` (Range works) | `/<path>` |
| places | `/fs/drives`, else `/watch_paths` and `/` | drive letters probed |

Items keep Everything's shape (`type`, `name`, `path` = the folder, `size`, `date_modified` in
`fmtDate`'s units); fsd's are turned into it. Paths go through `utils/path.js`, which keeps `/` paths and
`C:\` paths each in their own form.

The filter button holds kind, size and date (`state.search.filter`, `.size`, `.date`), which combine and
search with nothing typed. They become query terms (`narrowSuffix`: `ext:`/`folder:`, `size:large`,
`dm:today`), the same for both servers; a folder listed whole by fsd is narrowed here the same way
(`ofSizeAndDate`), and on Everything a narrowed folder is a `parent:` search.

`files/ops.js` changes files through fsd's `/fs/*` routes with the token from Settings (`Authorization:
Bearer`): new folder, rename (a move), copy and move (`?stream=true`, read as server-sent events for the
progress strip, in bytes when fsd sends them; the folder is chosen in a picker that browses `/fs/read`), Trash (`/fs/delete?trash=true`,
offered only when `/health` says `trash: true`, since an older fsd would delete for good; what can't go
there may be deleted for good once asked), delete, upload (`PUT /fs/write` through XMLHttpRequest for its byte progress, or drop files on the list).
Delete is the Trash, Shift+Delete for good. After a move to the Trash an undo bar shows for 10 s (and
Ctrl/Cmd+Z works): `POST /fs/restore?path=` for each item, offered when `/health` says `restore: true`. Shown only with fsd (`body.fsd`). Settings shows `/stats`
and `/watch_paths`, and Update index posts `/reindex`.

## JS module map

| File                 | Responsibility                                                                                                                               |
| -------------------- | -------------------------------------------------------------------------------------------------------------------------------------------- |
| `state.js`           | Single global `state` object. No side effects — import freely.                                                                               |
| `utils.js`           | Formatting, `escHtml`/`highlight`, `persist`/`load`, file-type detection (`is`, `getIcon`), toast/context-menu helpers, `initSwipe`, `debug` |
| **Server layer** (`server/`) | |
| `server/server.js`   | Which server (`detectServer`, `serverKind`, `isFsd`), `base()`, fsd's token (`fsdHeaders`) and errors (`fsdJson`) |
| `server/fetch.js`    | `fetchResults()` (search and folders, both servers), `downloadUrl(item)`, places (`probeDrives`, `ensureDrivesProbed`), `serverChanged()` |
| `server/range.js`    | `fetchTail()`, `fetchRange()`, `fetchRangeFallback()`: parts of files for zips, tars and the hex view |
| `server/query.js`    | Pure: `fsdQuery()`, `narrowSuffix()`, `sortedItems()`, `ofKind()`, `ofSizeAndDate()`, `dateRange()` |
| **Files layer** (`files/`) | |
| `files/selection.js` | `selection`, `toggleSelection()`, `isSelected()`, `clearSelection()`, the selection bar |
| `files/download.js`  | `startDownload()`: saving what's selected to a folder on this computer |
| `files/ops.js`       | fsd's changes: `newFolder`, `rename`, `transfer` (copy/move), `trash` with undo, `remove`, `upload` |
| `files/progress.js`  | `fromTo()` (copy/move read as server-sent events), the progress strip |
| `files/picker.js`    | `pickFolder()`: the folder picker for copy and move |
| `files/actions.js`   | Where they're offered: context menu, address bar, selection bar, dropped files, Delete and Ctrl/Cmd+Z |
| `search.js`          | `doSearch(offset)`, `scheduleSearch()`, `parseUrlParams()`, `updateUrl()`                                                                    |
| `wasm/logic.js`      | ferry-logic in the page: `complete`, `fsdWords`, `nameOrder`, `docxHtml`, `openEpub` |
| `ui/ui-complete.js`  | The search box's suggestions from `complete`: Tab or a click takes one, ↑ ↓ pick, Enter takes the one picked |
| `sidebar.js`         | Recents, bookmarks (incl. pinned folders) — `initSidebar()`, `addRecentSearch()`, `addBookmark()`                                            |
| `text-viewer.js`     | Code/text pane via CodeMirror, PDF via pdf.js                                                                                                |
| `zip.js`             | `openZip(url)`, `extractEntry(url, entry)` — orchestrates fetch, cache, decompression                                                        |
| `zip-parser.js`      | Pure binary parsing: `parseEOCD()`, `parseCentralDirectory()`, `dosDate()`                                                                   |
| `zip-cache.js`       | IndexedDB + in-memory cache for ZIP central directory entries (24-hour TTL)                                                                  |
| `zip-viewer.js`      | `openZipInMain(item, onSelect, colIdx)`, `destroyZipViewer()` — ZIP browsing in overlay or column mode                                       |
| **UI layer**         |                                                                                                                                              |
| `ui.js`              | Thin orchestrator: imports sub-modules, document-level click handler (closes dropdowns/ctx menu), re-exports public API                      |
| `ui-view.js`         | Theme toggle, column chooser, sort menu, view buttons (`updateSortMenu`, `setViewButtons`)                                                   |
| `ui-filter.js`       | File-type filter dropdown, regex/case/word modifier buttons (`initFilterUI`, `setFilter`)                                                    |
| `ui-input.js`        | Search box, URL param parsing, `readUrlParams()`, `openFolderInApp()`                                                                        |
| `ui-main.js`         | Main content area: keyboard nav, context menu, click delegation for list/thumb/stack/sort                                                    |
| `ui-overlays.js`     | Context menu actions, keyboard shortcuts overlay, global hotkeys |
| `ui-settings.js`     | Settings: server address and kind, fsd token, index status, hidden files |
| **View layer**       |                                                                                                                                              |
| `view/finder.js`     | Finder column view: `renderFinderView()`, `openFinderFolder()`, `navigateFinderToPath()`, `openArchiveCol()`, `renderAddress()`              |
| `view/list.js`       | `renderList(results, query)` — sortable table view                                                                                           |
| `view/thumbs.js`     | `renderThumbs(results, query)`, `buildThumbCard(item, query)` — thumbnail grid                                                               |
| `view/stack.js`      | `renderStacks(results, query)` — grouped stack view                                                                                          |
| `view/pagination.js` | `renderPagination(total, offset)` — writes into `#pagination-slot`                                                                           |
| `view/index.js`      | Re-exports all four view render functions                                                                                                    |
| **Preview layer**    |                                                                                                                                              |
| `preview/preview.js` | `updatePreview(item)`, `clearPreview()`, `navigateImage(delta)`, `initPreviewResizing()`                                                     |
| `preview/xlsx/`      | The spreadsheet preview: `preview-xlsx.js` draws it from `workbook`, `model`, `styles`, `numfmt` and `render` |
| `index.js`           | Entry point: boot sequence, URL param init, popstate handler, address bar                                                                    |

## Action flow

### Boot (`index.js`)

1. `initFinderResizing()`, `initPreviewResizing()`, `updateSortMenu()`, `setViewButtons()`, `initFilterUI()` — restore persisted UI state to controls.
2. `readUrlParams()` — parses `?query=&path=&view=&by=&type=…` from the URL, writes into `state`, syncs controls. Returns `path` if a folder path was in the URL.
3. **If a path was in the URL** → `openFolderInApp(path)` (see below).  
   **If a query was in the URL** → `doSearch(0)`.

### User types in the search box (`ui-input.js`)

1. `input` event fires; 300 ms debounce starts.
2. `applyParsedSearch(parseSearchBox(raw))` is called after the debounce.
   - `parseSearchBox` pulls out `path:`, `sort:`, `type:`, `re:`, `cs:`, `ww:` key=value directives; bare words become the query.
   - `applyParsedSearch` updates `state.*` for each directive, then either calls `openFolderInApp(path)` (if only a path was given) or calls `doSearch(0)`.
3. `updateUrl()` is called inside `doSearch` to push the new state to browser history.

### `doSearch(offset)` (`search.js`)

1. Calls `destroyZipViewer()` to tear down any active ZIP viewer.
2. Builds `effectiveQuery` from `state.query` + optional `path:"…"` suffix.
3. Shows a spinner in `#main-content`.
4. `fetchResults(effectiveQuery, offset)` → GET to the Everything HTTP API.
5. On success, stores `state.results` and `state.total`.
6. Dispatches to the active view:
   - **`col`** → updates `state.finder.cols[0]` with the results, calls `renderFinderView()`.
   - **`list` / `thumb` / `stack`** → calls `renderList` / `renderThumbs` / `renderStacks`, injects HTML into `#main-content`, calls `renderPagination`.
7. `renderAddress(query)` or `renderFolderAddress(path)` updates the breadcrumb bar.
8. `addRecentSearch(query)` appends to sidebar recents (search queries only, not folder browsing).

### Clicking a folder item (`ui-input.js` → `openFolderInApp`)

1. `openFolderInApp(folderPath)` is called.
2. Writes `path:<folderPath>` into the search input (visible, editable).
3. Calls `renderFinderView()` to paint the existing column state immediately.
4. `navigateFinderToPath(folderPath)` walks each path segment:
   - For each segment, calls `openFinderFolder(parentColIdx, …)` which calls `fetchFolderContents()` and pushes a new column into `state.finder.cols`.
5. `updateUrl({ path: folderPath })` pushes to history.

### Clicking a ZIP file (`view/finder.js` → `zip-viewer.js`)

1. The finder click handler calls `openZipInMain(item, updatePreview, colIdx)`.
2. `_loadZip` pushes a loading col into `state.finder.cols` via `openArchiveCol(..., loading=true)`.
3. Fetches ZIP tail → parses EOCD → fetches central directory → builds node tree in a Worker.
4. On completion, updates the finder col with items and `onFolderOpen`/`onFileOpen` callbacks.
5. Clicking a file entry calls `_previewEntry` → range-fetches compressed bytes → decompresses → blob URL → `updatePreview`.
6. Clicking a folder entry calls `openArchiveCol` recursively for that subtree.

### Clicking a file item → preview pane (`preview/preview.js`)

1. `updatePreview(item)` is called with `{ name, path, url, size }`.
2. Resets `_imgState`, `_vidState`, `_pdfState`; sets `state.selected = item`.
3. `_render()` adds `.open` to `#preview-pane`, builds the pane HTML (header + toolbar + body), and injects it.
4. `_attachMediaControls()` wires up zoom/rotate/seek/nav buttons and wheel zoom.
5. `_loadContent()` is called for code/text/PDF files (async); images and video/audio are rendered inline via `<img>`/`<video>`/`<audio>` tags.

### Image keyboard/swipe navigation (`preview/preview.js`)

`navigateImage(delta)`:

1. Finds the image pool — either `state.finder.cols[n].items` (the column that owns `state.selected`) for finder view, or `state.results` for search views.
2. Filters the pool to images only via `is(name, "image")`.
3. Finds the current image's index, advances by `delta`, calls `updatePreview` on the next item.

## CSS module map

| File           | What to edit when you need to change…                    |
| -------------- | -------------------------------------------------------- |
| `vars.css`     | Color tokens (Ferry's palette: `--frame` around the paper `--bg`), fonts, border-radius |
| `frame.css`    | Ferry's layout, imported last: activity bar, sidebar beside it, the inset pane with its toolbar and status bar |
| `header.css`   | Header layout, search bar, type-filter pill              |
| `settings.css` | Settings dialog, theme toggle                            |
| `toolbar.css`  | Bottom toolbar, sort menu, view buttons, column chooser  |
| `address.css`  | Address bar, breadcrumb, path input                      |
| `list.css`     | List table columns, column-visibility body classes       |
| `thumbs.css`   | Thumbnail grid, file-type icon badges                    |
| `stack.css`    | Grouped stack sections                                   |
| `finder.css`   | Finder columns, split handle, content pane               |
| `viewer.css`   | TV overlay, nav buttons, zoom indicator, PDF, CodeMirror |
| `misc.css`     | Spinner, state boxes, pagination, ctx menu, toast        |

## localStorage keys (prefix `evth_`)

| Key              | Default                  | Notes                                         |
| ---------------- | ------------------------ | --------------------------------------------- |
| `serverUrl`      | `http://localhost`       | Everything HTTP server base URL               |
| `theme`          | `"auto"`                 | `"auto"` \| `"light"` \| `"dark"`             |
| `sort`           | `"name"`                 | Column key passed to API                      |
| `asc`            | `true`                   |                                               |
| `filter`         | `"all"`                  | File-type filter                              |
| `view`           | `"list"`                 | `"list"` \| `"thumb"` \| `"stack"` \| `"col"` |
| `listCols`       | `{path,size,date: true}` | Column visibility in list view                |
| `stackCollapsed` | `{}`                     | Which stack groups are collapsed              |

## Adding a viewable file type

1. **images/video/audio** — add the extension to `EXT_TYPES.<type>` in `utils.js`.
2. **code/text** — add the extension to `TEXT_EXTS` (and optionally a `LANG_ENTRIES` entry) in `text-viewer.js`.
3. **new media category** — add a branch in `_render()` / `_bodyHtml()` in `preview/preview.js`; add an entry to `EXT_TYPES` in `utils.js`.
