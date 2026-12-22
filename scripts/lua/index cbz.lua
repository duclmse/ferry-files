-- Indexes the ZIPs and CBZs in folders into an SQLite database, to search them with SQL.
--
-- It looks in the folders picked and every folder inside them, or in the pane's folder when
-- nothing is picked; ZIPs and CBZs picked are indexed too. It asks for the database
-- ("archives.sqlite" in the first folder unless another is typed) and makes it when it isn't
-- there; the Databases view opens it.
--
-- For each archive it keeps its size, date, how many files and pictures are in it, how big they
-- are unpacked, and what a ComicInfo.xml or info.yaml in it says (lib/comics.lua): title, author,
-- series and number. Each file in it is a row of `entries`, the first 5,000 of an archive
-- (`partial` is 1 when there are more). One that can't be read keeps why in `error`.
--
--   archives(id, path, folder, name, size, mtime, files, pictures, unpacked, partial,
--            title, author, series, number, info_from, error)
--   entries(archive_id, name, size, dir)
--
--   SELECT a.name, e.name FROM entries e JOIN archives a ON a.id = e.archive_id
--   WHERE e.name LIKE '%.txt';
--
-- Run again, it reads only the archives that are new or changed (another size or date), and takes
-- out those gone from the folders it looked in. Trying it (the eye button) lists what it would
-- add, update and take out, and changes nothing.

local comics = require("comics")

local PICTURES = {
  jpg = true, jpeg = true, png = true, gif = true, webp = true, bmp = true, avif = true,
  heic = true, heif = true, jxl = true, tif = true, tiff = true,
}
-- Archives written to the database at a time, each batch in one transaction.
local BATCH = 50
-- Entries in one INSERT.
local ROWS = 500

local function ext(name)
  local x = name:match("%.([^./]+)$")
  return x and x:lower()
end

local function is_archive(name)
  local x = ext(name)
  return x == "zip" or x == "cbz"
end

-- What to index: folders to look in, and archives picked.
local folders, picked = {}, {}
if #ferry.items == 0 then
  folders[1] = ferry.dir
