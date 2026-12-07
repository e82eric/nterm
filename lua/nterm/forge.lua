-- What the pickers of a forge's repositories have in common, whichever
-- forge it is: see nterm.github and nterm.gitlab, which say what each asks
-- its forge and how a row of the answer is read. A prompt asks what to
-- search for, the forge is asked once by PowerShell 7 (`pwsh`), and Enter on
-- a repository opens a new workspace in its folder under `root`, cloning it
-- there first when it is not there yet.
local M = {}

-- The fields any picker has, which a picker of repositories passes on.
local passed = { "position", "preview_visible", "sort", "initial_query", "keys", "scope" }

local windows = package.config:sub(1, 1) == "\\"

-- Text as part of a URL: only letters, digits and `- . _ ~` as they are.
function M.encoded(text)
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

-- The lines of a script that leave a forge's token in `$t`, or nothing
-- there when there is none: the one Windows Credential Manager keeps as
-- `credential`, when one is named, and else the first of the environment's
-- `variables` that is set. The token is never in the script, which is on
-- pwsh's command line: the script reads it as it runs.
--
-- A credential is read with Get-StoredCredential, of the CredentialManager
-- module:
--   Install-Module CredentialManager -Scope CurrentUser
--   New-StoredCredential -Target NAME -UserName token -Password TOKEN -Persist LocalMachine
-- With one named and no such command the script fails and says so, since
-- going on without the token would only find less with no word of why.
function M.token(credential, variables)
  local lines = { "$t = $null" }
  if credential ~= nil then
    assert(
      type(credential) == "string" and credential:match("^[%w._-]+$"),
      "nterm.forge: a credential is a name of letters, digits and . _ -, not " .. tostring(credential)
    )
    lines[#lines + 1] = "if (-not (Get-Command Get-StoredCredential -ErrorAction SilentlyContinue)) { "
      .. "throw 'There is no Get-StoredCredential to read the credential " .. credential
      .. " with: Install-Module CredentialManager -Scope CurrentUser' }"
    lines[#lines + 1] = "$c = Get-StoredCredential -Target '" .. credential .. "' -ErrorAction SilentlyContinue"
    lines[#lines + 1] = "if ($c) { $t = $c.GetNetworkCredential().Password }"
  end
  for _, variable in ipairs(variables or {}) do
    lines[#lines + 1] = "if (-not $t) { $t = $env:" .. variable .. " }"
  end
  return lines
end

-- A script of pwsh from lists of its lines, which prints what it finds as
-- UTF-8 and shows no progress bar. It has no double quote in it: it is one
-- argument of a command line.
function M.script(...)
  local lines = {
    "[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)",
    "$ProgressPreference = 'SilentlyContinue'",
  }
  for _, more in ipairs({ ... }) do
    for _, line in ipairs(more) do
      lines[#lines + 1] = line
    end
  end
  return table.concat(lines, "; ")
end

-- The prompt of a forge. `forge` says its own: repos (the name its picker
-- of repositories has in `pickers` unless options.repos names another),
-- prompt, placeholder, and script, the pwsh script that asks it for what
-- was typed.
function M.search(options, forge)
  options = options or {}
  local repos = options.repos or forge.repos
  return {
    type = "Argument",
    prompt = options.prompt or forge.prompt,
    placeholder = options.placeholder or forge.placeholder,
    position = options.position,
    scope = options.scope,
    action = function(app, item)
      if item.value:match("^%s*$") then
        return
      end
      app:push_picker(repos, { script = forge.script(item.value) })
    end,
  }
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

-- The picker of what a forge found. Options: root (the folder repositories
-- are under, a whole path; it has to be given), clone (in place of
-- M.clone), layout (the new workspace's), and the fields any picker has,
-- which are passed on as they are. `forge` says its own: module (its
-- name, for what it says of a mistake), title, columns, and repository, a
-- function of a row that gives the name of the repository's folder and the
-- URL it is cloned from, or nothing for a row that is no repository's.
--
-- A repository is looked for under `root` by its name alone, so a folder
-- there of that name is taken for it whoever's repository it is.
function M.repos(options, forge)
  options = options or {}
  local root = assert(options.root, forge.module .. ": repos needs root, the folder repositories are under")
  root = root:gsub("[\\/]+$", "")
  local clone = options.clone or M.clone
  local picker = {
    type = "Command",
    args = { "pwsh", "-NoLogo", "-NoProfile", "-NonInteractive", "-Command", "{script}" },
    columns = forge.columns,
    sort = "Source",
    preview_visible = false,
    action = function(app, item)
      local name, url = forge.repository(item.value)
      if not name then
        app:show_toast(forge.title, "Not a repository: " .. item.value, 5000)
        return
      end
      local folder = root .. "/" .. name
      local pane = { cwd = folder }
      if not M.is_there(folder) then
        pane = { cwd = root, command = clone(url, folder) }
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
