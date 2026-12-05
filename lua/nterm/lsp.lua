-- What a language server finds, in an nterm picker, for Neovim running in a
-- pane: references, definitions, implementations, symbols and diagnostics,
-- each row previewed at its line, and Enter going to it. Neovim asks the
-- server, as it does for its quickfix list, and gives the places to the
-- daemon's `Places` picker (nterm.places). A picker that will be shown is
-- opened as the server is asked, loading until it answers, so it is there
-- at once however long the server takes.
--
--   -- nterm-daemon.lua, on the machine Neovim runs on
--   local places = require("nterm.places")
--   return { pickers = { Places = places.picker() } }
--
--   -- Neovim's config. NTERM_SHARE, set in each pane, is the folder the
--   -- modules are installed in, so its lua\nterm is on 'runtimepath'.
--   if vim.env.NTERM_SHARE then vim.opt.rtp:append(vim.env.NTERM_SHARE) end
--   local lsp = require("nterm.lsp")
--   vim.keymap.set("n", "grr", lsp.references)
--   vim.keymap.set("n", "gd", lsp.definitions)
--
-- A file Neovim has changed is previewed as it is in Neovim.
--
-- Each function takes { fallback = function() ... end }, called in place of
-- the picker when there is no nterm pane to show it in, or when the window
-- will not show it (picker_pipe not enabled, another overlay open), so one
-- key can be Telescope's elsewhere; and { position = "cursor" }.
local places = require("nterm.places")

local M = {}

-- The daemon's half, for configurations written before it was Places'.
function M.picker(options)
  return places.picker(options)
end

M.setup = places.setup
M.available = places.available

-- Ask the buffer's language servers, and give done the quickfix items of all
-- their answers (to_items makes them of one answer), or nil and what a
-- server said when none answered and one failed.
local function ask(method, params, to_items, done)
  local buf = vim.api.nvim_get_current_buf()
  vim.lsp.buf_request_all(buf, method, params, function(results)
    local items, said = {}, nil
    for id, answer in pairs(results) do
      local client = vim.lsp.get_client_by_id(id)
      if answer.err then
        said = said or answer.err.message
      elseif answer.result and client then
        vim.list_extend(items, to_items(answer.result, client, buf))
      end
    end
    if #items == 0 and said then
      done(nil, said)
    else
      done(items)
    end
  end)
end

local function locations_of(result, client)
  return vim.lsp.util.locations_to_items(vim.islist(result) and result or { result }, client.offset_encoding)
end

local function symbols_of(result, client, buf)
  return vim.lsp.util.symbols_to_items(result, buf, client.offset_encoding)
end

-- Where the cursor is, as a request for each server.
local function position(origin, more)
  return function(client)
    return vim.tbl_extend("force", vim.lsp.util.make_position_params(origin.win, client.offset_encoding), more or {})
  end
end

-- Whether the picker can be shown, and the server asked.
local function ready(options, method)
  if not places.ready(options) then
    return false
  end
  if method and #vim.lsp.get_clients({ bufnr = 0, method = method }) == 0 then
    vim.notify("No language server here answers " .. method, vim.log.levels.WARN)
    return false
  end
  return true
end

-- A picker of places, going there on the tag stack too.
local function show(options, origin, on_cancel)
  return places.show({
    params = places.params(options), rows = true, origin = origin, tag = true,
    fallback = options.fallback, on_cancel = on_cancel,
  })
end

-- Rows of quickfix items: text(item) is what each shows. A file Neovim has
-- changed is previewed as it is in Neovim.
local function rows_of(items, text)
  local rows, cache = {}, {}
  for _, item in ipairs(items) do
    local path = places.path_of(item)
    if path then
      rows[#rows + 1] = {
        text = text(item),
        value = places.place_of(item),
        description = places.description(item.bufnr or places.buffer_of(path), item.lnum, cache),
      }
    end
  end
  return rows
end

-- A place's row: `path:line:column: text`, so what is typed matches the path
-- as well as the line.
local function place_text(item)
  return string.format("%s:%d:%d: %s", places.short(places.path_of(item) or ""), item.lnum or 0,
    item.col or 0, places.one_line(item.text))
end

-- A picker of the places one of the location requests finds. These wait for
-- the server, so as to go to one place with no picker, as Neovim does.
local function locations(method)
  return function(options)
    options = options or {}
    if not ready(options, method) then
      return
    end
    local origin = places.here()
    ask(method, position(origin), locations_of, function(items, said)
      if not items then
        vim.notify(method .. ": " .. said, vim.log.levels.WARN)
      elseif #items == 0 then
        vim.notify("No locations found")
      elseif #items == 1 then
        places.go(places.place_of(items[1]), origin, true)
      else
        show(options, origin).rows(rows_of(items, place_text))
      end
    end)
  end
