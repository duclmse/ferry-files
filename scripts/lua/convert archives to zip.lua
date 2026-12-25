-- Converts each archive picked (RAR, 7z, tar, tar.gz, tar.bz2, tar.zst, .gz, ISO) into a ZIP
-- beside it, and can make the pictures inside smaller on the way.
--
-- Pick one or more archives, then Run script ▸ convert archives to zip. A comic book stays one:
-- .cbr, .cb7 and .cbt become .cbz, the rest .zip. It asks how big pictures may be: type a size in
-- pixels (1600 fits each in 1600 × 1600; 1600 shorter, 1600 width or 1600 height measure that
-- side instead) to shrink the JPEG, PNG, GIF, WebP and BMP pictures that are bigger, or leave it
-- empty to copy everything as it is (lib/pictures.lua does the shrinking). When shrinking, ZIPs
-- and CBZs picked are done too, into "name (smaller).zip". A ZIP already there isn't replaced: it
-- asks for another name, and Cancel skips that archive. It asks once whether to delete the originals: each is
-- deleted only when its ZIP has every file in it, and is backed up first, as with any delete.
--
-- The whole archive isn't unpacked anywhere: one file at a time is read out of it and put in the
-- ZIP. A file inside over 64 MB is read in pieces, so it needs that much memory while it's added.

local pictures = require("pictures")

local PIECE = 64 * 1024 * 1024

