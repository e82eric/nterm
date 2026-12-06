-- GitHub repositories in an nterm picker: a prompt asks what to search
-- for, GitHub is asked once, and what it finds shows in Repo / Stars /
-- Language / Description columns, which typing narrows. Enter opens a new
-- workspace in the repository's folder under `root`, cloning it there
-- first when it is not there yet.
--
--   -- nterm.lua
--   local github = require("nterm.github")
--   return {
--     pickers = {
--       GitHub = github.search(),
--       ["GitHub repos"] = github.repos { root = "C:/src" },
--     },
--     keys = { { key = "h", mods = "CTRL|ALT", picker = "GitHub" } },
--   }
--
-- GitHub is asked by PowerShell 7 (`pwsh`), with the token in GH_TOKEN or
-- GITHUB_TOKEN when there is one: without one only public repositories are
-- found, and GitHub answers ten searches a minute. The clone is `git
-- clone`, run in the new workspace's shell, where it shows how it goes and
-- can ask for a password. pwsh and git have to be on the PATH.
--
-- A repository is looked for under `root` by its name alone, so a folder
-- there of that name is taken for it whoever's repository it is.
local M = {}

-- How many repositories GitHub is asked for: 100 at most.
M.most = 100

local passed = { "position", "preview_visible", "sort", "initial_query", "keys", "scope" }

local windows = package.config:sub(1, 1) == "\\"

-- Text as part of a URL: only letters, digits and `- . _ ~` as they are.
local function encoded(text)
  return (text:gsub("[^%w%-._~]", function(char)
    return string.format("%%%02X", char:byte())
  end))
end

-- Text as a PowerShell string, and as a POSIX shell's.
local function powershell(text)
  return "'" .. text:gsub("'", "''") .. "'"
end
local function posix(text)
  return "'" .. text:gsub("'", "'\\''") .. "'"
end

-- What pwsh runs to ask GitHub for `query`: a row for each repository, its
-- name, stars, language and description with tabs between. The query is in
-- it encoded, so nothing typed is read as PowerShell.
function M.script(query, most)
  local url = "https://api.github.com/search/repositories?per_page=" .. (most or M.most) .. "&q=" .. encoded(query)
  return table.concat({
    "[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)",
    "$ProgressPreference = 'SilentlyContinue'",
    "$h = @{ Accept = 'application/vnd.github+json' }",
    "$t = $env:GH_TOKEN",
    "if (-not $t) { $t = $env:GITHUB_TOKEN }",
    "if ($t) { $h.Authorization = 'Bearer ' + $t }",
    "(Invoke-RestMethod -Headers $h -Uri '" .. url .. "').items | ForEach-Object { "
      .. "$_.full_name + [char]9 + $_.stargazers_count + [char]9 + $_.language + [char]9 + ($_.description -replace '\\s+', ' ') }",
  }, "; ")
end

-- The prompt. Options: repos (the name the M.repos picker has in
-- `pickers`, "GitHub repos"), most, prompt, placeholder, position, scope.
function M.search(options)
  options = options or {}
  local repos = options.repos or "GitHub repos"
  return {
    type = "Argument",
    prompt = options.prompt or "GitHub:",
    placeholder = options.placeholder or "<text>  Search GitHub's repositories",
    position = options.position,
    scope = options.scope,
    action = function(app, item)
      if item.value:match("^%s*$") then
        return
      end
      app:push_picker(repos, { script = M.script(item.value, options.most) })
    end,
  }
end

-- The owner and name of a row, or nil for one that is not a repository's.
-- Both are only letters, digits and `. _ -`, as GitHub's are: they go into
-- a path and a command.
function M.repository(row)
  local owner, name = row:match("^([%w._-]+)/([%w._-]+)\t")
  if not owner or name == "." or name == ".." then
    return nil
  end
  return owner, name
end

-- Whether there is a folder `path`. Lua has no way to ask but to try: what
-- a clone has in it is opened, and then the folder is renamed to itself.
function M.is_there(path)
  for _, inside in ipairs({ "/.git/HEAD", "/.git" }) do
    local file = io.open(path .. inside, "rb")
    if file then
      file:close()
      return true
    end
  end
  return os.rename(path, path) and true or false
end

-- The command of a shell that clones `url` into `folder` and stays there,
-- or where it was started when the clone fails.
function M.clone(url, folder)
  if windows then
    local script = "git clone " .. powershell(url) .. " " .. powershell(folder)
      .. " && Set-Location -LiteralPath " .. powershell(folder)
    return 'pwsh.exe -NoLogo -NoExit -Command "' .. script .. '"'
  end
  local script = "git clone " .. posix(url) .. " " .. posix(folder) .. " && cd " .. posix(folder)
    .. '; exec "${SHELL:-sh}"'
  return "sh -c " .. posix(script)
end

-- The picker of what was found. Options: root (the folder repositories
-- are under, a whole path; it has to be given), clone (in place of
-- M.clone), layout (the new workspace's), and the fields any picker has,
-- which are passed on as they are: position, preview_visible, sort,
-- initial_query, keys, scope.
function M.repos(options)
  options = options or {}
  local root = assert(options.root, "nterm.github: repos needs root, the folder repositories are under")
  root = root:gsub("[\\/]+$", "")
  local clone = options.clone or M.clone
  local picker = {
    type = "Command",
    args = { "pwsh", "-NoLogo", "-NoProfile", "-NonInteractive", "-Command", "{script}" },
    columns = { "Repo", "Stars", "Language", "Description" },
    sort = "Source",
    preview_visible = false,
    action = function(app, item)
      local owner, name = M.repository(item.value)
      if not owner then
        app:show_toast("GitHub", "Not a repository: " .. item.value, 5000)
        return
      end
      local folder = root .. "/" .. name
      local pane = { cwd = folder }
      if not M.is_there(folder) then
        pane = { cwd = root, command = clone("https://github.com/" .. owner .. "/" .. name .. ".git", folder) }
      end
      app:create_workspace { layout = options.layout, select = true, panes = { pane } }
    end,
  }
  for _, name in ipairs(passed) do
    if options[name] ~= nil then
      picker[name] = options[name]
    end
  end
  return picker
end

return M
