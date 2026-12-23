# fsd's web page — notes

## What it does

A file browser served by fsd at `/` (built into the binary from `crates/fs-daemon/web/index.html`). It
started as a browser for voidtools Everything's HTTP server (github.com/duclmse/everything) and now
talks to fsd alone: search, list/thumb/stack/finder views, previews (images, video, audio, PDF, code via CodeMirror, zip and tar),
keyboard navigation.

## Build

`scripts/ferry.sh build web` (`ferry.ps1` on Windows) does all of it: `npm install` when needed, `npm run wasm`,
`npm run build` and `npm test`, then prints the two files' sizes.
`scripts/ferry.sh run web` opens the page in the browser (`run --web` opens it beside the desktop app): it builds it first when a source
is newer, uses an fsd already running on the config (turning its REST server on if it's off, and
saying so if the page it serves isn't the one built), and otherwise runs a debug fsd until Ctrl+C.
Without a config of yours it writes one to `target/ferry-run/`, on port 7780, watching the repo,
where the page signs in with this computer's user name and password (`os_login`).

The steps:

`npm install`, then `npm run build`: Vite with `vite-plugin-singlefile` writes one
`../crates/fs-daemon/web/index.html`, which `rest.rs` takes in with `include_bytes!` (it isn't
kept in git: fsd's build.rs runs npm only when the file is missing, so rebuild the page after a change to `src/`). `npm test` runs vitest; `npm run dev`
serves the page from Vite, where it talks to the address in Settings.

Some of the page is Ferry's Rust: `crates/ferry-logic` (the logic the app and the page share), built
for WebAssembly with its `web` feature (`src/web.rs`, the module's exports). `npm run wasm` (Rust's `wasm32-unknown-unknown` target,
then `wasm-opt -Oz` from the pinned `binaryen` package, a sixth smaller) writes it to `../crates/fs-daemon/web/logic.wasm`, beside the page; run it after a change to
ferry-logic or ferry-zip. The file isn't kept in git: when it's missing, fsd's build.rs builds it (without wasm-opt). fsd builds it in too and serves it at `/logic.wasm` (gzipped, with an
ETag), so a browser keeps it while only the page changes; `npm run dev` serves it the same way.
`wasm/module.js` fetches and compiles it as the page starts (a top-level `await`, so the calls stay
synchronous; the tests read the file instead, `module.node.js`). `wasm/logic.js` starts it on first use and calls it with text or a file's bytes in and JSON out, without wasm-bindgen. It gives the
search's words for fsd (`fsdWords`, in `server/query.js`'s `fsdQuery`), names in Ferry's order
(`nameOrder`, in `sortedItems`), the search box's suggestions (`complete`), a Word document as HTML
(`docxHtml`, `preview/preview-docx.js`), a spreadsheet's sheets (`xlsxSheets`, `preview/preview-xlsx.js`), CSV and TSV files as tables (`delimitedSheet`, shown the same way) and EPUB books (`openEpub`, `preview/preview-epub.js`: a
chapter at a time, in a sandboxed frame). A plain zip on fsd is listed by fsd (`/fs/zip`,
`archive/zip.js`); the page fetches a file's bytes and the module unpacks them (`zipUnpack`). It reads
a whole zip itself only where fsd can't list it, as a zip unpacked from another zip.

## fsd

`server/server.js` asks `GET /health` what fsd can do (`trash`, `restore`). Every call goes through
`fetchResults`, `downloadUrl` and `probeDrives`:

|                   | fsd                                                                                    |
| ----------------- | -------------------------------------------------------------------------------------- |
| search            | `/search?q=` with the choices written into the query (`fsdQuery` in `server/query.js`) |
| a folder          | `/fs/read?path=` (whole; narrowed, sorted, paged here)                                 |
| a file            | `/fs/read?path=` (Range works)                                                         |
| a zip's directory | `/fs/zip?path=` (its files are then ranges of `/fs/read`)                              |
| places            | `/fs/drives`, else `/watch_paths` and `/`                                              |

