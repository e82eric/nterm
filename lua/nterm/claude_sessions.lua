-- A picker of the Claude Code sessions of this machine, for nterm: Enter
-- goes on with the one chosen in the pane the picker is over, and the
-- picker's list of what can be done with a row (Ctrl+Enter) has the other
-- ways to open it.
--
--   -- nterm-daemon.lua, on the machine the sessions are on
--   local sessions = require("nterm.claude_sessions")
--   return {
--     pickers = {
--       ["Claude sessions"] = sessions.picker(),
--     },
--   }
--
--   -- nterm.lua
--   ["Claude sessions"] = { type = "Daemon", picker = "Claude sessions" },
--
-- The other ways are to resume it in a pane beside this one or in a
-- floating pane, and to fork it, here or in either. They have no keys of
-- their own. A session that still runs is forked and not resumed: two
-- Claudes would write the one session. One runs while the process the hook
-- noted for it does.
--
-- What shows for a row is the end of the session's transcript: what was
-- asked and answered, with the tools an answer used named.
--
-- Here is the pane the picker is over: what goes to its folder and starts
-- Claude is typed at its shell, so it is for a pane at its prompt. A new
-- pane, beside or floating, runs Claude alone, in the session's folder.
--
-- The sessions are those SimpleWindowManager's hook for Claude Code notes
-- in its mailbox, a file each (%LOCALAPPDATA%\swm\mailbox\Agents): a
-- machine without it has none, and the picker is empty there. A session is
-- listed once it has been asked something, the last heard of first.
--
-- Nothing a file says is run. What Claude is started with is the session's
-- name, which is the file's and is looked at, and the folder is one the
-- daemon looks for before it starts anything in it, quoted for the shell
-- where it is typed.
--
-- Options:
--   mailbox   the folder the files are in, in place of SWM's
--   command   what starts Claude, "claude": it is given `--resume <session>`,
--             and `--fork-session` to fork. A new pane runs it as a
--             program, not through a shell: where Claude is a script
--             (claude.cmd), say what runs it, as "cmd.exe /c claude"
--   quote     how a folder is quoted for the shell: nterm.git's for this
--             machine, without one
--   preview   what shows for a row, in place of the end of the session's
--             transcript (M.preview); false for nothing
--   position, preview_visible, initial_query   as any picker has
local git = require("nterm.git")

local M = {}

local windows = package.config:sub(1, 1) == "\\"

-- Where SWM's hook keeps a file for each session, or nil on a machine that
-- says no such place.
function M.mailbox()
  local base = os.getenv("LOCALAPPDATA")
  if not base or base == "" then
    return nil
  end
  return base .. "\\swm\\mailbox\\Agents"
end

local hex = "%x%x%x%x"
local uuid = hex .. hex .. "%-" .. hex .. "%-" .. hex .. "%-" .. hex .. "%-" .. hex .. hex .. hex

-- The session a file of the mailbox is of, by its name, or nil when it is
-- not named as one.
function M.session_of(name)
  if type(name) ~= "string" then
    return nil
  end
  return name:match("^claude%-(" .. uuid .. ")%.json$")
end

-- The folder a session was in, from the line the hook writes for copying,
-- `Set-Location -LiteralPath '<folder>'; claude --resume <session>`, read
-- as what it says and not run. Nil unless it is exactly that, for this
-- session: a `'` of the folder is written twice there, and one alone is
-- the end of the folder, so more follows it than this takes.
function M.folder_of(resume, session)
  if type(resume) ~= "string" or type(session) ~= "string" then
    return nil
  end
  local folder, of = resume:match("^Set%-Location %-LiteralPath '(.*)'; claude %-%-resume (" .. uuid .. ")$")
  if not folder or of ~= session or folder == "" then
    return nil
  end
  if folder:gsub("''", ""):find("'", 1, true) or folder:find("%c") then
    return nil
  end
  return (folder:gsub("''", "'"))
end

-- The most of a file that is read: the hook writes no more.
local MOST = 64 * 1024

