-- Making pictures smaller, shared by the scripts that do it: `require("pictures")`.
--
--   local pictures = require("pictures")
--   local size = pictures.ask_size("the pictures inside", true)  -- false: keep them; nil: stop
--   local name, data, smaller, why, w, h = pictures.shrink("a.webp", bytes, size)
--
-- A size is {side = 1600, by = "longer"}: the picture's longer side ("longer"), its shorter one
-- ("shorter"), its width ("width") or its height ("height") made at most `side` pixels, keeping
-- its shape (`ferry.resize`'s `by`).

local M = {}

-- The extensions of the pictures `ferry.resize` reads, lower case.
M.EXTS = { jpg = true, jpeg = true, png = true, gif = true, webp = true, bmp = true }

local SIDES = {
  longer = "longer", long = "longer", bigger = "longer", big = "longer", l = "longer",
  shorter = "shorter", short = "shorter", smaller = "shorter", small = "shorter", s = "shorter",
  width = "width", wide = "width", w = "width",
  height = "height", high = "height", tall = "height", h = "height",
}

-- Whether the file called `name` is a picture this makes smaller, by its extension.
function M.is_picture(name)
  local ext = name:match("%.(%w+)$")
  return ext ~= nil and M.EXTS[ext:lower()] == true
end

-- A size as typed: "1600" (the longer side), "1600 shorter", "1600 width", "h 1600"…; nil and
-- why not for what isn't one.
function M.parse(text)
  local words = {}
  for w in text:lower():gmatch("%S+") do words[#words + 1] = w end
  local side, by
  for _, w in ipairs(words) do
    local n = tonumber(w)
    if n and not side then
      side = n
    elseif SIDES[w] and not by then
      by = SIDES[w]
    else
      return nil, "“" .. w .. "” isn't a size or a side"
    end
  end
  if not side or side < 1 or side ~= math.floor(side) then
    return nil, "there's no size in pixels in it"
  end
  return { side = math.tointeger(side), by = by or "longer" }
end

-- How `size` reads: "1600 pixels on the longer side".
function M.shown(size)
  local which = size.by == "width" and "wide" or size.by == "height" and "high"
  if which then return size.side .. " pixels " .. which end
  return size.side .. " pixels on the " .. size.by .. " side"
end

-- Asks how big `what` may be. Gives a size; false for an empty answer (keep them as they are,
-- when `optional`); nil for Cancel, or for what isn't a size, which it says.
function M.ask_size(what, optional)
  local typed = ferry.ask("Make " .. what .. " at most how many pixels? 1600 is the longer side; "
    .. "add shorter, width or height for another (1600 width)"
    .. (optional and ". Leave it empty to keep them as they are." or "."), "")
  if typed == nil then return nil end
  typed = typed:match("^%s*(.-)%s*$")
  if typed == "" then
    if optional then return false end
    print("No size given: nothing was changed.")
    return nil
  end
  local size, why = M.parse(typed)
  if not size then
    print(typed .. " isn't a size: " .. why .. ". Type a whole number such as 1600, or 1600 width.")
  end
  return size
end

-- Picture `name` (its bytes `data`) made `size`. Gives its name, its bytes and whether it was
-- made smaller (then nil, and its width and height). A picture whose format changes (a WebP made
-- a JPEG) gets the new extension, unless `taken(new_name)` says that name is in use: it's then
-- kept as it is. A file that isn't a picture, or one that can't be read as one, comes back as it
-- was; for the second, also why.
function M.shrink(name, data, size, taken)
  if not M.is_picture(name) then return name, data, false end
  local ok, small, ext, w, h = pcall(ferry.resize, data, size.side, { by = size.by })
  if not ok then return name, data, false, small end
  if not small or small == data then return name, data, false end
  local old = name:match("%.(%w+)$"):lower()
  if old == ext or (old == "jpeg" and ext == "jpg") then return name, small, true, nil, w, h end
  local renamed = name:gsub("%.%w+$", "." .. ext)
  if taken and taken(renamed) then return name, data, false end
  return renamed, small, true, nil, w, h
end

return M
