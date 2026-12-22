-- Makes pictures smaller: those picked, those in the folders picked, or those in the pane's folder
-- when nothing is picked.
--
-- It asks how big they may be: a size in pixels for the longer side (1600 fits each in
-- 1600 × 1600), or with shorter, width or height after it for that side (1600 width). Only the
-- JPEG, PNG, GIF, WebP and BMP pictures bigger than that are changed, keeping their shape and
-- turned upright as the camera noted. A JPEG stays a JPEG and a PNG a PNG; the others become a
-- JPEG, or a PNG when they have see-through parts, and are named so (a.webp becomes a.jpg) unless
-- that name is taken, when they're left as they are.
--
-- When a folder has folders inside, it asks whether to do the pictures in those too. Then it asks
-- whether to replace the pictures: Yes writes each smaller one over its picture, which is backed
-- up first (one whose name changes is made beside it, and the original deleted, backed up too);
-- No puts the smaller ones in a "resized" folder beside them, never over a file there (those
-- that fit already aren't copied there). Trying it
-- (the eye button in Run script ▸) lists what it would do and changes nothing. The resizing
-- itself is lib/pictures.lua's.

local pictures = require("pictures")
local OUT = "resized"

local size = pictures.ask_size("the pictures", false)
if not size then return end

-- What to do: the pictures picked and the folders picked, or the pane's folder.
local files, folders = {}, {}
if #ferry.items == 0 then
  folders[1] = ferry.dir
else
  for _, path in ipairs(ferry.items) do
    local e = ferry.stat(path)
    if e and e.dir then
      folders[#folders + 1] = path
    elseif e and pictures.is_picture(e.name) then
      files[#files + 1] = path
    end
  end
end

local function has_folders(dir)
  for _, e in ipairs(ferry.list(dir)) do
    if e.dir and e.name ~= OUT then return true end
  end
  return false
end

local deep = false
for _, dir in ipairs(folders) do
  if has_folders(dir) then
    deep = ferry.confirm("Also make the pictures in the folders inside smaller? No does only those in "
      .. (#folders == 1 and ferry.basename(dir) or "the folders picked") .. ".")
    break
  end
end

-- The pictures in `dir`, and in its folders when `deep` (not the "resized" folders this makes).
local function collect(dir)
  for _, e in ipairs(ferry.list(dir)) do
    if e.dir then
      if deep and e.name ~= OUT then collect(e.path) end
    elseif pictures.is_picture(e.name) then
      files[#files + 1] = e.path
    end
  end
end
for _, dir in ipairs(folders) do collect(dir) end

if #files == 0 then
  print("There are no pictures here to make smaller: pick JPEG, PNG, GIF, WebP or BMP pictures, or a folder of them.")
  return
end

local replace = ferry.confirm("Replace the " .. #files .. (#files == 1 and " picture" or " pictures")
  .. " with smaller ones? They're backed up first. No puts the smaller ones in a \"" .. OUT
  .. "\" folder beside them.")

-- Names given in this run, so two pictures (a.bmp and a.webp) don't both become a.jpg.
local claimed = {}
local function taken(path)
  return claimed[path:lower()] or ferry.exists(path)
end

-- Makes the picture at `path` smaller; gives "done", "same" (it fits already) or "kept" and why.
local function resize(path)
  local dir, name = ferry.dirname(path), ferry.basename(path)
  local to_dir = replace and dir or ferry.join(dir, OUT)
  local new, data, smaller, why, w, h = pictures.shrink(name, ferry.read(path), size, function(n)
    return taken(ferry.join(to_dir, n))
  end)
  if why then return "kept", why end
  if not smaller then return "same" end
  local to = ferry.join(to_dir, new)
  if not replace and taken(to) then return "kept", ferry.join(OUT, new) .. " is already there" end
  claimed[to:lower()] = true
  if replace and new == name then
    ferry.write(path, data)
  elseif replace then
    ferry.create(to, data)
    ferry.remove(path)
  else
    ferry.mkdir(to_dir, true)
    ferry.create(to, data)
  end
  if not ferry.trial then
    print(name .. " → " .. (replace and "" or (OUT .. "/")) .. new .. " (" .. w .. " × " .. h .. ")")
  end
  return "done"
end

local done, same, kept = 0, 0, 0
for _, path in ipairs(files) do
  local ok, how, why = pcall(resize, path)
  if not ok then how, why = "kept", how end
  if how == "done" then
    done = done + 1
  elseif how == "same" then
    same = same + 1
  else
    print(ferry.basename(path) .. ": kept as it is, " .. why)
    kept = kept + 1
  end
end

print(string.format("%s %d of %d %s %s%s%s.", ferry.trial and "Would make" or "Made", done, #files,
  #files == 1 and "picture" or "pictures", pictures.shown(size),
  same > 0 and string.format(", %d %s already", same, same == 1 and "fits" or "fit") or "",
  kept > 0 and string.format(", %d kept as %s", kept, kept == 1 and "it is" or "they are") or ""))
