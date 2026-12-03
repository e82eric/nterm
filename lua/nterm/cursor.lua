-- The word before the shell's cursor, for a picker that opens filtered by it
-- and puts what is chosen in its place. The git and snippets pickers use it.
--
--   local cursor = require("nterm.cursor")
--   Words = function(context)
--     local word = cursor.word(context)
--     return {
--       type = "Items", items = { "main", "feature/x" }, position = "Cursor",
--       initial_query = word.text,
--       action = function(app, item) cursor.replace(app, word, item.value) end,
--     }
--   end
local M = {}

-- What a word is made of: letters, digits, the characters of paths, refs and
-- options, and any character that is not ASCII. Spaces, the usual ends of a
-- prompt (> $ # %) and what a shell reads as its own (| ; & ( ) < quotes) are
-- not, so a prompt that ends in one of those is not part of a word: at an
-- empty `C:\src>`, `PS C:\> ` or `me@host:~$ ` there is none. A prompt that
-- ends in another character with no space after it, such as ❯ or λ, is
-- taken as part of the word.
local class = "[%w%._/\\%-:@{}~%^+=,\128-\255]"

-- The word just before the cursor in `line_before_cursor`, as typed: the
-- run of word characters up to the cursor, with the quote before it when
-- that quote opens it, which it does after a space or at the line's start.
local function typed(line_before_cursor)
  local run = line_before_cursor:match(class .. "*$")
  local at = #line_before_cursor - #run
  local quote = line_before_cursor:sub(at, at)
  if (quote == "'" or quote == '"') and (at == 1 or line_before_cursor:sub(at - 1, at - 1):match("%s")) then
    run = quote .. run
  end
  return run
end

-- The word before the cursor of a picker's `context`:
--   text   what the picker opens filtered by, its opening quote left off;
--          "" is no query;
--   erase  how many characters before the cursor what is chosen replaces;
--   space  what goes before what is chosen.
-- A word that starts with "-" is an option, not a word: nothing is erased,
-- and what is chosen goes after a space.
function M.word(context)
  local word = typed(context.line_before_cursor)
  if word:match("^%-") then
    return { text = "", erase = 0, space = " " }
  end
  return { text = (word:gsub("^['\"]", "")), erase = utf8.len(word), space = "" }
end

-- Put `text` in place of `word` (see M.word): the word's characters before
-- the cursor are erased first. With no word, `text` is only typed.
function M.replace(app, word, text)
  app:replace_prompt(word.space .. text, word.erase, 0)
end

return M