else
  for _, p in ipairs(ferry.items) do
    local e = ferry.stat(p)
    if e and e.dir then
      folders[#folders + 1] = p
    elseif e and is_archive(e.name) then
      picked[#picked + 1] = e
    end
  end
end
if #folders == 0 and #picked == 0 then
  print("Pick folders, ZIPs or CBZs to index.")
  return
end

local here = folders[1] or ferry.dirname(picked[1].path)
local default = ferry.join(here, "archives.sqlite")
local typed = ferry.ask("Index into the SQLite database (made when it isn't there):", default)
if not typed or typed:match("^%s*$") then
  print("Nothing indexed.")
  return
end
local db_path = typed
if typed ~= default then
  -- Typed as the system writes paths: "~/a.sqlite", "C:\a.sqlite", or a name for `here`.
  db_path = ferry.expand(typed)
  if db_path:sub(1, 1) ~= "/" then db_path = ferry.join(here, db_path) end
end

-- Every archive to index, each once, and the folders whose every archive was found: only from
-- those are archives gone taken out.
local archives, seen, whole = {}, {}, {}
local function add(e)
  if not e.dir and is_archive(e.name) and not seen[e.path] then
    seen[e.path] = true
    archives[#archives + 1] = e
  end
end
for _, f in ipairs(folders) do
  local found, all = ferry.find(f, nil, { ext = { "zip", "cbz" }, max = 100000 })
  for _, e in ipairs(found) do add(e) end
  if all then
    whole[#whole + 1] = f
  else
    print(f .. ": not every archive was found (too many, or a folder couldn't be read); none is taken out there.")
  end
end
for _, e in ipairs(picked) do add(e) end

-- The database, made when it isn't there. A trial makes nothing, and with no database there
-- every archive would be added.
local db
if ferry.exists(db_path) then
  db = ferry.db(db_path, { write = true })
elseif ferry.trial then
  print("Would make " .. db_path)
else
  ferry.write(db_path, "")
  db = ferry.db(db_path, { write = true })
end

local SCHEMA = {
  [[CREATE TABLE IF NOT EXISTS archives (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    folder TEXT NOT NULL,
    name TEXT NOT NULL,
    size INTEGER NOT NULL,
    mtime INTEGER NOT NULL,
    files INTEGER,
    pictures INTEGER,
    unpacked INTEGER,
    partial INTEGER NOT NULL DEFAULT 0,
    title TEXT,
    author TEXT,
    series TEXT,
    number TEXT,
    info_from TEXT,
    error TEXT
  )]],
  [[CREATE TABLE IF NOT EXISTS entries (
    archive_id INTEGER NOT NULL REFERENCES archives(id),
    name TEXT NOT NULL,
    size INTEGER NOT NULL,
    dir INTEGER NOT NULL
  )]],
  "CREATE INDEX IF NOT EXISTS entries_archive ON entries(archive_id)",
  "CREATE INDEX IF NOT EXISTS entries_name ON entries(name)",
  "CREATE INDEX IF NOT EXISTS archives_folder ON archives(folder)",
}

-- What's indexed already, by path: {id, size, mtime}.
local known = {}
local has_table = false
if db then
  for _, t in ipairs(db:tables()) do
    if t.name == "archives" then has_table = true end
  end
  if not ferry.trial then
    for _, s in ipairs(SCHEMA) do db:exec(s) end
    has_table = true
  end
  if has_table then
    for _, r in ipairs(db:query("SELECT id, path, size, mtime FROM archives")) do
      known[r.path] = r
    end
  end
end

local q = function(v) return db and db:quote(v) or "" end

-- The archive `e` read: its row's values, and its entries.
local function read(e)
  local row = { files = 0, pictures = 0, unpacked = 0, partial = 0 }
  local ok, items, total = pcall(ferry.zip, e.path)
  if not ok then
    row.error = tostring(items):gsub("^[^:]*:%d+: ", "")
    return row, {}
  end
  for _, it in ipairs(items) do
    if not it.dir then
      row.files = row.files + 1
      row.unpacked = row.unpacked + it.size
      if PICTURES[ext(it.name) or ""] then row.pictures = row.pictures + 1 end
    end
  end
  if total > #items then row.partial = 1 end
  local done, got = pcall(comics.info, e.path, items)
  if done and got then
    row.title, row.author, row.series, row.number = got.title, got.author, got.series, got.number
    row.info_from = got.from
  end
  return row, items
end

local COLUMNS = { "files", "pictures", "unpacked", "partial", "title", "author", "series", "number",
  "info_from", "error" }

local function store(e, row, items, old)
  local id
  if old then
    local sets = {
      "folder = " .. q(ferry.dirname(e.path)), "name = " .. q(e.name),
      "size = " .. q(e.size), "mtime = " .. q(e.mtime),
    }
    for _, c in ipairs(COLUMNS) do sets[#sets + 1] = c .. " = " .. q(row[c]) end
    db:exec("UPDATE archives SET " .. table.concat(sets, ", ") .. " WHERE id = " .. old.id)
    db:exec("DELETE FROM entries WHERE archive_id = " .. old.id)
    id = old.id
  else
    local names = { "path", "folder", "name", "size", "mtime" }
    local values = { q(e.path), q(ferry.dirname(e.path)), q(e.name), q(e.size), q(e.mtime) }
    for _, c in ipairs(COLUMNS) do
      names[#names + 1] = c
      values[#values + 1] = q(row[c])
    end
    db:exec("INSERT INTO archives (" .. table.concat(names, ", ") .. ") VALUES (" ..
      table.concat(values, ", ") .. ")")
    id = db:query("SELECT id FROM archives WHERE path = " .. q(e.path))[1].id
  end
  for at = 1, #items, ROWS do
    local rows = {}
    for i = at, math.min(at + ROWS - 1, #items) do
      local it = items[i]
      rows[#rows + 1] = "(" .. id .. ", " .. q(it.name) .. ", " .. q(it.size) .. ", " ..
        (it.dir and 1 or 0) .. ")"
    end
    db:exec("INSERT INTO entries (archive_id, name, size, dir) VALUES " .. table.concat(rows, ", "))
  end
end

local added, updated, same, failed, in_batch = 0, 0, 0, 0, 0
local would = ferry.trial and "Would " or ""
for _, e in ipairs(archives) do
  local old = known[e.path]
  if old and old.size == e.size and old.mtime == e.mtime then
    same = same + 1
  else
    if ferry.trial then
      print(would .. (old and "update " or "add ") .. e.path)
    else
      local row, items = read(e)
      if in_batch == 0 then db:exec("BEGIN") end
      store(e, row, items, old)
      in_batch = in_batch + 1
      if in_batch >= BATCH then
        db:exec("COMMIT")
        in_batch = 0
      end
      if row.error then
        failed = failed + 1
        print(e.path .. ": couldn't be read, " .. row.error)
      end
    end
    if old then updated = updated + 1 else added = added + 1 end
  end
end

-- Archives indexed before, in a folder looked through, and not found there now.
local gone = {}
for path, r in pairs(known) do
  if not seen[path] then
    for _, f in ipairs(whole) do
      local prefix = f:sub(-1) == "/" and f or (f .. "/")
      if path:sub(1, #prefix) == prefix then
        gone[#gone + 1] = r
        break
      end
    end
  end
end
table.sort(gone, function(a, b) return a.path < b.path end)
for _, r in ipairs(gone) do
  if ferry.trial then
    print("Would take out " .. r.path)
  else
    if in_batch == 0 then db:exec("BEGIN") end
    db:exec("DELETE FROM entries WHERE archive_id = " .. r.id)
    db:exec("DELETE FROM archives WHERE id = " .. r.id)
    in_batch = in_batch + 1
    if in_batch >= BATCH then
      db:exec("COMMIT")
      in_batch = 0
    end
  end
end
if in_batch > 0 then db:exec("COMMIT") end
if db then db:close() end

local function n(k, one, many) return string.format("%d %s", k, k == 1 and one or many) end
print(string.format("%s %s: %d added, %d updated, %d taken out, %d unchanged%s.",
  ferry.trial and "Would index" or "Indexed", n(#archives, "archive", "archives") .. " into " .. db_path,
  added, updated, #gone, same, failed > 0 and string.format(", %d couldn't be read", failed) or ""))