-- What the file `name` of the folder `mailbox` says of its session:
-- { session, cwd, title, time, attached }, or nil when it is not a
-- session's, cannot be read, or says no folder.
function M.entry(mailbox, name)
  local session = M.session_of(name)
  if not session then
    return nil
  end
  local file = io.open(mailbox .. (windows and "\\" or "/") .. name, "rb")
  if not file then
    return nil
  end
  local text = file:read(MOST + 1)
  file:close()
  if not text or #text > MOST then
    return nil
  end
  local read, said = pcall(nterm.json_parse, text)
  if not read or type(said) ~= "table" then
    return nil
  end
  local cwd = M.folder_of(said.resume, session)
  if not cwd then
    return nil
  end
  local title = type(said.title) == "string" and said.title or ""
  return {
    session = session,
    cwd = cwd,
    title = title,
    time = type(said.time) == "number" and said.time or 0,
    -- Where the transcript is, as the file says: see `M.preview`.
    log = type(said.log) == "string" and said.log or nil,
    -- The hook leaves its note of Claude's process when Claude is ended
    -- without saying so, as when its window is closed: so the process is
    -- looked for.
    attached = type(said.attached) == "string" and nterm.process_running(said.attached),
  }
end

-- When a session was last heard of, as the rows say it.
local function when(time)
  if time <= 0 then
    return ""
  end
  local said, text = pcall(os.date, "%Y-%m-%d %H:%M", math.floor(time))
  return said and text or ""
end

-- The most of a session's name that a row shows, in characters: the name is
-- what it was last asked, which may be long, and the folder and the time
-- are beside it.
local LONGEST = 60

-- `title` as a row shows it: one line, and no longer than LONGEST.
local function shown(title)
  title = title:gsub("%s+", " ")
  local counted, length = pcall(utf8.len, title)
  if not counted or not length then
    -- Not UTF-8: by bytes.
    return #title > LONGEST and title:sub(1, LONGEST) or title
  end
  if length <= LONGEST then
    return title
  end
  return title:sub(1, utf8.offset(title, LONGEST) - 1) .. "…"
end

