-- What a comic book's own files say about it, shared by the scripts that read them:
-- `require("comics")`.
--
--   local comics = require("comics")
--   local got, why = comics.info("/a/b.cbz")  -- {title, author, series, number, from}, or nil and why
--   local name = comics.clean(got.title)       -- as a file name
--
-- It reads the ComicInfo.xml (as comic readers and taggers write it) and the info.yaml packed in a
-- CBZ (or any ZIP), wherever they are in it (the one nearest the top), their names and fields
-- matched whatever their case.
--
-- ComicInfo.xml: the title is the Series, with " #" and its Number when there's one and " - " and
-- its Title when that says something else; with no Series, the Title alone. The author is the
-- Writer, or with none the Penciller.
--
-- info.yaml: the title is "title" (or "name", "series"); the author "author" (or "authors",
-- "artist", "writer"), several joined with ", ".
--
-- When a CBZ has both, ComicInfo.xml comes first and info.yaml gives what it lacks.

local M = {}

local AUTHOR_KEYS = { "author", "authors", "artist", "artists", "writer", "writers" }
local TITLE_KEYS = { "title", "name", "series" }

-- The value of the first of `keys` in table `t`, whatever the case of its keys.
local function field(t, keys)
  if type(t) ~= "table" then return nil end
  local lower = {}
  for k, v in pairs(t) do
    if type(k) == "string" then lower[k:lower()] = v end
  end
  for _, k in ipairs(keys) do
    local v = lower[k]
    if v ~= nil and v ~= ferry.null then return v end
  end
  return nil
end

-- A value as text: a list's items joined with ", ", a map's names (as some tools write
-- authors: {name: …}) the same way.
local function text(v)
  if v == nil or v == ferry.null then return nil end
  if type(v) == "table" then
    local parts = {}
    for _, x in ipairs(v) do
      local s = text(type(x) == "table" and field(x, { "name" }) or x)
      if s and s ~= "" then parts[#parts + 1] = s end
    end
    if #parts == 0 then
      local s = field(v, { "name" })
      return s and text(s) or nil
    end
    return table.concat(parts, ", ")
  end
  local s = tostring(v):gsub("%s+", " "):match("^%s*(.-)%s*$")
  return s ~= "" and s or nil
end

-- `s` as a file name: no / \ : * ? " < > |, no spaces or dots at the ends.
function M.clean(s)
  s = s:gsub(":", " -"):gsub('[/\\%*%?"<>|%c]', "_"):gsub("%s+", " ")
  return (s:match("^%s*(.-)[%s%.]*$"))
end

-- The entry of `items` called `want` (lower case), the one nearest the top; or nil.
local function nearest(items, want)
  local name, depth
  for _, e in ipairs(items) do
    local base = e.name:match("([^/]+)$")
    if not e.dir and base and base:lower() == want then
      local d = select(2, e.name:gsub("/", ""))
      if not name or d < depth then name, depth = e.name, d end
    end
  end
  return name
end

-- {title, author} from an info.yaml's text; or nil and why not.
local function from_yaml(data)
  local ok, doc = pcall(ferry.yaml, data)
  if not ok then return nil, tostring(doc) end
  return { title = text(field(doc, TITLE_KEYS)), author = text(field(doc, AUTHOR_KEYS)) }
end

-- {title, author, series, number} from a ComicInfo.xml's text; or nil and why not.
local function from_xml(data)
  local ok, root = pcall(ferry.xml, data)
  if not ok then return nil, tostring(root) end
  -- Its fields are the root's child elements, each holding text: <Writer>Kim</Writer>.
  local f = {}
  for _, el in ipairs(root) do
    if type(el) == "table" then
      local parts = {}
      for _, s in ipairs(el) do
        if type(s) == "string" then parts[#parts + 1] = s end
      end
      f[el.tag:lower()] = text(table.concat(parts))
    end
  end
  local title
  if f.series then
    title = f.series
    if f.number then title = title .. " #" .. f.number end
    if f.title and f.title:lower() ~= f.series:lower() then title = title .. " - " .. f.title end
  else
    title = f.title
  end
  -- Writers are written "A, B"; spaces around the commas made even.
  local author = f.writer or f.penciller
  if author then author = author:gsub("%s*,%s*", ", ") end
  return { title = title, author = author, series = f.series, number = f.number }
end

-- {title, author, series, number, from} from the CBZ at `path`, `from` naming the files read
-- ("ComicInfo.xml", "info.yaml" or both, joined with " and "); or nil and why not. `items` is
-- what `ferry.zip(path)` gave, when the caller has it already.
function M.info(path, items)
  items = items or ferry.zip(path)
  local found = {}
  for _, src in ipairs({ { "comicinfo.xml", "ComicInfo.xml", from_xml }, { "info.yaml", "info.yaml", from_yaml } }) do
    local name = nearest(items, src[1])
    if name then found[#found + 1] = { name = name, shown = src[2], read = src[3] } end
  end
  if #found == 0 then return nil, "no ComicInfo.xml or info.yaml in it" end
  local got, why, shown, from = {}, nil, {}, {}
  for _, f in ipairs(found) do
    shown[#shown + 1] = f.shown
    local t, err = f.read((ferry.unzip(path, f.name)))
    if t then
      for _, k in ipairs({ "title", "author", "series", "number" }) do
        if got[k] == nil then got[k] = t[k] end
      end
      from[#from + 1] = f.shown
    else
      why = why or err
    end
  end
  if not got.title then return nil, why or ("no title in its " .. table.concat(shown, " or ")) end
  got.from = table.concat(from, " and ")
  return got
end

return M
