-- Shows the files in the folder, and those inside it, that share a name with another one.
--
-- Run on a search's results, it looks among those instead. Changes nothing: what it finds opens
-- in a tab of its own, to sort, open or pick from.

local files = {}
if ferry.searched or #ferry.items > 0 then
  for _, path in ipairs(ferry.items) do files[#files + 1] = ferry.stat(path) end
  if ferry.searched and not ferry.searched.complete then
    print("Only the first results of the search are listed, so some may be missing.")
  end
else
  local all
  files, all = ferry.find(ferry.dir, nil, {kind = "file"})
  if not all then print("There are more files than could be looked at.") end
end

local by_name, order = {}, {}
for _, e in ipairs(files) do
  if not e.dir then
    local name = e.name:lower()
    if not by_name[name] then
      by_name[name] = {}
      order[#order + 1] = name
    end
    table.insert(by_name[name], e)
  end
end

local same = {}
for _, name in ipairs(order) do
  if #by_name[name] > 1 then
    print(name, #by_name[name])
    for _, e in ipairs(by_name[name]) do same[#same + 1] = e end
  end
end
if #same == 0 then
  print("No two files have the same name.")
else
  ferry.show(same, "Same names")
end