-- The rows of the sessions of the folder `mailbox`, the last heard of
-- first. None for a folder that is not there.
function M.rows(mailbox)
  local listed, entries = pcall(preview.directory_items, mailbox)
  if not listed or type(entries) ~= "table" then
    return {}
  end
  local found = {}
  for _, entry in ipairs(entries) do
    local session = not entry.is_directory and M.entry(mailbox, entry.name)
    if session then
      found[#found + 1] = session
    end
  end
  table.sort(found, function(a, b)
    if a.time ~= b.time then
      return a.time > b.time
    end
    return a.session < b.session
  end)
  local rows = {}
  for index, session in ipairs(found) do
    -- A session that was never named shows as the start of its own name.
    local title = session.title ~= "" and shown(session.title) or session.session:sub(1, 8)
    rows[index] = {
      id = session.session,
      text = title .. " " .. session.cwd,
      columns = { title, session.cwd, when(session.time) },
      value = { session = session.session, cwd = session.cwd, log = session.log },
    }
  end
  return rows
end

-- How much of the end of a transcript is read, and the most of it that is
-- shown: a session's may be hundreds of megabytes, and what shows for a
-- row is read as the row is rested on.
local TAIL = 2 * 1024 * 1024
local SHOWN = 512 * 1024

-- The text of what was said in a message of a transcript, and the tools
-- it used: its `content` is the text itself, or a list of parts, of which
-- the text and the tools' names are taken, and not what was thought or
-- what a tool gave back.
local function said_in(content)
  if type(content) == "string" then
    return content, {}
  end
  local texts, tools = {}, {}
  if type(content) == "table" then
    for _, part in ipairs(content) do
      if type(part) == "table" then
        if part.type == "text" and type(part.text) == "string" then
          texts[#texts + 1] = part.text
        elseif part.type == "tool_use" and type(part.name) == "string" then
          tools[#tools + 1] = part.name
        end
      end
    end
  end
  return table.concat(texts, "\n\n"), tools
end

-- The end of the transcript `path`, a file Claude Code keeps of a session
-- with a line of JSON for each thing that happened, as Markdown: what was
-- asked and what was answered, in turn, with the tools an answer used
-- named. Returns its lines. Lines this does not know are passed over, so
-- a transcript written another way shows less, or nothing.
function M.transcript(path)
  local file = io.open(path, "rb")
  if not file then
    return { "The transcript is not there:", "", path }
  end
  local size = file:seek("end") or 0
  local from = math.max(0, size - TAIL)
  file:seek("set", from)
  local read = file:read(TAIL) or ""
  file:close()
  -- From the middle of the file the first line is part of one.
  if from > 0 then
    read = read:match("^[^\n]*\n(.*)$") or ""
  end

  local lines = {}
  local who, tools = nil, {}
  -- The tools used since the last text, on a line: each once, counted.
  local function used()
    if #tools == 0 then
      return
    end
    local counted, order = {}, {}
    for _, tool in ipairs(tools) do
      if not counted[tool] then
        order[#order + 1] = tool
      end
      counted[tool] = (counted[tool] or 0) + 1
    end
    for index, tool in ipairs(order) do
      order[index] = "`" .. tool .. "`" .. (counted[tool] > 1 and (" ×" .. counted[tool]) or "")
    end
    lines[#lines + 1] = "> " .. table.concat(order, " ")
    lines[#lines + 1] = ""
    tools = {}
  end
  local function say(role, text)
    if role ~= who then
      used()
      lines[#lines + 1] = role == "user" and "## You" or "## Claude"
      lines[#lines + 1] = ""
      who = role
    end
    if text ~= "" then
      used()
      for line in (text .. "\n"):gmatch("([^\n]*)\n") do
        lines[#lines + 1] = (line:gsub("\r$", ""))
      end
      lines[#lines + 1] = ""
    end
  end

  for line in read:gmatch("[^\n]+") do
    -- Most lines are neither, and are not read as JSON to find that out.
    local asked = line:find('"type":"user"', 1, true)
    local answered = line:find('"type":"assistant"', 1, true)
    if asked or answered then
      local parsed, entry = pcall(nterm.json_parse, line)
      local message = parsed and type(entry) == "table" and entry.message
      -- An agent Claude started has turns of its own, which are not these.
      if type(message) == "table" and entry.isSidechain ~= true and entry.isMeta ~= true then
        local text, with = said_in(message.content)
        text = text:gsub("^%s+", ""):gsub("%s+$", "")
        if entry.type == "user" and message.role == "user" then
          -- What Claude Code puts in itself is marked up, and is not what
          -- was asked.
          if text ~= "" and text:sub(1, 1) ~= "<" then
            say("user", text)
          end
        elseif entry.type == "assistant" and message.role == "assistant" then
          if text ~= "" or #with > 0 then
            say("assistant", text)
            for _, tool in ipairs(with) do
              tools[#tools + 1] = tool
            end
          end
        end
      end
    end
  end
  used()

  -- No more than is shown: the end of it.
  local kept, first = 0, 1
  for index = #lines, 1, -1 do
    kept = kept + #lines[index] + 1
    if kept > SHOWN then
      first = index + 1
      break
    end
  end
  local shown = {}
  if from > 0 or first > 1 then
    shown[1] = "*What came before this is not shown.*"
    shown[2] = ""
  end
  for index = first, #lines do
    shown[#shown + 1] = lines[index]
  end
  if #lines == 0 then
    shown[#shown + 1] = "Nothing was asked in the part of the transcript that was read."
  end
  -- It ends without the blank line each part is followed by.
  while #shown > 1 and shown[#shown] == "" do
    shown[#shown] = nil
  end
  return shown
end

-- What shows for a row: the end of the session's transcript, where its
-- file says one is. The path is the file's own word, so it is read only
-- when it is a transcript of that session by its name, and it is only read.
function M.preview()
  return {
    type = "Dynamic",
    resolve = function(item)
      local parsed, said = pcall(nterm.json_parse, item.value)
      local session = parsed and type(said) == "table" and M.session_of("claude-" .. tostring(said.session) .. ".json")
      local log = session and said.log
      if type(log) ~= "string" or log:find("%c") or log:match("([^/\\]+)$") ~= session .. ".jsonl" then
        return { type = "Text", text = "This session's file names no transcript.", syntax = "PlainText" }
      end
      local lines = M.transcript(log)
      -- Shown from its end, which is what was last said.
      return { type = "Text", lines = lines, name = "transcript.md", extension = "md", syntax = "Markdown", center_line = #lines }
    end,
  }
end

local passed = { "position", "preview_visible", "initial_query" }

-- The session and the folder a row or what a picker was opened with says,
-- looked at again: they go into a command.
local function chosen(said)
  local session = type(said) == "table" and M.session_of("claude-" .. tostring(said.session) .. ".json")
  local folder = session and (said.folder or said.cwd)
  if not session or type(folder) ~= "string" or folder == "" or folder:find("%c") then
    error("that is not a Claude session", 0)
  end
  return session, folder
end

-- What both pickers do with a session, as `options` have it.
local function opens(options)
  options = options or {}
  local command = options.command or "claude"
  local quote = options.quote or git.quote.default
  local made = {}

  -- Whether the session still runs, as its file says now: it may have
  -- ended, or begun, since the picker listed it.
  function made.running(session)
    local folder = options.mailbox or M.mailbox()
    local now = folder and M.entry(folder, "claude-" .. session .. ".json")
    return now ~= nil and now.attached
  end

  -- Open `session`, which was in `folder`, at `where`: "here", "beside" or
  -- "float". As a fork of it when `fork`.
  function made.open(app, session, folder, where, fork)
    local runs = command .. " --resume " .. session .. (fork and " --fork-session" or "")
    if where == "here" then
      -- Typed at the pane's shell: to the folder, and Claude there.
      local go = windows and ("Set-Location -LiteralPath " .. quote(folder) .. "; ")
        or ("cd -- " .. quote(folder) .. " && ")
      app:send_text(go .. runs .. "\r")
    elseif where == "beside" then
      app:create_pane { command = runs, cwd = folder }
    else
      app:create_floating_pane { command = runs, cwd = folder }
    end
  end

  return made
end

-- The ways a session is opened that the picker lists as what can be done
-- with a row, in their order. Going on with it here is Enter.
local WAYS = {
  { says = "Resume in a pane beside", where = "beside" },
  { says = "Resume in a floating pane", where = "float" },
  { says = "Fork here", where = "here", fork = true },
  { says = "Fork in a pane beside", where = "beside", fork = true },
  { says = "Fork in a floating pane", where = "float", fork = true },
}

function M.picker(options)
  options = options or {}
  local does = opens(options)
  -- Open the session of the row `item` at `where`: see `opens`. False,
  -- and a note saying why, of one that still runs and is not to be forked.
  local function open(app, item, where, fork)
    local session, folder = chosen(nterm.json_parse(item.value))
    if not fork and does.running(session) then
      app:show_toast("Claude sessions", "That session is still running: it can be forked (Ctrl+Enter lists how)")
      return false
    end
    does.open(app, session, folder, where, fork)
    return true
  end
  local made = {
    type = "Items",
    columns = { "Session", "Folder", "When" },
    sort = "SourceOrder",
    items = function(_, emit)
      local folder = options.mailbox or M.mailbox()
      if folder then
        emit(M.rows(folder))
      end
    end,
    action = function(app, item)
      open(app, item, "here", false)
    end,
    keys = {},
  }
  -- What shows for a row is its transcript, unless told otherwise.
  if options.preview ~= false then
    made.preview = options.preview or M.preview()
  end
  for index, way in ipairs(WAYS) do
    made.keys[index] = {
      description = way.says,
      action = function(app, item)
        -- What a key does leaves the picker open: this is to open the
        -- session and be done.
        if open(app, item, way.where, way.fork) then
          app:close_picker()
        end
      end,
    }
  end
  for _, name in ipairs(passed) do
    made[name] = options[name]
  end
  return made
end

return M
