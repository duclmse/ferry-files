-- Renames each CBZ to "[author] title.cbz", from the ComicInfo.xml or info.yaml packed in it.
--
-- It works on the CBZs picked, or every CBZ in the pane's folder when none are. Either file can be
-- anywhere in the CBZ (the one nearest the top is read), and their names and fields are matched
-- whatever their case.
--
-- ComicInfo.xml (as comic readers and taggers write it): the title is the Series, with " #" and
-- its Number when there's one and " - " and its Title when that says something else; with no
-- Series, the Title alone. The author is the Writer, or with none the Penciller.
--
-- info.yaml: the title is "title" (or "name", "series"); the author "author" (or "authors",
-- "artist", "writer"), several joined with ", ".
--
-- When a CBZ has both, ComicInfo.xml comes first and info.yaml gives what it lacks. With no author
-- the name is just the title. Characters a file name can't hold become "_", and ":" becomes " -".
--
-- A CBZ with neither file, or no title in them, stays as it is, and so does one whose new name is
-- already taken. Each is listed. Trying it (the eye button at the end of its row in
-- Run script ▸) lists the new names, and renames nothing.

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
local function clean(s)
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

-- {title, author} from a ComicInfo.xml's text; or nil and why not.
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
  return { title = title, author = author }
end

-- {title, author} from the CBZ at `path`; or nil and why not.
local function info(path)
  local items = ferry.zip(path)
  local found = {}
  for _, src in ipairs({ { "comicinfo.xml", "ComicInfo.xml", from_xml }, { "info.yaml", "info.yaml", from_yaml } }) do
    local name = nearest(items, src[1])
    if name then found[#found + 1] = { name = name, shown = src[2], read = src[3] } end
  end
  if #found == 0 then return nil, "no ComicInfo.xml or info.yaml in it" end
  local got, why, shown = {}, nil, {}
  for _, f in ipairs(found) do
    shown[#shown + 1] = f.shown
    local t, err = f.read((ferry.unzip(path, f.name)))
    if t then
      got.title = got.title or t.title
      got.author = got.author or t.author
    else
      why = why or err
    end
  end
  if not got.title then return nil, why or ("no title in its " .. table.concat(shown, " or ")) end
  return got
end

local cbzs = {}
if #ferry.items == 0 then
  for _, e in ipairs(ferry.list(ferry.dir)) do
    if not e.dir and e.name:lower():match("%.cbz$") then cbzs[#cbzs + 1] = e.path end
  end
else
  for _, path in ipairs(ferry.items) do
    if path:lower():match("%.cbz$") then cbzs[#cbzs + 1] = path end
  end
end

local renamed, kept = 0, 0
for _, path in ipairs(cbzs) do
  local name = ferry.basename(path)
  local ok, got, why = pcall(info, path)
  if not ok then got, why = nil, tostring(got) end
  if not got then
    print(name .. ": kept, " .. why)
    kept = kept + 1
  else
    local new = clean(got.author and ("[" .. got.author .. "] " .. got.title) or got.title) .. ".cbz"
    if new == name then
      -- Already named so.
    elseif ferry.exists(ferry.join(ferry.dirname(path), new)) then
      print(name .. ": kept, " .. new .. " is already there")
      kept = kept + 1
    else
      local done, err = pcall(ferry.rename, path, new)
      if done then
        print(name .. " → " .. new)
        renamed = renamed + 1
      else
        print(name .. ": kept, " .. tostring(err))
        kept = kept + 1
      end
    end
  end
end

print(string.format("%s %d of %d %s%s.", ferry.trial and "Would rename" or "Renamed", renamed, #cbzs,
  #cbzs == 1 and "CBZ" or "CBZs", kept > 0 and string.format(", %d kept as they are", kept) or ""))
