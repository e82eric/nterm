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
      value = { session = session.session, cwd = session.cwd },
    }
  end
  return rows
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
