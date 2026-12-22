-- Makes the pictures in each ZIP, CBZ, RAR, CBR or 7z that lands in Downloads at most 2560 pixels
-- on their longer side, and keeps the archive as a ZIP (a CBZ for a comic).
--
-- A rule: turn it on in Settings > Scripts, after a trial (the eye button). Each new archive is
-- read a file at a time into "name (smaller).zip" beside it, its JPEG, PNG, GIF, WebP and BMP
-- pictures bigger than SIDE made smaller (lib/pictures.lua does that: copy the lib folder too).
-- Then the original is deleted, backed up first as with any delete, and the new ZIP takes its
-- name (a RAR's ZIP takes the RAR's name with .zip). An archive with nothing to shrink is left
-- as it is, and nothing is made. Set KEEP_ORIGINALS to keep both.
--
-- What this makes doesn't start it again: a rule's own changes aren't new to `added`.

--@on added "~/Downloads" "*.zip"
--@on added "~/Downloads" "*.cbz"
--@on added "~/Downloads" "*.rar"
--@on added "~/Downloads" "*.cbr"
--@on added "~/Downloads" "*.7z"
--@on added "~/Downloads" "*.cb7"

local pictures = require("pictures")

local SIDE = 2560
local KEEP_ORIGINALS = false
local PIECE = 64 * 1024 * 1024

local size = { side = SIDE, by = "longer" }

-- The ZIP an archive becomes: its stem and ".zip", or ".cbz" for a comic. nil for what this
-- leaves alone (the later parts of a split RAR, which are read with the first).
local function zip_ext(name)
  local stem, ext = name:match("^(.+)(%.[^.]+)$")
  if not stem then return nil end
  ext = ext:lower()
  if ext == ".rar" then
    local part = stem:lower():match("%.part(%d+)$")
    if part then
      if tonumber(part) ~= 1 then return nil end
      stem = stem:sub(1, -#part - 6)
    end
  end
  if name:lower():match("%(smaller%)%.%w+$") then return nil end
  local comic = ext == ".cbz" or ext == ".cbr" or ext == ".cb7"
  return stem, comic and ".cbz" or ".zip"
end

-- File `name` of the archive at `path`, `bytes` long, read in pieces when it's big.
local function unpack(path, name, bytes)
  if bytes <= PIECE then return (ferry.unzip(path, name)) end
  local parts, at = {}, 0
  while at < bytes do
    local data = ferry.unzip(path, name, at, PIECE)
    if #data == 0 then break end
    parts[#parts + 1] = data
    at = at + #data
  end
  return table.concat(parts)
end

-- The first picture of the archive at `path` bigger than SIDE: its place in `entries` and its
-- smaller self (name, data). Nothing for an archive whose pictures fit already, so no ZIP is made.
local function first_too_big(path, entries, taken)
  for k, i in ipairs(entries) do
    if not i.dir and pictures.is_picture(i.name) then
      local name, data, made = pictures.shrink(i.name, unpack(path, i.name, i.size), size, taken)
      if made then return k, name, data end
    end
  end
end

-- Fills `zip` from the archive at `path`; gives how many files went in and how many pictures
-- were made smaller. The pictures before `first` fit already, and `first` is made already.
local function shrink_into(path, entries, zip, taken, first, first_name, first_data)
  local n, smaller = 0, 0
  for k, i in ipairs(entries) do
    if not i.dir then
      local name, data, made, why
      if k < first then
        name, data = i.name, unpack(path, i.name, i.size)
      elseif k == first then
        name, data, made = first_name, first_data, true
      else
        name, data, made, why = pictures.shrink(i.name, unpack(path, i.name, i.size), size, taken)
      end
      if made then
        smaller = smaller + 1
        taken(name, true)
      elseif why then
        print("  kept " .. i.name .. " as it is: " .. why)
      end
      zip:add(name, data)
      n = n + 1
    end
  end
  return n, smaller
end

local function one(path)
  local e = ferry.stat(path)
  if not e or e.dir then return end
  local stem, ext = zip_ext(e.name)
  if not stem then return end
  local folder = ferry.dirname(path)

  local entries, total = ferry.zip(path)
  if total > #entries then
    print("skipped " .. e.name .. ": it has " .. total .. " files and folders, and a script reads only the first " .. #entries)
    return
  end
  -- A picture whose format changes (a.webp to a.jpg) is renamed only when that name is free.
  local names = {}
  for _, i in ipairs(entries) do names[i.name:lower()] = true end
  local function taken(name, now)
    if now then names[name:lower()] = true end
    return names[name:lower()]
  end
  local first, first_name, first_data = first_too_big(path, entries, taken)
  if not first then
    print(e.name .. ": every picture fits in " .. SIDE .. " pixels already")
    return
  end

  local made = ferry.join(folder, stem .. " (smaller)" .. ext)
  if ferry.exists(made) then
    print("skipped " .. e.name .. ": " .. ferry.basename(made) .. " is already there")
    return
  end
  local zip = ferry.new_zip(made)
  local n, smaller = shrink_into(path, entries, zip, taken, first, first_name, first_data)
  zip:close()
  if ferry.trial then
    print("Would make " .. smaller .. " of " .. n .. " files in " .. e.name .. " smaller")
    return
  end

  local final = ferry.join(folder, stem .. ext)
  if KEEP_ORIGINALS then
    print(e.name .. ": " .. smaller .. " pictures made smaller, in " .. ferry.basename(made))
    return
  end
  -- The original goes only once the new ZIP is all there.
  local there, all = ferry.zip(made)
  local files = all - #there
  for _, i in ipairs(there) do
    if not i.dir then files = files + 1 end
  end
  if files ~= n then
    print("kept " .. e.name .. ": " .. ferry.basename(made) .. " has " .. files .. " files, not " .. n)
    return
  end
  if e.name:lower():match("%.part%d+%.rar$") then
    print(e.name .. ": made " .. ferry.basename(made) .. "; delete the RAR's parts by hand")
    return
  end
  ferry.remove(path)
  if ferry.exists(final) then
    print(e.name .. ": " .. smaller .. " pictures made smaller, in " .. ferry.basename(made)
      .. " (" .. ferry.basename(final) .. " is already there)")
  else
    ferry.rename(made, ferry.basename(final))
    print(e.name .. ": " .. smaller .. " pictures made smaller, now " .. ferry.basename(final))
  end
end

local paths = ferry.event and ferry.event.paths or ferry.items
for _, path in ipairs(paths) do
  local ok, err = pcall(one, path)
  if not ok then print("couldn't shrink " .. ferry.basename(path) .. ": " .. err) end
end
