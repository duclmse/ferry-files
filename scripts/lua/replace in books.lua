-- Finds and replaces words in every EPUB picked (or in the folder), asking before each book is saved.
--
-- Pick books, then Run script ▸ replace in books. It asks what to find and what to put in its
-- place, lists what it found in each book by chapter, and asks before saving. Only the chapters'
-- words change, never their markup. Each book is backed up as it's saved. Try the script first
-- (the eye button) to see the matches and save nothing.

-- How to look. case: capitals must match; word: whole words only; regex: what to find is a
-- regular expression, and ${1} in the replacement is what its first group matched; keep_case:
-- Cat becomes Dog and CAT becomes DOG.
local HOW = {case = false, word = true, regex = false, keep_case = true}

local books = {}
local from = ferry.items
if #from == 0 then
  from = {}
  for _, e in ipairs(ferry.list(ferry.dir)) do from[#from + 1] = e.path end
end
for _, path in ipairs(from) do
  if path:lower():match("%.epub$") then books[#books + 1] = path end
end
if #books == 0 then
  print("No books here: pick some .epub files first.")
  return
end

local find = ferry.ask("Find in " .. #books .. (#books == 1 and " book:" or " books:"))
if not find then return end
local with = ferry.ask("Replace “" .. find .. "” with:", "")
if not with then return end

for _, path in ipairs(books) do
  local name = ferry.basename(path)
  local ok, err = pcall(function()
    local book = ferry.epub(path)
    local chapters, total = book:find(find, HOW)
    if total == 0 then
      print(name .. ": not found")
      return
    end
    for _, c in ipairs(chapters) do
      print(name .. ", " .. c.title .. ": " .. c.count)
      print("    " .. c.matches[1])
    end
    if ferry.confirm("Replace " .. total .. " in " .. name .. "?") then
      book:replace(find, with, HOW)
      book:save()
      print(name .. ": replaced " .. total)
    end
  end)
  if not ok then print(name .. ": " .. err) end
end
