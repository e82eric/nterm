-- Places in files, in an nterm picker, for Neovim running in a pane: the
-- core nterm.lsp and nterm.find share. Neovim gives the rows, each a place
-- (`path:line:column:`), to the daemon's `Places` picker; it shows the file
-- round the place rested on, and Enter goes to it.
--
--   -- nterm-daemon.lua, on the machine Neovim runs on
--   local places = require("nterm.places")
--   return { pickers = { Places = places.picker() } }
--
-- A buffer Neovim has changed, or that is not a file, is previewed as it is
-- in Neovim: its text is written to a file of Neovim's temporary folder,
-- which the row's description names and the daemon reads.
local M = {}

-- The daemon's half ----------------------------------------------------

-- A picker of the rows a program gives, each previewed by M.preview().
-- Options: preview (in place of M.preview(), false for none); columns, the
-- names of those its rows are given in (a row's `columns`), which then
-- show lined up under them; and the fields any picker has: position,
-- preview_visible, sort, initial_query, keys.
function M.picker(options)
  options = options or {}
  local made = { type = "Items" }
  for _, name in ipairs({ "position", "preview_visible", "sort", "initial_query", "keys", "columns" }) do
    made[name] = options[name]
  end
  if options.preview ~= false then
    made.preview = options.preview or M.preview()
  end
  return made
end

-- What shows for a row: the file its description names, at its line, as
-- Neovim wrote it (JSON: file, line, name, extension, highlight); or, with
-- none, its value's file round its line, as a ripgrep match shows.
function M.preview()
  local ripgrep = require("nterm.ripgrep")
  local by_value = ripgrep.preview()
  return {
    type = "Dynamic",
    resolve = function(item, params)
      local said = item.description
      local decoded, told = false, nil
      if said and said ~= "" then
        decoded, told = pcall(nterm.json_parse, said)
      end
      if not (decoded and type(told) == "table" and told.file) then
        return by_value.resolve(item, params)
      end
      local text, at = ripgrep.lines_round(told.file, tonumber(told.line) or 1)
      if not text then
        return { type = "Text", text = at, syntax = "PlainText" }
      end
      return {
        type = "Text", text = text, name = told.name,
        syntax = told.extension and "Auto" or "PlainText", extension = told.extension,
        center_line = at, highlight_line = told.highlight ~= false and at or nil,
      }
    end,
  }
end

-- Neovim's half ----------------------------------------------------------

-- picker: the daemon picker's name; position: "cursor" to open it at the
-- cursor rather than in the middle; program: npick's path where it is run
-- (not Windows), when it is not beside the daemon or on the PATH.
M.options = { picker = "Places", position = nil, program = nil }

function M.setup(options)
  M.options = vim.tbl_extend("force", M.options, options or {})
  require("nterm.pipe").program = M.options.program
end

-- Whether Neovim is in an nterm pane whose daemon it can reach.
function M.available()
  return require("nterm.pipe").available()
end

-- Whether the picker can be shown; if not, the fallback is run instead, or
-- that it cannot be said.
function M.ready(options)
  if M.available() then
    return true
  end
  if options.fallback then
    options.fallback()
  else
    vim.notify("nterm: not in an nterm pane whose daemon can be reached", vim.log.levels.WARN)
  end
  return false
end

-- What a picker is opened with: the directory, where it opens, and more.
function M.params(options, more)
  local params = { cwd = vim.fn.getcwd() }
  local position = options.position or M.options.position
  if position then
    params.position = position
  end
  return vim.tbl_extend("force", params, more or {})
end

-- The path of a quickfix item, whole.
function M.path_of(item)
  if item.filename and item.filename ~= "" then
    return item.filename
  end
  if item.bufnr and item.bufnr > 0 then
    return vim.api.nvim_buf_get_name(item.bufnr)
  end
end

-- Whether two paths are one file: a server's are `c:\...` where Neovim's
-- buffer is `C:/...`, and Windows' are the same in either case.
function M.same_file(a, b)
  if not a or not b then
    return false
  end
  a, b = vim.fs.normalize(a), vim.fs.normalize(b)
  if vim.fn.has("win32") == 1 then
    a, b = a:lower(), b:lower()
  end
  return a == b
end

-- A path as a row shows it: under the home folder or the current directory.
function M.short(path)
  return vim.fn.fnamemodify(path, ":~:.")
end

-- A row's text is one line.
function M.one_line(text)
  return vim.trim(((text or ""):gsub("%s+", " ")))
end

-- A path under cwd, or whole as it is.
function M.join(cwd, path)
  if path:match("^%a:[\\/]") or path:match("^[\\/]") then
    return path
  end
  return vim.fs.joinpath(cwd, path)
end

-- A row's value: the place, `path:line:column:`.
function M.place(path, line, column)
  return string.format("%s:%d:%d:", path, line or 1, column or 1)
end

-- The place of a quickfix item; of a buffer with no name, `buffer:N:...`.
function M.place_of(item)
  local path = M.path_of(item)
  if (not path or path == "") and item.bufnr and item.bufnr > 0 then
    return string.format("buffer:%d:%d:%d:", item.bufnr, item.lnum or 1, item.col or 1)
  end
  return M.place(path, item.lnum, item.col)
end

-- Ask for a line of text with the daemon's `prompt` picker, `label` before
-- it and `query` in it, and give on_typed what was typed at Enter. Escape,
-- or nothing typed, ends it.
function M.ask(options, label, query, on_typed)
  local params = M.params(options, { prompt = label })
  if query and query ~= "" then
    params.query = query
  end
  require("nterm.pipe").open("prompt", params, { rows = false }, function(typed, why)
    if not typed then
      if why ~= true then
        vim.notify("nterm: " .. why, vim.log.levels.WARN)
      end
      return
    end
    if typed ~= "" then
      on_typed(typed)
    end
  end)
end

-- Where the cursor is, for the jump list and the tag stack.
function M.here()
  local win = vim.api.nvim_get_current_win()
  local from = vim.fn.getpos(".")
  from[1] = vim.api.nvim_get_current_buf()
  return { win = win, buf = from[1], from = from, tag = vim.fn.expand("<cword>") }
end

-- Go to a place: `path:line:column:`, or `buffer:N:line:column:` for a
-- buffer that is not a file. The place left is on the jump list, and with
-- tag, on the tag stack too, as Neovim leaves it going to a definition.
function M.go(value, origin, tag)
  local buf, line, column
  local number, at_line, at_column = value:match("^buffer:(%d+):(%d+):(%d+):$")
  if number then
    buf, line, column = tonumber(number), at_line, at_column
    if not vim.api.nvim_buf_is_valid(buf) then
      vim.notify("nterm: that buffer is gone", vim.log.levels.WARN)
      return
    end
  else
    local path
    path, line, column = value:match("^(.*):(%d+):(%d+):$")
    if not path then
      vim.notify("nterm: not a place: " .. value, vim.log.levels.ERROR)
      return
    end
    buf = vim.fn.bufadd(path)
    vim.bo[buf].buflisted = true
  end
  origin = origin or M.here()
  local win = vim.api.nvim_win_is_valid(origin.win) and origin.win or vim.api.nvim_get_current_win()
  vim.api.nvim_set_current_win(win)
  vim.cmd("normal! m'")
  if tag then
    vim.fn.settagstack(win, { items = { { tagname = origin.tag, from = origin.from } } }, "t")
  end
  vim.api.nvim_win_set_buf(win, buf)
  line = math.min(tonumber(line), vim.api.nvim_buf_line_count(buf))
  pcall(vim.api.nvim_win_set_cursor, win, { line, math.max(tonumber(column) - 1, 0) })
  vim.cmd("normal! zv")
end

-- Open a file in the window, as :edit does, but never refused for the
-- buffer there having changes: the place left is on the jump list.
function M.open_file(path)
  vim.cmd("normal! m'")
  local buf = vim.fn.bufadd(path)
  vim.bo[buf].buflisted = true
  vim.api.nvim_win_set_buf(0, buf)
end

-- Extensions for filetypes, for a buffer whose name has none: what its
-- preview is coloured as.
M.extensions = {
  rust = "rs", lua = "lua", python = "py", cs = "cs", c = "c", cpp = "cpp", go = "go",
  javascript = "js", typescript = "ts", json = "json", markdown = "md", sh = "sh",
  bash = "sh", ps1 = "ps1", toml = "toml", yaml = "yml", vim = "vim", diff = "diff",
  git = "diff", xml = "xml", html = "html", css = "css", sql = "sql", java = "java",
}

-- The buffers written for previews, by the picker they were written for:
-- kept while that picker may be resumed, let go when another is opened.
local written = {}

local function forget_written()
  for _, path in ipairs(written) do
    os.remove(path)
  end
  written = {}
end

-- Only in Neovim: the daemon loads this module too, for M.picker.
if vim then
  vim.api.nvim_create_autocmd("VimLeavePre", { callback = forget_written })
end

-- What a row of `buf` gives its preview, as `description`, for `line`: nil
-- for a file as it is on disk, which the preview reads itself; for a buffer
-- changed, or not a file, a copy of its text, written once for each picker
-- (cache: a table kept for the picker). Options: highlight (true), whether
-- the line is marked.
function M.description(buf, line, cache, highlight)
  if not buf or buf <= 0 or not vim.api.nvim_buf_is_loaded(buf) then
    return nil
  end
  local name = vim.api.nvim_buf_get_name(buf)
  local on_disk = vim.bo[buf].buftype == "" and name ~= "" and not vim.bo[buf].modified
    and vim.uv.fs_stat(name) ~= nil
  if on_disk and highlight ~= false then
    return nil
  end
  local copy = cache[buf]
  if not copy then
    local extension = name:match("%.([%w_]+)$") or M.extensions[vim.bo[buf].filetype]
    local file = name
    if not on_disk then
      file = vim.fn.tempname() .. (extension and ("." .. extension) or "")
      local lines = vim.api.nvim_buf_get_lines(buf, 0, -1, false)
      if vim.fn.writefile(lines, file, "b") ~= 0 then
        return nil
      end
      written[#written + 1] = file
    end
    copy = {
      file = file, extension = extension,
      name = name ~= "" and vim.fn.fnamemodify(name, ":t") or nil,
    }
    cache[buf] = copy
  end
  return vim.json.encode({
    file = copy.file, line = line, name = copy.name, extension = copy.extension,
    highlight = highlight ~= false,
  })
end

-- A row's description for a file on disk, shown at `line`, not marked
-- unless highlight: for rows whose value is not a place.
function M.file_description(path, line, highlight)
  return vim.json.encode({
    file = path, line = line or 1, name = vim.fn.fnamemodify(path, ":t"),
    extension = path:match("%.([%w_]+)$"), highlight = highlight == true,
  })
end

-- The buffer of a path, if Neovim has it loaded.
function M.buffer_of(path)
  if not path or path == "" then
    return nil
  end
  local buf = vim.fn.bufnr(path)
  if buf > 0 and vim.api.nvim_buf_is_loaded(buf) then
    return buf
  end
end

-- The last picker shown, for M.resume: what showed it, and what was typed
-- in it when a row was chosen.
local last

-- Show a picker, then give it its rows (made after it is shown: see
-- M.description). spec:
--   picker: the daemon's picker (M.options.picker)
--   params: what it is opened with (M.params(spec))
--   rows: true when the picker takes rows, given later with :rows
--   preview(row, answer): what shows for a row given with `asks = true`,
--     said when it can be by calling answer { text | lines, name,
--     extension, line } or answer { error = why }: for what Neovim has to
--     work out, and no file holds. Where the pipe is spoken by Neovim.
--   choose(value, spec): what is done with the row chosen (M.go there)
--   on_cancel(): at Escape
--   fallback(): when the window will not show it
--   refused(why, code): asked first when it could not be shown, with the
--     daemon's code for why; true if it has seen to it, and then nothing
--     is said and fallback is not called
--   origin: where the cursor was (M.here())
--   tag: whether going there is put on the tag stack
-- Gives back
--   rows(list): the rows, each { text, value, description, asks, columns },
--     all at once (columns: what it shows in each of the picker's);
--     none closes the picker, saying "Nothing found".
--   close(message, level): close the picker, saying message if given.
function M.show(spec, kept)
  spec.origin = spec.origin or M.here()
  spec.params = spec.params or M.params(spec)
  -- What the last picker wrote for its previews is for it alone; one
  -- resumed keeps its own. So rows are made after the picker is shown.
  if last ~= spec then
    forget_written()
    last = spec
  end
  local over = false
  local options = { rows = spec.rows, preview = spec.preview }
  -- One the daemon kept is shown again as it was left: it has the rows.
  if kept then
    options.resume = { id = kept, rows = spec.given or {} }
  end
  local request = require("nterm.pipe").open(spec.picker or M.options.picker, spec.params, options, function(value, why, code, query, keeps)
    if over then
      return
    end
    over = true
    -- What the daemon keeps it as, and what was typed, for M.resume.
    if value or why == true then
      spec.kept = keeps
      spec.query = query or spec.query
    end
    if value then
      if spec.choose then
        spec.choose(value, spec)
      else
        M.go(value, spec.origin, spec.tag)
      end
    elseif why == true then
      if spec.on_cancel then
        spec.on_cancel()
      end
    elseif kept and code == "not_kept" then
      -- The daemon has it no more: shown as it is without.
      M.resume()
    elseif not (spec.refused and spec.refused(why, code)) then
      vim.notify("nterm: " .. why, vim.log.levels.WARN)
      if spec.fallback then
        spec.fallback()
      end
    end
  end)
  local shown = {}
  function shown.close(message, level)
    if over then
      return
    end
    over = true
    -- Leaving ends the picker in the window.
    request.close()
    if message then
      vim.notify(message, level)
    end
  end
  function shown.rows(rows)
    if over then
      return
    end
    if #rows == 0 then
      shown.close("Nothing found")
      return
    end
    spec.given = rows
    request.rows(rows)
  end
  return shown
end

-- Show the last picker again, with the rows it had and what was typed: as
-- the daemon kept it, where it did (one that had all its rows when it
-- ended, where the pipe is spoken here), and given its rows again where
-- it did not.
function M.resume()
  if not last then
    vim.notify("nterm: no picker to resume")
    return
  end
  local spec = last
  if not M.ready(spec) then
    return
  end
  spec.origin = M.here()
  if spec.kept then
    local kept = spec.kept
    spec.kept = nil
    M.show(spec, kept)
    return
  end
  spec.params.query = spec.query
  local shown = M.show(spec)
  if spec.rows then
    shown.rows(spec.given or {})
  end
end

return M
