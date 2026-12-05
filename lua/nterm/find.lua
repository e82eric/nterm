-- Finding files, folders, text and buffers in nterm pickers, for Neovim
-- running in a pane: what Telescope's find_files, grep_string, buffers,
-- oldfiles, current_buffer_fuzzy_find and resume do, and a picker of
-- folders to change to. The pickers are the session daemon's, so what lists
-- files and searches them runs in the daemon, and each row is previewed by
-- it.
--
--   -- nterm-daemon.lua, on the machine Neovim runs on
--   local find = require("nterm.find")
--   local places = require("nterm.places")
--   local ripgrep = require("nterm.ripgrep")
--   return { pickers = {
--     Places = places.picker(),             -- buffers, old files, lines
--     ["Project files"] = find.files_picker(),
--     Folders = find.directories_picker(),
--     Ripgrep = ripgrep.search(),
--   } }
--
--   -- Neovim's config
--   if vim.env.NTERM_SHARE then vim.opt.rtp:append(vim.env.NTERM_SHARE) end
--   local find = require("nterm.find")
--   vim.keymap.set("n", "<leader>of", find.files)
--   vim.keymap.set("n", "<leader>b", find.buffers)
--
-- Each function takes { fallback = function() ... end }, called in place of
-- the picker when there is no nterm pane to show it in, or when the window
-- will not show it; and { position = "cursor" }.
local places = require("nterm.places")

local M = {}

-- The daemon's half ----------------------------------------------------

-- The files under the folder it is opened in (`cwd`), as `rg --files` lists
-- them: what .gitignore leaves out is left out, hidden files are in, .git
-- is not. A row is the path under that folder; each is previewed as
-- nterm.files previews a file. rg has to be on the daemon's PATH.
--
-- Options: args (in place of rg's), preview (in place of nterm.files'),
-- and position, preview_visible, sort, initial_query.
function M.files_picker(options)
  options = options or {}
  local made = {
    type = "Command",
    args = options.args or { "rg", "--files", "--hidden", "--glob", "!.git/" },
  }
  for _, name in ipairs({ "position", "preview_visible", "sort", "initial_query" }) do
    made[name] = options[name]
  end
  if options.preview ~= false then
    made.preview = options.preview or require("nterm.files").preview()
  end
  return made
end

-- The folders under the folder it is opened in (`cwd`), each its whole
-- path, previewed as what is in it. Options: those of nterm.files'
-- directories, such as max_depth.
function M.directories_picker(options)
  local files = require("nterm.files")
  local made = {}
  for key, value in pairs(options or {}) do
    made[key] = value
  end
  if made.preview == nil then
    made.preview = files.preview()
  end
  return files.directories(made)
end

-- Neovim's half --------------------------------------------------------

-- The daemon's pickers, by their names in its file.
M.options = { files = "Project files", directories = "Folders", grep = "Ripgrep" }

function M.setup(options)
  M.options = vim.tbl_extend("force", M.options, options or {})
end

M.resume = function(options)
  options = options or {}
  if not places.available() and options.fallback then
    options.fallback()
    return
  end
  places.resume()
end