end

M.definitions = locations("textDocument/definition")
M.declarations = locations("textDocument/declaration")
M.type_definitions = locations("textDocument/typeDefinition")
M.implementations = locations("textDocument/implementation")

-- The rows a request finds, in a picker opened while the server works:
-- rows(items) makes them, and says what to say when there are none.
local function streamed(shown, method, params, to_items, rows)
  ask(method, params, to_items, function(items, said)
    if not items then
      shown.close(method .. ": " .. said, vim.log.levels.WARN)
      return
    end
    local made, none = rows(items)
    if #made == 0 then
      shown.close(none or "Nothing found")
      return
    end
    shown.rows(made)
  end)
end

-- The references to what is under the cursor, but for the cursor's own line,
-- as Telescope leaves it out. Options: include_declaration (true).
function M.references(options)
  options = options or {}
  local method = "textDocument/references"
  if not ready(options, method) then
    return
  end
  local origin = places.here()
  local own_path = vim.api.nvim_buf_get_name(0)
  local own_line = vim.api.nvim_win_get_cursor(0)[1]
  local params = position(origin, { context = { includeDeclaration = options.include_declaration ~= false } })
  streamed(show(options, origin), method, params, locations_of, function(items)
    local others = {}
    for _, item in ipairs(items) do
      if not (item.lnum == own_line and places.same_file(places.path_of(item), own_path)) then
        others[#others + 1] = item
      end
    end
    return rows_of(others, place_text), "No other references"
  end)
end

-- Symbols as rows: `[Kind] name`, and, with where, where each is.
local function symbol_rows(where)
  return function(items)
    return rows_of(items, function(item)
      local text = places.one_line(item.text)
      if where then
        text = string.format("%s  %s:%d", text, places.short(places.path_of(item) or ""), item.lnum or 0)
      end
      return text
    end), "No symbols found"
  end
end

-- The symbols of the buffer, in the order they are in it: `[Kind] name`.
function M.document_symbols(options)
  options = options or {}
  local method = "textDocument/documentSymbol"
  if not ready(options, method) then
    return
  end
  local origin = places.here()
  local params = { textDocument = vim.lsp.util.make_text_document_params(origin.buf) }
  streamed(show(options, origin), method, params, symbols_of, symbol_rows(false))
end

-- The workspace's symbols matching a query asked for first, as servers list
-- only some of them for no query. Escape on the symbols goes back to the
-- query, as it was; Escape there ends it. Options: query (what the prompt
-- opens with).
function M.workspace_symbols(options)
  options = options or {}
  local method = "workspace/symbol"
  if not ready(options, method) then
    return
  end
  local origin = places.here()
  local function prompt(query)
    places.ask(options, "Symbols:", query, function(typed)
      local shown = show(options, origin, function()
        prompt(typed)
      end)
      streamed(shown, method, { query = typed }, symbols_of, symbol_rows(true))
    end)
  end
  prompt(options.query)
end

local severity_letter = { "E", "W", "I", "H" }

-- Diagnostics, the worst first: of the buffer with { bufnr = 0 }, of every
-- buffer without. Options: bufnr, severity (as vim.diagnostic.get takes it).
function M.diagnostics(options)
  options = options or {}
  if not ready(options) then
    return
  end
  local found = vim.diagnostic.get(options.bufnr, { severity = options.severity })
  if #found == 0 then
    vim.notify("No diagnostics")
    return
  end
  table.sort(found, function(a, b)
    if a.severity ~= b.severity then
      return a.severity < b.severity
    end
    if a.bufnr ~= b.bufnr then
      return a.bufnr < b.bufnr
    end
    return a.lnum < b.lnum
  end)
  local shown = show(options, places.here())
  local items = {}
  for _, diagnostic in ipairs(found) do
    items[#items + 1] = {
      bufnr = diagnostic.bufnr,
      filename = vim.api.nvim_buf_get_name(diagnostic.bufnr),
      lnum = diagnostic.lnum + 1,
      col = diagnostic.col + 1,
      text = diagnostic.message,
      severity = diagnostic.severity,
    }
  end
  shown.rows(rows_of(items, function(item)
    return string.format("%s %s:%d:%d: %s", severity_letter[item.severity] or "?",
      places.short(item.filename), item.lnum, item.col, places.one_line(item.text))
  end))
end

return M
