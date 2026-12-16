-- The pickers the session daemon has on a machine with no nterm-daemon.lua
-- of its own, and the parts to make one's own from. The same file serves
-- Windows and Linux: the daemon runs on the machine the shell is on, so what
-- these look under and what they type is that machine's, PowerShell on
-- Windows and bash on Linux.
--
--   -- ~/nterm-daemon.lua: the defaults, changed and added to
--   local daemon = require("nterm.daemon")
--   local config = daemon.defaults()
--   config.pickers.Sources = daemon.directories {
--     roots = daemon.windows and { "C:\\src" } or { daemon.home .. "/src" },
--     max_depth = 5,
--   }
--   return config
--
-- A window opens one as { type = "Daemon", picker = "Files" } in nterm.lua,
-- and a shell with `npick Files` or
-- `Invoke-NtermPicker -DaemonPicker Files`.
local claude_sessions = require("nterm.claude_sessions")
local completions = require("nterm.completions")
local files = require("nterm.files")
local git = require("nterm.git")
local history = require("nterm.history")
local find = require("nterm.find")
local places = require("nterm.places")
local ripgrep = require("nterm.ripgrep")

local M = {}

-- Whether this machine is Windows, and the account's own folder.
M.windows = package.config:sub(1, 1) == "\\"
M.home = os.getenv(M.windows and "USERPROFILE" or "HOME")

-- How a path is quoted for this machine's shell: see nterm.git.
M.quote = git.quote.default

-- The program a match of Ripgrep is opened in, at its line.
M.editor = "nvim"

local function copy(options)
  local made = {}
  for key, value in pairs(options or {}) do
    made[key] = value
  end
  return made
end

-- What to type to go to the folder `path`, Enter included.
function M.go_to(path)
  if M.windows then
    return "Set-Location -LiteralPath " .. M.quote(path) .. "\r"
  end
  return "cd -- " .. M.quote(path) .. "\r"
end

-- What to type to open `path` at `line` in `editor` (M.editor without one).
function M.edit(path, line, editor)
  return (editor or M.editor) .. " +" .. line .. " " .. M.quote(path) .. "\r"
end

-- files.directories, whose Enter from a window goes to the folder. Opened
-- from a shell, it gives the folder back instead, as any picker does.
function M.directories(options)
  options = copy(options)
  options.position = options.position or "Cursor"
  options.action = options.action or function(app, item)
    app:send_text(M.go_to(item.value))
  end
  return files.directories(options)
end

-- ripgrep.search, whose Enter from a window opens the match at its line in
-- options.editor, or M.editor.
function M.ripgrep(options)
  options = copy(options)
  local editor = options.editor
  options.editor = nil
  if options.preview_visible == nil then
    options.preview_visible = false
  end
  options.action = options.action or function(app, item)
    local path, line = ripgrep.place(item.value)
    if path then
      app:send_text(M.edit(path, line, editor))
    end
  end
  return ripgrep.search(options)
end

-- The default pickers, a new table each time, to change as you like.
-- Options: editor (for Ripgrep).
--
--   Files, Directories  under the folders opened with as `roots` (a JSON
--                       list), or the one the shell is in. Directories goes
--                       to the folder chosen in a window.
--   Near                the files under the shell's folder, four deep, said
--                       from there.
--   Ripgrep             the lines a `pattern` is on under the shell's
--                       folder; opened in the editor at the line.
--   Commits, Git ...    the repository the shell is in: see nterm.git.
--   History,            PowerShell's history and completions, on Windows:
--   Completions         see profile.example.ps1.
--   Claude sessions,    the Claude Code sessions SWM's hook has noted, and the
--   Claude session      ways to open one, on
--                       Windows: see nterm.claude_sessions.
function M.defaults(options)
  options = options or {}
  -- The git pickers of nterm.git, by their names there.
  local pickers = {
    ["Git commits"] = git.commits(),
    ["Git branches"] = git.branches(),
    ["Git status"] = git.status(),
    ["Git cherry-pick"] = git.cherry_pick(),
    ["Git cherry-pick commits"] = git.cherry_pick_commits(),
    ["Git stashes"] = git.stashes(),
    ["Git reflog"] = git.reflog(),
    ["Git file history"] = git.file_history(),
    ["Git file history commits"] = git.file_history_commits(),
    ["Git fixup"] = git.fixups(),
    ["Git tags"] = git.tags(),
  }
  pickers.Commits = pickers["Git commits"]
  pickers.Files = files.files { position = "Cursor" }
  pickers.Directories = M.directories()
  pickers.Near = files.files { max_depth = 4, relative = true, position = "Cursor" }
  pickers.Ripgrep = M.ripgrep { editor = options.editor }
  -- Neovim's pickers, in place of Telescope's (nterm.lsp, nterm.find): the
  -- places it gives, the files under its directory as rg lists them, and
  -- the folders under it. Ripgrep is its grep.
  pickers.Places = places.picker()
  -- A server's symbols, in columns: what each is, its name, and where.
  pickers.Symbols = places.picker { columns = { "Kind", "Name", "Where" } }
  -- A server's places (references, definitions), in columns.
  pickers.Locations = places.picker { columns = { "File", "Line", "Text" } }
  pickers["Project files"] = find.files_picker()
  pickers.Folders = find.directories_picker()
  if M.windows then
    pickers.History = history.powershell { position = "Cursor", preview = history.preview() }
    pickers.Completions = completions.powershell()
    pickers["Claude sessions"] = claude_sessions.picker()
    pickers["Claude session"] = claude_sessions.ways()
  end
  return { pickers = pickers }
end

return M