-- The ZIP's name for archive `name`, or nil for a file this doesn't convert.
local function zip_name(name, shrink)
  local lower = name:lower()
  for _, ext in ipairs({
    ".tar.gz", ".tar.bz2", ".tar.zst", ".tgz", ".tbz2", ".tbz", ".tzst", ".tar", ".7z", ".rar", ".gz", ".iso",
  }) do
    if lower:sub(-#ext) == ext and #name > #ext then
      local stem = name:sub(1, -#ext - 1)
      -- The first part of a split RAR (x.part1.rar) names the whole; the others are read with it.
      local part = stem:lower():match("%.part(%d+)$")
      if ext == ".rar" and part then
        if tonumber(part) ~= 1 then return nil end
        stem = stem:sub(1, -#part - 6)
      end
      return stem .. ".zip"
    end
  end
  for _, ext in ipairs({ ".cbr", ".cb7", ".cbt" }) do
    if lower:sub(-#ext) == ext and #name > #ext then return name:sub(1, -#ext - 1) .. ".cbz" end
  end
  -- A ZIP is only worth making again to shrink its pictures.
  for _, ext in ipairs({ ".zip", ".cbz" }) do
    if shrink and lower:sub(-#ext) == ext and #name > #ext then
      return name:sub(1, -#ext - 1) .. " (smaller)" .. name:sub(-#ext)
    end
  end
  return nil
end

-- The size pictures are made, or false to keep them as they are.
local size = pictures.ask_size("the pictures inside", true)
if size == nil then
  print("Nothing was converted.")
  return
end

local archives = {}
for _, path in ipairs(ferry.items) do
  local e = ferry.stat(path)
  if e and not e.dir and zip_name(e.name, size) then archives[#archives + 1] = e end
end
if #archives == 0 then
  print("Pick the archives to convert first: nothing picked is a RAR, 7z, tar, .gz or ISO"
    .. (size and ", or a ZIP to make smaller." or "."))
  return
end

local what = #archives == 1 and archives[1].name or (#archives .. " archives")
local delete = ferry.confirm("Delete " .. what .. " once converted? They're backed up first. No keeps them.")

-- Where the ZIP for archive `e` goes: its ZIP name, or what the user types when that's taken.
local function zip_for(e)
  local name = zip_name(e.name, size)
  local to = ferry.join(ferry.dirname(e.path), name)
  while ferry.exists(to) do
    local ext = name:match("%.%w+$")
    name = ferry.ask(ferry.basename(to) .. " is already there. Name the ZIP for " .. e.name .. " (Cancel skips it):",
      name:sub(1, -#ext - 1) .. " (2)" .. ext)
    if not name or name == "" then return nil end
    if not name:lower():match("%.zip$") and not name:lower():match("%.cbz$") then name = name .. ".zip" end
    to = ferry.join(ferry.dirname(e.path), name)
  end
  return to
end

-- File `name` of the archive at `path`, `size` bytes, read in pieces when it's big.
local function unpack(path, name, size)
  if size <= PIECE then return (ferry.unzip(path, name)) end
  local parts, at = {}, 0
  while at < size do
    local data = ferry.unzip(path, name, at, PIECE)
    if #data == 0 then break end
    parts[#parts + 1] = data
    at = at + #data
  end
  return table.concat(parts)
end

-- Fills `zip` with the files of the archive at `path`; gives how many went in and how many
-- pictures were made smaller.
local function convert(path, entries, zip)
  -- A picture whose format changes (a.webp to a.jpg) is renamed only when that name is free.
  local taken = {}
  for _, i in ipairs(entries) do taken[i.name:lower()] = true end
  local n, smaller = 0, 0
  for _, i in ipairs(entries) do
    if not i.dir then
      local name, data = i.name, unpack(path, i.name, i.size)
      if size then
        local made, why
        name, data, made, why = pictures.shrink(name, data, size, function(n) return taken[n:lower()] end)
        if made then
          smaller = smaller + 1
          taken[name:lower()] = true
        elseif why then
          print("  kept " .. i.name .. " as it is: " .. why)
        end
      end
      zip:add(name, data)
      n = n + 1
    end
  end
  return n, smaller
end

-- How many files (not folders) are in the ZIP at `path`.
local function files_in(path)
  local items, total = ferry.zip(path)
  local n = 0
  for _, i in ipairs(items) do
    if not i.dir then n = n + 1 end
  end
  return n + (total - #items)
end

local function count(n, what)
  return n .. " " .. what .. (n == 1 and "" or "s")
end

local made, deleted, failed = 0, 0, 0
for _, e in ipairs(archives) do
  local ok, entries, total = pcall(ferry.zip, e.path)
  if not ok then
    print("couldn't read " .. e.name .. ": " .. entries)
    failed = failed + 1
  elseif total > #entries then
    print("skipped " .. e.name .. ": it has " .. total .. " files and folders, and a script reads only the first " .. #entries)
    failed = failed + 1
  else
    local to = zip_for(e)
    if not to then
      print("skipped " .. e.name)
      failed = failed + 1
    else
      local zip, n, smaller
      ok, n = pcall(function()
        zip = ferry.new_zip(to)
        local k
        k, smaller = convert(e.path, entries, zip)
        zip:close()
        return k
      end)
      if not ok then
        -- A ZIP not closed isn't made.
        print("couldn't convert " .. e.name .. ": " .. n)
        failed = failed + 1
      else
        made = made + 1
        local note = size and (", " .. count(smaller, "picture") .. " made smaller") or ""
        if not ferry.trial then
          print("converted " .. e.name .. " into " .. ferry.basename(to) .. " (" .. count(n, "file") .. note .. ")")
        end
        if delete and e.name:lower():match("%.part%d+%.rar$") then
          print("kept " .. e.name .. ": delete its other parts with it by hand")
        elseif delete then
          local there = ferry.trial and n or files_in(to)
          if there ~= n then
            print("kept " .. e.name .. ": the ZIP has " .. there .. " files, not " .. n)
          else
            local ok, err = pcall(ferry.remove, e.path)
            if ok then
              deleted = deleted + 1
              if not ferry.trial then print("deleted " .. e.name) end
            else
              print("couldn't delete " .. e.name .. ": " .. err)
            end
          end
        end
      end
    end
  end
end

if ferry.trial then
  print("Would convert " .. made .. " of " .. #archives .. (delete and ", then delete them." or "."))
else
  print("Converted " .. made .. " of " .. #archives .. ", deleted " .. deleted .. ", " .. failed .. " not converted.")
end