Items keep the shape Everything gave (`type`, `name`, `path` = the folder, `size`, `date_modified` in
`fmtDate`'s units); fsd's are turned into it. Paths go through `utils/path.js`, which keeps `/` paths and
`C:\` paths each in their own form.

The filter button holds kind, size and date (`state.search.filter`, `.size`, `.date`), which combine and
search with nothing typed. They become query terms (`narrowSuffix`: `ext:`/`folder:`, `size:large`,
`dm:today`); a folder fsd lists whole is narrowed here the same way (`ofSizeAndDate`).

The page opens on a sign-in screen (`server/sign-in.js`) whenever fsd takes a sign-in (`/health`'s
`sign_in`: a token is set, or `api.os_login`), and shows nothing until fsd takes this browser: the token,
or a user name and password of fsd's computer, posted once to `POST /session`, which answers with an
HttpOnly, `SameSite=Strict` cookie standing for that sign-in on every request after, the browser's own
(pictures, downloads, ranges) too. A change is taken on the cookie only with the `X-Fsd-Session` header
(`fsdHeaders` sends it), which another site's page can't send. Nothing typed there is kept by the page;
Settings › Sign out ends the session (`DELETE /session`), and a 401 later asks again. fsd keeps
people out by default (`api.auth_mode = "all"`); with "writes" it answers reads without a sign-in, and the
page opens straight away.

`files/ops.js` changes files through fsd's `/fs/*` routes with the token from Settings (`Authorization:
Bearer`): new folder, rename (a move), copy and move (`?stream=true`, read as server-sent events for the
progress strip, in bytes when fsd sends them; the folder is chosen in a picker that browses `/fs/read`), Trash (`/fs/delete?trash=true`; what can't go
there may be deleted for good once asked), delete, upload (`PUT /fs/write` through XMLHttpRequest for its byte progress, or drop files on the list).
Delete is the Trash, Shift+Delete for good. After a move to the Trash an undo bar shows for 10 s (and
Ctrl/Cmd+Z works): `POST /fs/restore?path=` for each item.
fsd's move, copy and write refuse a destination that's taken (409) unless sent `replace=true`, which the
page never sends. Each first asks `HEAD /fs/read` there (`taken`) and asks once before replacing what's
there (`askReplace`): what's replaced goes to the
Trash just before its replacement arrives,
and a folder can't be replaced by what's in it. Something that appears there after the look is
refused by fsd, and `progress.js` says so (`arrived`). A rename only of case steps through a passing name. Questions and names are asked in the
page (`ui/dialog.js`), never with `window.prompt` or `confirm`.
Rename many (`files/rename-many.js`) names the items with Ferry's own rule (`renamePlan`, ferry-logic's
`rename::plan`), shown before anything is renamed, and renames them in an order where none takes a name
another still has (`renameAll`). A folder shown follows fsd's changes (`server/live.js`, `/events`'s
`applied` notices, read with fetch for the token) and is listed again in place (`refreshShown`). Settings shows `/stats`
and `/watch_paths`, and Update index posts `/reindex`.

## JS module map

| File                         | Responsibility                                                                                                                                                                                                                                                                                                                                                                                                      |
| ---------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `state.js`                   | Single global `state` object. No side effects — import freely.                                                                                                                                                                                                                                                                                                                                                      |
| `panes.js`                   | The one or two panes: which is active, opening and closing the right one, the handle between them, `goToEntry()` for the browser's Back and Forward                                                                                                                                                                                                                                                                 |
| `trail.js`                   | Pure: `placeOf(pane)` and `readPlace(place)` (a pane's folder, search and view as the URL's query string), `Trail` (one pane's own Back and Forward)                                                                                                                                                                                                                                                                |
| `utils.js`                   | Formatting, `escHtml`/`highlight`, `persist`/`load`, file-type detection (`is`, `getIcon`), toast/context-menu helpers, `initSwipe`, `debug`                                                                                                                                                                                                                                                                        |
| **Server layer** (`server/`) |                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `server/server.js`           | What fsd can do (`detectServer`), `base()`, fsd's token (`fsdHeaders`) and errors (`fsdJson`)                                                                                                                                                                                                                                                                                                                       |
| `server/sign-in.js`          | `signIn()`: the sign-in screen, before anything else; `signOut()`                                                                                                                                                                                                                                                                                                                                                   |
| `server/live.js`             | `followChanges()`: shows a folder again when fsd's `/events` say it changed                                                                                                                                                                                                                                                                                                                                         |
| `terminal.js`                | A shell on fsd's computer (xterm.js) in a panel under the files: asks `POST /terminal` for a ticket, then opens the WebSocket `/terminal/ws` with it, as a browser can put no header on one. fsd refuses unless its config has `terminal = true`; the panel then says so                                                                                                                                            |
| `server/fetch.js`            | `fetchResults()` (search and folders), `downloadUrl(item)`, places (`probeDrives`, `ensureDrivesProbed`), `serverChanged()`                                                                                                                                                                                                                                                                                         |
| `server/range.js`            | `fetchTail()` (a file's end and size, one request), `fetchRange()`, `fetchRanges()` (several in one request, fsd's `multipart/byteranges` answer read by `byteranges()`): parts of files from fsd for zips, Word documents, EPUB books and tars; anything but a 206 is an error. A file's later parts are asked `If-Match` its end's `ETag`, so one that changed while read fails (412) rather than mixing versions |
| `server/query.js`            | Pure: `fsdQuery()`, `narrowSuffix()`, `sortedItems()`, `ofKind()`, `ofSizeAndDate()`, `dateRange()`                                                                                                                                                                                                                                                                                                                 |
| **Files layer** (`files/`)   |                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `files/selection.js`         | `selection`, `toggleSelection()`, `isSelected()`, `clearSelection()`, the selection bar                                                                                                                                                                                                                                                                                                                             |
| `files/download.js`          | `startDownload()`: saving what's selected to a folder on this computer                                                                                                                                                                                                                                                                                                                                              |
| `files/ops.js`               | fsd's changes: `newFolder`, `rename`, `transfer` (copy/move), `trash` with undo, `remove`, `upload`                                                                                                                                                                                                                                                                                                                 |
| `files/progress.js`          | `fromTo()` (copy/move read as server-sent events), the progress strip                                                                                                                                                                                                                                                                                                                                               |
| `files/picker.js`            | `pickFolder()`: the folder picker for copy and move                                                                                                                                                                                                                                                                                                                                                                 |
| `files/actions.js`           | Where they're offered: context menu, address bar, selection bar, dropped files, Ctrl/Cmd+Z                                                                                                                                                                                                                                                                                                                          |
| `files/keys.js`              | Ferry's file keys where a browser allows them: F2, F7, copy/cut/paste, select all, Ctrl/Cmd+. (hidden), up, Ctrl/Cmd+L, F5/F6, Delete and Cmd+Backspace, the column view's arrows, typing a name                                                                                                                                                                                                                    |
| `files/rename-many.js`       | Rename many: find and replace, a name with `{n}` and `{date}`, case, shown before renaming                                                                                                                                                                                                                                                                                                                          |
| `search.js`                  | `doSearch(offset, {quiet})`, `refreshShown(changed)`, `parseUrlParams()`, `updateUrl()`, `noteHistory(push)`                                                                                                                                                                                                                                                                                                        |
| `wasm/logic.js`              | ferry-logic in the page: `complete`, `fsdWords`, `nameOrder`, `docxHtml`, `openEpub`, `openFile` (a file read in ranges: the module answers `{need: [{start, len}]}` and the ranges are fetched in one request), `zipEntries`, `zipEntry`, `zipUnpack` (an entry's bytes the page fetched itself), `zipWrite`, `tarScan`                                                                                            |
| `ui/dialog.js`               | The page's questions: `askText` (a name, checked as typed), `askYes` (Cancel focused when it destroys something); `dialogOpen` keeps the list's keys off                                                                                                                                                                                                                                                            |
| `ui/ui-complete.js`          | The search box's suggestions from `complete`: Tab or a click takes one, ↑ ↓ pick, Enter takes the one picked                                                                                                                                                                                                                                                                                                        |
| `sidebar.js`                 | Recents, bookmarks (incl. pinned folders) — `initSidebar()`, `addRecentSearch()`, `addBookmark()`                                                                                                                                                                                                                                                                                                                   |
| `text-viewer.js`             | Code/text pane via CodeMirror, PDF via pdf.js                                                                                                                                                                                                                                                                                                                                                                       |
| `zip.js`                     | `openZip(url)`, `extractEntry(url, entry)` — a zip on fsd is listed by fsd (`/fs/zip`: each entry's offset, sizes and checksum), and an entry is one range of `/fs/read` asked `If-Match` the listing's `ETag`, unpacked by `zipUnpack`; any other URL (a zip unpacked from a zip, as a blob) is read by ferry-logic's reader (`wasm/logic.js`). The last few listings are kept                                     |
| `zip-viewer.js`              | `openZipInMain(item, onSelect, colIdx)`, `destroyZipViewer()` — ZIP browsing in overlay or column mode                                                                                                                                                                                                                                                                                                              |
| **UI layer**                 |                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `ui.js`                      | Thin orchestrator: imports sub-modules, document-level click handler (closes dropdowns/ctx menu), re-exports public API                                                                                                                                                                                                                                                                                             |
| `ui-view.js`                 | Theme toggle, column chooser, sort menu, view buttons (`updateSortMenu`, `setViewButtons`)                                                                                                                                                                                                                                                                                                                          |
| `ui-filter.js`               | File-type filter dropdown, regex/case/word modifier buttons (`initFilterUI`, `setFilter`)                                                                                                                                                                                                                                                                                                                           |
| `ui-input.js`                | Search box, URL param parsing, `readUrlParams()`, `openFolderInApp()`                                                                                                                                                                                                                                                                                                                                               |
| `ui-main.js`                 | Main content area: keyboard nav, context menu, click delegation for list/thumb/stack/sort                                                                                                                                                                                                                                                                                                                           |
| `ui-overlays.js`             | Context menu actions, keyboard shortcuts overlay, global hotkeys                                                                                                                                                                                                                                                                                                                                                    |
| `ui/ui-secrets.js`           | The eye button of each password and token field (`.secret` in the page): shows it, and `hideSecrets()`                                                                                                                                                                                                                                                                                                              |
| `ui-settings.js`             | Settings: server address and kind, fsd token, index status, hidden files                                                                                                                                                                                                                                                                                                                                            |
| **View layer**               |                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `view/finder.js`             | Finder column view: `renderFinderView()`, `openFinderFolder()`, `navigateFinderToPath()`, `openArchiveCol()`, `renderAddress()`                                                                                                                                                                                                                                                                                     |
| `view/list.js`               | `renderList(results, query)` — sortable table view                                                                                                                                                                                                                                                                                                                                                                  |
| `view/thumbs.js`             | `renderThumbs(results, query)`, `buildThumbCard(item, query)` — thumbnail grid                                                                                                                                                                                                                                                                                                                                      |
| `view/stack.js`              | `renderStacks(results, query)` — grouped stack view                                                                                                                                                                                                                                                                                                                                                                 |
| `view/pagination.js`         | `renderPagination(total, offset)` — writes into `#pagination-slot`                                                                                                                                                                                                                                                                                                                                                  |
| `view/index.js`              | Re-exports all four view render functions                                                                                                                                                                                                                                                                                                                                                                           |
| **Preview layer**            |                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `preview/preview.js`         | `updatePreview(item)`, `clearPreview()`, `navigateImage(delta)`, `initPreviewResizing()`                                                                                                                                                                                                                                                                                                                            |
| `preview/preview-xlsx.js`    | The spreadsheet preview, read only: ferry-logic reads the sheets (`xlsxSheets`), `showWorkbook` draws them                                                                                                                                                                                                                                                                                                          |
| `index.js`                   | Entry point: boot sequence, URL param init, popstate handler, address bar                                                                                                                                                                                                                                                                                                                                           |

## Action flow

### Boot (`index.js`)

1. `signIn()`, then `initPanes(history.state)`: after a reload each pane goes where the history entry says. Otherwise the left one follows the URL (`readUrlParams()`), and the right one, if it was open, goes where it was last (`placeB` in localStorage).
2. `followChanges()`.

### Two panes (`panes.js`)

- Each pane has its own folder, search, order, view, selection, preview, terminal and Back and Forward (`pane.trail`). The header's search box and filters, the keys, the sidebar and the URL act on the active one, the only one with the accent's edge (`.active-pane`): the one last clicked or that the keyboard is in.
- The right pane opens where it was last, or the first time where the left one is. Its ✕ or the header's split button closes it, which ends its preview and its shell. 768px wide or less, only the left one shows.
- A history entry holds both panes' places, so the browser's Back undoes the last step in whichever pane made it. A pane's own Back button goes through its trail while there are two, and through the browser's history when it's alone.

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
4. `fetchResults(effectiveQuery, offset)` → fsd's `/search` or `/fs/read`.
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
5. `updateUrl()` adds a step to the pane's trail and to the browser's history.

### Clicking a ZIP file (`view/finder.js` → `zip-viewer.js`)

1. The finder click handler calls `openZipInMain(item, updatePreview, colIdx)`.
2. `_loadZip` pushes a loading col into `state.finder.cols` via `openArchiveCol(..., loading=true)`.
3. Lists the zip (`archive/zip.js`: fsd's `/fs/zip`) → builds node tree in a Worker.
4. On completion, updates the finder col with items and `onFolderOpen`/`onFileOpen` callbacks.
5. Clicking a file entry calls `_previewEntry` → its range of the zip from `/fs/read`, unpacked by `zipUnpack` → blob URL → `updatePreview`.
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

| File           | What to edit when you need to change…                                                                          |
| -------------- | -------------------------------------------------------------------------------------------------------------- |
| `vars.css`     | Color tokens (Ferry's palette: `--frame` around the paper `--bg`), fonts, border-radius                        |
| `frame.css`    | Ferry's layout, imported last: activity bar, sidebar beside it, the inset pane with its toolbar and status bar |
| `header.css`   | Header layout, search bar, type-filter pill                                                                    |
| `settings.css` | Settings dialog, theme toggle                                                                                  |
| `toolbar.css`  | Bottom toolbar, sort menu, view buttons, column chooser                                                        |
| `address.css`  | Address bar, breadcrumb, path input                                                                            |
| `list.css`     | List table columns, column-visibility body classes                                                             |
| `thumbs.css`   | Thumbnail grid, file-type icon badges                                                                          |
| `stack.css`    | Grouped stack sections                                                                                         |
| `finder.css`   | Finder columns, split handle, content pane                                                                     |
| `viewer.css`   | TV overlay, nav buttons, zoom indicator, PDF, CodeMirror                                                       |
| `misc.css`     | Spinner, state boxes, pagination, ctx menu, toast                                                              |

## localStorage keys (prefix `evth_`)

| Key              | Default                  | Notes                                                       |
| ---------------- | ------------------------ | ----------------------------------------------------------- |
| `serverUrl`      | the page's own origin    | fsd's address (`http://localhost:7700` from a file or Vite) |
| `theme`          | `"auto"`                 | `"auto"` \| `"light"` \| `"dark"`                           |
| `sort`           | `"name"`                 | Column key passed to API                                    |
| `asc`            | `true`                   |                                                             |
| `filter`         | `"all"`                  | File-type filter                                            |
| `view`           | `"list"`                 | `"list"` \| `"thumb"` \| `"stack"` \| `"col"`               |
| `listCols`       | `{path,size,date: true}` | Column visibility in list view                              |
| `stackCollapsed` | `{}`                     | Which stack groups are collapsed                            |

## Adding a viewable file type

1. **images/video/audio** — add the extension to `EXT_TYPES.<type>` in `utils.js`.
2. **code/text** — add the extension to `TEXT_EXTS` (and optionally a `LANG_ENTRIES` entry) in `text-viewer.js`.
3. **new media category** — add a branch in `_render()` / `_bodyHtml()` in `preview/preview.js`; add an entry to `EXT_TYPES` in `utils.js`.
