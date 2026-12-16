-- A picker of the Claude Code sessions of this machine, for nterm: Enter
-- forks the one chosen in a new floating pane, and Ctrl+Enter goes on with
-- it there.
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
-- The sessions are those SimpleWindowManager's hook for Claude Code notes
-- in its mailbox, a file each (%LOCALAPPDATA%\swm\mailbox\Agents): a
-- machine without it has none, and the picker is empty there. A session is
-- listed once it has been asked something, the last heard of first.
--
-- Nothing a file says is run. What Claude is started with is the session's
-- name, which is the file's and is looked at, and the folder is one the
-- daemon looks for before it starts anything in it.
--
-- Options:
--   mailbox   the folder the files are in, in place of SWM's
--   command   what starts Claude, "claude": it is given `--resume <session>`,
--             and `--fork-session` to fork. The daemon starts it as a
--             program, not through a shell: where Claude is a script
--             (claude.cmd), say what runs it, as "cmd.exe /c claude"
--   position, preview_visible, initial_query   as any picker has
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
    attached = type(said.attached) == "string" and said.attached ~= "",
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

function M.picker(options)
  options = options or {}
  local command = options.command or "claude"
  local mailbox = options.mailbox

  -- A floating pane that Claude runs in, in the session's folder: with the
  -- session itself, or a fork of it.
  local function open(app, item, fork)
    local chosen = nterm.json_parse(item.value)
    -- The name is given to a command, so it is looked at again here.
    local session = M.session_of("claude-" .. tostring(chosen.session) .. ".json")
    if not session or type(chosen.cwd) ~= "string" then
      error("that row is not a Claude session", 0)
    end
    app:create_floating_pane {
      command = command .. " --resume " .. session .. (fork and " --fork-session" or ""),
      cwd = chosen.cwd,
    }
  end

  local made = {
    type = "Items",
    columns = { "Session", "Folder", "When" },
    sort = "SourceOrder",
    items = function(_, emit)
      local folder = mailbox or M.mailbox()
      if folder then
        emit(M.rows(folder))
      end
    end,
    action = function(app, item)
      open(app, item, true)
    end,
    keys = {
      {
        key = "Enter",
        mods = "CTRL",
        description = "Resume the session itself",
        action = function(app, item)
          -- Two Claudes writing one session is worse than being refused
          -- one that has in truth ended: the file is read again for it.
          local chosen = nterm.json_parse(item.value)
          local folder = mailbox or M.mailbox()
          local now = folder and M.entry(folder, "claude-" .. tostring(chosen.session) .. ".json")
          if now and now.attached then
            app:show_toast("Claude sessions", "That session is still running: Enter forks it")
            return
          end
          open(app, item, false)
          app:close_picker()
        end,
      },
    },
  }
  for _, name in ipairs(passed) do
    made[name] = options[name]
  end
  return made
end

return M
