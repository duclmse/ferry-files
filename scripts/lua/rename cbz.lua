-- Renames each CBZ to "[author] title.cbz", from the ComicInfo.xml or info.yaml packed in it.
-- (How they're read is lib/comics.lua's.)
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

local comics = require("comics")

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
  local ok, got, why = pcall(comics.info, path)
  if not ok then got, why = nil, tostring(got) end
  if not got then
    print(name .. ": kept, " .. why)
    kept = kept + 1
  else
    local new = comics.clean(got.author and ("[" .. got.author .. "] " .. got.title) or got.title) .. ".cbz"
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