-- The files under options.cwd (Neovim's directory), from the daemon's
-- `Project files`; Enter edits the one chosen.
function M.files(options)
  options = options or {}
  if not places.ready(options) then
    return
  end
  local cwd = options.cwd or vim.fn.getcwd()
  places.show({
    picker = M.options.files, params = places.params(options, { cwd = cwd }), fallback = options.fallback,
    choose = function(value)
      places.open_file(places.join(cwd, value))
    end,
  })
end

-- The folders under options.cwd (Neovim's directory), from the daemon's
-- `Folders`; Enter makes the one chosen Neovim's directory.
function M.directories(options)
  options = options or {}
  if not places.ready(options) then
    return
  end
  local cwd = options.cwd or vim.fn.getcwd()
  places.show({
    picker = M.options.directories, params = places.params(options, { cwd = cwd }), fallback = options.fallback,
    choose = function(value)
      local folder = places.join(cwd, value)
      vim.api.nvim_set_current_dir(folder)
      vim.notify(folder)
    end,
  })
end

-- What ripgrep reads as `text` itself, not as a pattern.
local function literal(text)
  return (text:gsub("[%.%+%*%?%(%)|%[%]{}%^%$#&%-~\\]", "\\%0"))
end
M._literal = literal

-- The lines under options.cwd (Neovim's directory) that have
-- options.search, from the daemon's `Ripgrep`: the text as it is, or with
-- options.regex, a regular expression. With no search, it is asked for
-- first, and Escape on the lines goes back to it. Enter goes to the line.
function M.grep(options)
  options = options or {}
  if not places.ready(options) then
    return
  end
  local cwd = options.cwd or vim.fn.getcwd()
  local origin = places.here()
  local function search(text, on_cancel)
    places.show({
      picker = M.options.grep, origin = origin, fallback = options.fallback, on_cancel = on_cancel,
      params = places.params(options, { cwd = cwd, pattern = options.regex and text or literal(text) }),
      choose = function(value, spec)
        local path, line, column = value:match("^(.-):(%d+):(%d+):")
        if path then
          places.go(places.place(places.join(cwd, path), tonumber(line), tonumber(column)), spec.origin)
        end
      end,
    })
  end
  if options.search then
    search(options.search)
    return
  end
  local function ask(query)
    places.ask(options, "Grep:", query, function(typed)
      search(typed, function()
        ask(typed)
      end)
    end)
  end
  ask(options.query)
end

-- grep for the word under the cursor, or options.search.
function M.grep_string(options)
  options = vim.tbl_extend("force", {}, options or {})
  options.search = options.search or vim.fn.expand("<cword>")
  if options.search == "" then
    vim.notify("No word under the cursor")
    return
  end
  M.grep(options)
end

-- Where the cursor was last in a buffer: in a window showing it, or when it
-- was left.
local function last_place(info)
  if #info.windows > 0 then
    local at = vim.api.nvim_win_get_cursor(info.windows[1])
    return at[1], at[2] + 1
  end
  local found, mark = pcall(vim.api.nvim_buf_get_mark, info.bufnr, '"')
  if found and mark[1] > 0 then
    return mark[1], mark[2] + 1
  end
  return math.max(info.lnum or 1, 1), 1
end

-- The listed buffers, the last used first and this one last, each at
-- where the cursor was in it; a buffer changed, or not a file, previewed
-- as it is in Neovim. Enter goes to it.
function M.buffers(options)
  options = options or {}
  if not places.ready(options) then
    return
  end
  local origin = places.here()
  local shown = places.show({ params = places.params(options), rows = true, origin = origin, fallback = options.fallback })
  local infos = vim.fn.getbufinfo({ buflisted = 1 })
  table.sort(infos, function(a, b)
    if (a.bufnr == origin.buf) ~= (b.bufnr == origin.buf) then
      return b.bufnr == origin.buf
    end
    return a.lastused > b.lastused
  end)
  local rows, cache = {}, {}
  for _, info in ipairs(infos) do
    local buf = info.bufnr
    local line, column = last_place(info)
    local file = info.name ~= "" and vim.bo[buf].buftype == ""
    local text = info.name ~= "" and places.short(info.name) or "[No Name]"
    if info.changed == 1 then
      text = text .. " [+]"
    end
    rows[#rows + 1] = {
      text = string.format("%d %s", buf, text),
      value = file and places.place(info.name, line, column) or string.format("buffer:%d:%d:%d:", buf, line, column),
      description = places.description(buf, line, cache),
    }
  end
  shown.rows(rows)
end

-- The files edited before (v:oldfiles) that are still there, but this one;
-- Enter edits the one chosen.
function M.oldfiles(options)
  options = options or {}
  if not places.ready(options) then
    return
  end
  local shown = places.show({
    params = places.params(options), rows = true, fallback = options.fallback,
    choose = function(value)
      places.open_file(value)
    end,
  })
  local current = vim.api.nvim_buf_get_name(0)
  local rows, cache = {}, {}
  for _, path in ipairs(vim.v.oldfiles) do
    if not places.same_file(path, current) and vim.uv.fs_stat(path) then
      rows[#rows + 1] = {
        text = places.short(path),
        value = path,
        description = places.description(places.buffer_of(path), 1, cache, false)
          or places.file_description(path, 1),
      }
    end
  end
  shown.rows(rows)
end

-- The lines of this buffer that are not blank, as they are in Neovim; Enter
-- goes to the line.
function M.lines(options)
  options = options or {}
  if not places.ready(options) then
    return
  end
  local buf = vim.api.nvim_get_current_buf()
  local shown = places.show({ params = places.params(options), rows = true, fallback = options.fallback })
  local name = vim.api.nvim_buf_get_name(buf)
  local file = name ~= "" and vim.bo[buf].buftype == ""
  local rows, cache = {}, {}
  for number, line in ipairs(vim.api.nvim_buf_get_lines(buf, 0, -1, false)) do
    if line:find("%S") then
      local column = (line:find("%S"))
      rows[#rows + 1] = {
        text = places.one_line(line),
        value = file and places.place(name, number, column) or string.format("buffer:%d:%d:%d:", buf, number, column),
        description = places.description(buf, number, cache),
      }
    end
  end
  shown.rows(rows)
end

return M
