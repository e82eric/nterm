-- Neovim's way to open the daemon's pickers (docs/picker-pipe.md), for
-- Neovim running in an nterm pane. On Windows it speaks to the session
-- daemon's pipe itself, so no program is started for a picker (npick's
-- start, and what scans it, are left out); elsewhere it runs npick.
--
--   local pipe = require("nterm.pipe")
--   local request = pipe.open("Places", { cwd = vim.fn.getcwd() }, { rows = true }, function(value, why, code)
--     -- value: what was chosen; or why = true: cancelled; or why: what went
--     -- wrong, and code: the daemon's code for it (refused, no_window, ...)
--   end)
--   request.rows({ { text = "shown", value = "returned", description = "for the preview" } })
--   -- or { text = ..., value = ..., asks = true }: see M.open's options.preview
--   request.close() -- leave: the picker ends, and the function is not called
--
--   -- A float beside the pane, which goes when what it runs has ended.
--   pipe.float({ command = "lazygit", cwd = vim.fn.getcwd() }, function(code, why) end)
--
-- On Windows the pipe is opened as npick opens it: the daemon may learn who
-- is asking and nothing more (SECURITY_IDENTIFICATION), and the process
-- serving the pipe must be of this account, at this integrity and
-- elevation, before anything is sent to it.
local M = {}

-- npick's path, for where the pipe is not spoken here: named, beside the
-- pane's daemon, or on the PATH.
M.program = nil

local windows = vim.fn.has("win32") == 1

local function npick_program()
  if M.program then
    return M.program
  end
  local daemon = vim.env.NTERM_DAEMON_PROGRAM
  if daemon then
    local beside = vim.fn.fnamemodify(daemon, ":h") .. "/npick" .. (windows and ".exe" or "")
    if vim.uv.fs_stat(beside) then
      return beside
    end
  end
  if vim.fn.executable("npick") == 1 then
    return "npick"
  end
end

-- Whether Neovim is in an nterm pane whose daemon it can reach.
function M.available()
  if not (vim.env.NTERM_DAEMON_PIPE and tonumber(vim.env.NTERM_PANE)) then
    return false
  end
  return windows or npick_program() ~= nil
end

-- The most one message may hold, and what a batch of rows is kept under.
local MAX_FRAME = 1024 * 1024
local MAX_BATCH_BYTES = MAX_FRAME / 4
local MAX_BATCH_ITEMS = 1024
-- An `items` message beside its rows.
local ENVELOPE = 96
local REQUEST_ID = "nvim"

local KIND_CONTROL = 0
local KIND_SHELL = 5

local function u32(n)
  return string.char(n % 256, math.floor(n / 256) % 256, math.floor(n / 65536) % 256, math.floor(n / 16777216) % 256)
end

local function read_u32(s, at)
  local a, b, c, d = s:byte(at, at + 3)
  return a + b * 256 + c * 65536 + d * 16777216
end

