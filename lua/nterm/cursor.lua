-- The word before the shell's cursor, for a picker that opens filtered by it
-- and puts what is chosen in its place.
--
--   local cursor = require("nterm.cursor")
--   Words = function(context)
--     local word = cursor.word(context)
--     return {
--       type = "Items", items = { "main", "feature/x" }, position = "Cursor",
--       initial_query = word.text ~= "" and word.text or nil,
--       action = function(app, item) cursor.replace(app, word, item.value) end,
--     }
--   end
local M = {}

-- What a word is made of: letters, digits, the characters of paths, refs and
-- options, and any character that is not ASCII. The end of a prompt
-- (> $ # %), spaces and what a shell reads as its own (| ; & ( ) < quotes)
-- are not, so a word never takes in the prompt: at an empty `C:\src>`,
-- `PS C:\> ` or `me@host:~$ ` there is none.
M.class = "[%w%._/\\%-:@{}~%^+=,\128-\255]"

-- The word just before the cursor in `line_before_cursor`, as typed: the
-- run of word characters up to the cursor, with the quote that opens it when
-- one does.
function M.typed(line_before_cursor)
  local run = line_before_cursor:match(M.class .. "*$")
  local at = #line_before_cursor - #run
  local quote = line_before_cursor:sub(at, at)
  if (quote == "'" or quote == '"') and (at == 1 or line_before_cursor:sub(at - 1, at - 1):match("%s")) then
    run = quote .. run
  end
  return run
end

-- The word before the cursor of a picker's `context`:
--   text   what the picker opens filtered by, its opening quote left off;
--   erase  how many characters before the cursor what is chosen replaces;
--   space  what goes before what is chosen.
-- A word that starts with "-" is an option, not a word: nothing is erased,
-- and what is chosen goes after a space.
function M.word(context)
  local typed = M.typed(context.line_before_cursor or "")
  if typed:match("^%-") then
    return { text = "", erase = 0, space = " " }
  end
  return { text = (typed:gsub("^['\"]", "")), erase = utf8.len(typed) or #typed, space = "" }
end

-- Put `text` in place of `word` (see M.word): the word's characters before
-- the cursor are erased first. With no word, `text` is only typed.
function M.replace(app, word, text)
  app:replace_prompt(word.space .. text, word.erase, 0)
end

return M