-- A frame as it travels: its length, its kind, its number (all but a
-- control message), what it carries.
local function frame(kind, number, payload)
  local head = string.char(kind) .. (number and u32(number) or "")
  return u32(#head + #payload) .. head .. payload
end

-- The rows in lots, each well inside one message. A row too large for one
-- message on its own is left out.
local function batches(rows)
  local made, batch, bytes = {}, {}, ENVELOPE
  for id, row in ipairs(rows) do
    local encoded = vim.json.encode({
      id = tostring(id), text = row.text, value = row.value, description = row.description,
      asks = row.asks and true or nil, columns = row.columns,
    })
    local size = #encoded + 1
    if ENVELOPE + size <= MAX_FRAME then
      if #batch > 0 and (bytes + size > MAX_BATCH_BYTES or #batch >= MAX_BATCH_ITEMS) then
        made[#made + 1] = batch
        batch, bytes = {}, ENVELOPE
      end
      batch[#batch + 1] = encoded
      bytes = bytes + size
    end
  end
  if #batch > 0 then
    made[#made + 1] = batch
  end
  return made
end
M._batches = batches
M._frame = frame

-- Windows: the pipe opened and its server checked with the API, then given
-- to libuv to read and write without blocking.
local win = {}

function win.load()
  if win.kernel32 then
    return true
  end
  local ffi = require("ffi")
  -- One at a time, so one another plugin declared already is no matter.
  for _, declaration in ipairs({
    "void* CreateFileW(const uint16_t*, uint32_t, uint32_t, void*, uint32_t, uint32_t, void*);",
    "int WaitNamedPipeW(const uint16_t*, uint32_t);",
    "int GetNamedPipeServerProcessId(void*, uint32_t*);",
    "int CloseHandle(void*);",
    "uint32_t GetLastError(void);",
    "void* GetCurrentProcess(void);",
    "void* OpenProcess(uint32_t, int, uint32_t);",
    "uint32_t WaitForSingleObject(void*, uint32_t);",
    "int MultiByteToWideChar(uint32_t, uint32_t, const char*, int, uint16_t*, int);",
    "int OpenProcessToken(void*, uint32_t, void**);",
    "int GetTokenInformation(void*, int, void*, uint32_t, uint32_t*);",
    "int IsTokenRestricted(void*);",
    "int EqualSid(void*, void*);",
    "uint8_t* GetSidSubAuthorityCount(void*);",
    "uint32_t* GetSidSubAuthority(void*, uint32_t);",
    "int _open_osfhandle(intptr_t, int);",
  }) do
    pcall(ffi.cdef, declaration)
  end
  win.ffi = ffi
  win.kernel32 = ffi.C
  win.advapi32 = ffi.load("advapi32")
  return true
end

local function wide(text)
  local ffi = win.ffi
  local count = win.kernel32.MultiByteToWideChar(65001, 0, text, -1, nil, 0)
  local buffer = ffi.new("uint16_t[?]", count)
  win.kernel32.MultiByteToWideChar(65001, 0, text, -1, buffer, count)
  return buffer
end

local TOKEN_QUERY = 0x0008
local TOKEN_USER, TOKEN_ELEVATION, TOKEN_INTEGRITY_LEVEL, TOKEN_IS_APP_CONTAINER = 1, 20, 25, 29

local function token_data(token, class)
  local ffi = win.ffi
  local size = ffi.new("uint32_t[1]")
  win.advapi32.GetTokenInformation(token, class, nil, 0, size)
  if size[0] == 0 then
    return nil
  end
  local buffer = ffi.new("uint8_t[?]", size[0])
  if win.advapi32.GetTokenInformation(token, class, buffer, size[0], size) == 0 then
    return nil
  end
  return buffer
end

-- Who a process is: its account, integrity and elevation, as npick reads
-- them (nterm_session::identity).
local function identity(process)
  local ffi = win.ffi
  local token = ffi.new("void*[1]")
  if win.advapi32.OpenProcessToken(process, TOKEN_QUERY, token) == 0 then
    return nil, "unable to inspect its token"
  end
  token = token[0]
  local function read()
    if win.advapi32.IsTokenRestricted(token) ~= 0 then
      return nil, "restricted tokens are not supported"
    end
    local container = token_data(token, TOKEN_IS_APP_CONTAINER)
    if not container or ffi.cast("uint32_t*", container)[0] ~= 0 then
      return nil, "AppContainer tokens are not supported"
    end
    local user = token_data(token, TOKEN_USER)
    local elevation = token_data(token, TOKEN_ELEVATION)
    local label = token_data(token, TOKEN_INTEGRITY_LEVEL)
    if not (user and elevation and label) then
      return nil, "unable to read its token"
    end
    local integrity_sid = ffi.cast("void**", label)[0]
    local count = win.advapi32.GetSidSubAuthorityCount(integrity_sid)[0]
    if count == 0 then
      return nil, "invalid integrity SID"
    end
    return {
      -- The buffer is kept with the SID that points into it.
      user = user,
      sid = ffi.cast("void**", user)[0],
      elevated = ffi.cast("uint32_t*", elevation)[0] ~= 0,
      integrity = win.advapi32.GetSidSubAuthority(integrity_sid, count - 1)[0],
    }
  end
  local found, why = read()
  win.kernel32.CloseHandle(token)
  return found, why
end

local PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
local SYNCHRONIZE = 0x00100000
local WAIT_TIMEOUT = 258

-- Whether the process serving the pipe is this account, at this integrity
-- and elevation.
local function check_server(handle)
  local ffi = win.ffi
  local pid = ffi.new("uint32_t[1]")
  if win.kernel32.GetNamedPipeServerProcessId(handle, pid) == 0 then
    return false, "the daemon process is unknown"
  end
  local own, why = identity(win.kernel32.GetCurrentProcess())
  if not own then
    return false, "this process: " .. why
  end
  local process = win.kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION + SYNCHRONIZE, 0, pid[0])
  if process == nil then
    return false, "unable to open the daemon process"
  end
  local theirs
  if win.kernel32.WaitForSingleObject(process, 0) ~= WAIT_TIMEOUT then
    why = "the daemon process has exited"
  else
    theirs, why = identity(process)
  end
  win.kernel32.CloseHandle(process)
  if not theirs then
    return false, "the daemon process: " .. why
  end
  if win.advapi32.EqualSid(own.sid, theirs.sid) == 0
    or own.integrity ~= theirs.integrity or own.elevated ~= theirs.elevated then
    return false, "the pipe is served by a process with another security context"
  end
  return true
end

-- Read, write, and nothing that would let this side serve the pipe.
local CLIENT_ACCESS = 0x00120083
local OPEN_EXISTING = 3
-- Overlapped, and the daemon may learn who is asking and nothing more:
-- FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION.
local CLIENT_FLAGS = 0x40000000 + 0x00100000 + 0x00010000
local ERROR_PIPE_BUSY = 231

-- The pipe, open and checked, as a libuv pipe; or nil and why not.
function win.connect(name)
  local loaded, failed = pcall(win.load)
  if not loaded then
    return nil, "unable to load the Windows API: " .. tostring(failed)
  end
  local ffi = win.ffi
  local path = wide(name)
  local invalid = ffi.cast("void*", -1)
  local handle
  local deadline = vim.uv.hrtime() + 2e9
  while true do
    handle = win.kernel32.CreateFileW(path, CLIENT_ACCESS, 0, nil, OPEN_EXISTING, CLIENT_FLAGS, nil)
    if handle ~= invalid then
      break
    end
    local error = win.kernel32.GetLastError()
    -- Every instance taken for the moment a client is being admitted.
    if error ~= ERROR_PIPE_BUSY or vim.uv.hrtime() >= deadline then
      return nil, "unable to reach the session daemon (Windows error " .. error .. ")"
    end
    win.kernel32.WaitNamedPipeW(path, 250)
  end
  local trusted, why = check_server(handle)
  if not trusted then
    win.kernel32.CloseHandle(handle)
    return nil, why
  end
  local fd = win.kernel32._open_osfhandle(ffi.cast("intptr_t", handle), 0)
  if fd < 0 then
    win.kernel32.CloseHandle(handle)
    return nil, "unable to give the pipe to libuv"
  end
  local pipe = vim.uv.new_pipe(false)
  local opened, said = pipe:open(fd)
  if not opened then
    -- Closing the libuv pipe closes the descriptor, and so the handle.
    pipe:close()
    return nil, "unable to open the pipe: " .. tostring(said)
  end
  return pipe
end
M._connect = function(name)
  return win.connect(name)
end

-- The daemon's pipe, open for a program of this pane that wants a picker or
-- a float; or nil and why not. What the daemon says is given to `said`,
-- each message as it comes, on Neovim's loop, until `over()`; `finish(nil,
-- why)` is called when it refuses, says what cannot be read, or goes.
local function converse(said, finish, over)
  local pipe, reason = win.connect(vim.env.NTERM_DAEMON_PIPE)
  if not pipe then
    return nil, reason
  end
  local buffer = ""
  local function received(data)
    buffer = buffer .. data
    while #buffer >= 4 do
      local length = read_u32(buffer, 1)
      if #buffer < 4 + length then
        return
      end
      local body = buffer:sub(5, 4 + length)
      buffer = buffer:sub(5 + length)
      local kind = body:byte(1)
      local decoded, message
      if kind == KIND_CONTROL then
        decoded, message = pcall(vim.json.decode, body:sub(2))
        if decoded and message.type == "error" then
          finish(nil, message.message or "refused by the session daemon")
          return
        end
      elseif kind == KIND_SHELL then
        decoded, message = pcall(vim.json.decode, body:sub(6))
        if not decoded then
          finish(nil, "invalid message from the session daemon")
          return
        end
        said(message)
        if over() then
          return
        end
      end
    end
  end
  pipe:read_start(function(failed, data)
    vim.schedule(function()
      if over() then
        return
      end
      if failed or not data then
        finish(nil, "the session daemon closed the connection")
      else
        received(data)
      end
    end)
  end)
  pipe:write(frame(KIND_CONTROL, nil, vim.json.encode({ type = "pick", pane = tonumber(vim.env.NTERM_PANE) })))
  return pipe
end

-- Open a picker by speaking to the pipe. See M.open.
local function open_direct(picker, params, options, on_end)
  local request = {}
  local over = false
  local pending -- rows given, not yet all sent
  local takes, sent_end = nil, false
  local next_batch, in_flight, sequence = 1, false, 0
  local given -- the rows, by the place each has among them: its id
  local pipe
  -- One the daemon kept, shown again: it has the rows, and these are the
  -- same ones, to say what shows for those that ask.
  local resume = options.resume
  if resume then
    given = resume.rows
  end

  local function finish(value, why, code, query, kept)
    if over then
      return
    end
    over = true
    if pipe and not pipe:is_closing() then
      pipe:close()
    end
    on_end(value, why, code, query, kept)
  end

  local function send(message)
    pipe:write(frame(KIND_SHELL, 0, vim.json.encode(message)))
  end

  -- One lot at a time, each answered before the next.
  local function pump()
    if over or in_flight or not takes or not pending or sent_end then
      return
    end
    local batch = pending[next_batch]
    if batch then
      next_batch = next_batch + 1
      pipe:write(frame(KIND_SHELL, 0, string.format(
        '{"type":"items","request_id":"%s","sequence":%d,"items":[%s]}',
        REQUEST_ID, sequence, table.concat(batch, ","))))
      sequence = sequence + 1
    else
      send({ type = "end_items", request_id = REQUEST_ID, last_sequence = sequence > 0 and sequence - 1 or vim.NIL })
      sent_end = true
    end
    in_flight = true
  end

  -- The daemon asks what shows for a row that `asks`: options.preview says,
  -- when it can, by calling what it is given. Once: the daemon passes on
  -- only the answer to the row last rested on, so one that comes late for
  -- a row left is no matter.
  local function previewing(number, row)
    local answered = false
    local function answer(shows)
      if over or answered then
        return
      end
      answered = true
      shows = shows or {}
      local told = { type = "previewed", request_id = REQUEST_ID, preview = number }
      if shows.error then
        told.error = tostring(shows.error)
      else
        told.text = shows.text or (shows.lines and table.concat(shows.lines, "\n")) or ""
        told.name, told.extension, told.line = shows.name, shows.extension, shows.line
        told.syntax = shows.syntax or (shows.extension and "Auto" or "PlainText")
      end
      local encoded = vim.json.encode(told)
      if #encoded + ENVELOPE > MAX_FRAME then
        told = { type = "previewed", request_id = REQUEST_ID, preview = number, error = "It is too long to show" }
        encoded = vim.json.encode(told)
      end
      pipe:write(frame(KIND_SHELL, 0, encoded))
    end
    if not (options.preview and row) then
      answer()
      return
    end
    local ran, why = pcall(options.preview, row, answer)
    if not ran then
      answer({ error = tostring(why) })
    end
  end

  local function said(message)
    local kind = message.type
    if kind == "opened" then
      takes = message.rows == true
      pump()
    elseif kind == "ack" or kind == "input_complete" then
      in_flight = false
      pump()
    elseif kind == "preview" then
      previewing(message.preview, given and given[tonumber(message.id)])
    elseif kind == "result" then
      -- What the daemon keeps it as, to be shown again, if it keeps it.
      local kept = type(message.kept) == "number" and message.kept or nil
      local query = type(message.query) == "string" and message.query or nil
      if message.status == "accepted" then
        local chosen = message.selected and message.selected[1]
        local value = chosen and chosen.value
        finish(type(value) == "string" and value or vim.json.encode(value), nil, nil, query, kept)
      elseif message.status == "cancelled" then
        finish(nil, true, nil, query, kept)
      else
        finish(nil, message.message or "the session daemon reported an error", message.code)
      end
    end
  end

  local reason
  pipe, reason = converse(said, finish, function()
    return over
  end)
  if not pipe then
    vim.schedule(function()
      finish(nil, reason)
    end)
    function request.rows() end
    function request.close()
      over = true
    end
    return request
  end
  send({ type = "open", request_id = REQUEST_ID, picker = picker, params = params, resume = resume and resume.id or nil })

  function request.rows(rows)
    if over or pending or resume then
      return
    end
    given = rows
    pending = batches(rows)
    pump()
  end
  function request.close()
    if over then
      return
    end
    over = true
    -- Leaving ends the picker.
    if not pipe:is_closing() then
      pipe:close()
    end
  end
  return request
end

-- Open a picker by running npick. See M.open.
local function open_npick(picker, params, options, on_end)
  local request = {}
  local over = false
  local command = { npick_program() }
  if options.rows then
    command[#command + 1] = "--json"
  end
  command[#command + 1] = picker
  for key, value in pairs(params) do
    command[#command + 1] = key .. "=" .. value
  end
  local function finish(value, why, code)
    if not over then
      over = true
      on_end(value, why, code)
    end
  end
  local started, process = pcall(vim.system, command, { stdin = options.rows or nil, text = true }, function(ended)
    vim.schedule(function()
      if ended.code == 0 then
        finish(((ended.stdout or ""):gsub("\r?\n$", "")))
      elseif ended.code == 130 then
        finish(nil, true)
      else
        local why = vim.trim(ended.stderr or ""):gsub("^npick: ", "")
        local code = why:match("%((%w+)%)$")
        finish(nil, why ~= "" and why or ("npick exited " .. ended.code), code)
      end
    end)
  end)
  if not started then
    vim.schedule(function()
      finish(nil, tostring(process))
    end)
    process = nil
  end
  function request.rows(rows)
    if over or not process then
      return
    end
    local lines = {}
    for _, row in ipairs(rows) do
      -- npick gives the daemon each line's text and value: no description.
      lines[#lines + 1] = vim.json.encode({ text = row.text, value = row.value })
    end
    -- npick may have ended (Escape) before its exit is seen here.
    pcall(process.write, process, lines)
    pcall(process.write, process, nil)
  end
  function request.close()
    if over then
      return
    end
    over = true
    if process then
      pcall(process.kill, process, 15)
    end
  end
  return request
end

-- Open the daemon's picker `picker` with `params` (strings). With
-- options.rows, it takes rows, given with request.rows(list) once, all at
-- once; until then it shows that it is loading. A row with `asks = true` is
-- one Neovim says what shows for, where the picker has previews and the
-- pipe is spoken here: options.preview(row, answer) is called when it is
-- rested on, and calls answer when it can, with { text | lines, name,
-- extension, syntax, line } (line: the one shown in the middle, marked),
-- or { error = why }. on_end is called on
-- Neovim's loop, once, unless request.close() comes first: with the value
-- chosen, or nil and true when cancelled, or nil, why, and the daemon's
-- code when it failed. Where the pipe is spoken here it is told, fourth,
-- what was typed, and fifth, what the daemon keeps the picker as, if it
-- keeps it: one of rows that had all of them when it ended. With
-- options.resume = { id = that, rows = the rows it was given } the daemon
-- shows that one again as it was left, and is given no rows; it fails
-- with the code `not_kept` if the daemon has it no more.
function M.open(picker, params, options, on_end)
  options = options or {}
  -- An object for the daemon even with nothing in it: `{}` would be a list.
  local strings = vim.empty_dict()
  for key, value in pairs(params or {}) do
    strings[key] = tostring(value)
  end
  if windows then
    return open_direct(picker, strings, options, on_end)
  end
  return open_npick(picker, strings, options, on_end)
end

-- Whether a float can be asked for: in an nterm pane, and where the pipe is
-- spoken here. npick asks for pickers only.
function M.floats()
  return windows and M.available()
end

-- Open a float beside this pane that runs `options.command` (a command
-- line; the daemon's shell when there is none) in `options.cwd` (a whole
-- path; where this pane's shell is when there is none). The float goes when
-- what it runs has ended, and on_end is called on Neovim's loop, once,
-- unless request.close() comes first: with the code it ended with (nil if
-- the daemon did not learn it), or nil, why, and the daemon's code when the
-- float could not be opened or the daemon went. request.close() ends what
-- the float runs.
function M.float(options, on_end)
  options = options or {}
  local request = {}
  local over = false
  local pipe
  local function finish(...)
    if over then
      return
    end
    over = true
    if pipe and not pipe:is_closing() then
      pipe:close()
    end
    on_end(...)
  end
  function request.close()
    if over then
      return
    end
    over = true
    -- Leaving ends what the float runs.
    if pipe and not pipe:is_closing() then
      pipe:close()
    end
  end
  local reason
  if not M.floats() then
    reason = "a float cannot be asked for here"
  else
    pipe, reason = converse(function(message)
      if message.type ~= "result" then
        return
      end
      if message.status == "exited" then
        local code = message.code
        finish(type(code) == "number" and code or nil)
      else
        finish(nil, message.message or "the session daemon reported an error", message.code)
      end
    end, finish, function()
      return over
    end)
  end
  if not pipe then
    vim.schedule(function()
      finish(nil, reason)
    end)
    return request
  end
  pipe:write(frame(KIND_SHELL, 0, vim.json.encode({
    type = "float", request_id = REQUEST_ID, command = options.command, cwd = options.cwd,
  })))
  return request
end

return M
