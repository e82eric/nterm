-- GitLab projects in an nterm picker, as nterm.github is for GitHub: a
-- prompt asks what to search for, GitLab is asked once, and what it finds
-- shows in Project / Stars / Description columns, which typing narrows.
-- Enter opens a new workspace in the project's folder under `root`,
-- cloning it there first when it is not there yet.
--
--   -- nterm.lua
--   local gitlab = require("nterm.gitlab")
--   -- The same for both: each takes what is its own.
--   local ours = { host = "https://gitlab.example.com", credential = "nterm-gitlab", root = "C:/src" }
--   return {
--     pickers = {
--       GitLab = gitlab.search(ours),
--       ["GitLab repos"] = gitlab.repos(ours),
--     },
--     workspaces = { actions = { "GitLab" } },
--   }
--
-- `host` is the GitLab's address, "https://gitlab.com" without one. Both
-- pickers have to be given the same.
--
-- GitLab is asked by PowerShell (Windows' own there, and `pwsh` anywhere
-- else), with a token when there is one:
-- without one only public projects are found. A token that only finds
-- projects needs no scope but `read_api`. It is the one Windows Credential
-- Manager keeps under the name `credential` gives, when it gives one, and
-- else the one in GITLAB_TOKEN. One is kept with the CredentialManager
-- module, as the user nterm runs as:
--   Install-Module CredentialManager -Scope CurrentUser
--   New-StoredCredential -Target nterm-gitlab -UserName token -Password TOKEN -Persist LocalMachine
-- Kept there it is in no file as it is and in no program's environment,
-- which a token in GITLAB_TOKEN is in every program's the window starts.
--
-- The clone is `git clone` over https, run in the new workspace's shell,
-- where it shows how it goes and can ask for a password: git has its own
-- way to keep one. git has to be on the PATH, and `pwsh` on Windows, which
-- the clone is run by. With `ssh = true` given to M.repos it is over ssh,
-- from `git@NAME:GROUP/PROJECT.git`, with the key ssh has for that GitLab;
-- the search is over https either way. See M.remote for a GitLab whose ssh
-- is on another port.
--
-- A project is looked for under `root` by its own name alone, the last
-- part of its path, so a folder there of that name is taken for it
-- whichever group's project it is.
local forge = require("nterm.forge")

local M = {}

-- How many projects GitLab is asked for: 100 at most.
M.most = 100

M.is_there = forge.is_there
M.clone = forge.clone

-- The address of a GitLab as it goes into a script and a command:
-- `https://` and a name, with a port if it has one, and nothing after.
function M.address(host)
  host = host or "https://gitlab.com"
  local plain = type(host) == "string" and (host:match("^https://[%w.-]+$") or host:match("^https://[%w.-]+:%d+$"))
  assert(plain, "nterm.gitlab: host is https:// and a name, such as https://gitlab.com, not " .. tostring(host))
  return host
end

-- What PowerShell runs to ask the GitLab at `host` for `query`: a row for each
-- project, its path, stars and description with tabs between, the most
-- starred first. The query is in it encoded, so nothing typed is read as
-- PowerShell. The token goes as a bearer's, which one of a sign-in is and
-- a personal one may be.
function M.script(query, options)
  options = options or {}
  local url = M.address(options.host) .. "/api/v4/projects?simple=true&order_by=star_count&per_page="
    .. (options.most or M.most) .. "&search=" .. forge.encoded(query)
  return forge.script(forge.token(options.credential, { "GITLAB_TOKEN" }), {
    "$h = @{}",
    "if ($t) { $h.Authorization = 'Bearer ' + $t }",
  }, forge.asked(url), {
    "$found | ForEach-Object { "
      .. "$_.path_with_namespace + [char]9 + $_.star_count + [char]9 + ($_.description -replace '\\s+', ' ') }",
  })
end

-- The prompt. Options: host, credential, repos (the name the M.repos
-- picker has in `pickers`, "GitLab repos"), most, prompt, placeholder,
-- position, scope.
function M.search(options)
  options = options or {}
  -- Said wrong, it is said as the configuration is read.
  M.script("", options)
  return forge.search(options, {
    repos = "GitLab repos",
    prompt = "GitLab:",
    placeholder = "<text>  Search GitLab's projects",
    script = function(query)
      return M.script(query, options)
    end,
  })
end

-- What a project's path follows in the URL it is cloned from: the GitLab's
-- address over https, and with `ssh` its address over ssh. `ssh = true` is
-- `git@NAME:`, the name `host` has, which is how a GitLab that listens for
-- ssh where ssh usually is says it. One that listens anywhere else, or as
-- another user, is said whole: `ssh = "ssh://git@gitlab.example.com:2222"`,
-- `ssh://`, a user, a name, and a port if it has one, with nothing after.
function M.remote(host, ssh)
  host = M.address(host)
  if ssh == nil or ssh == false then
    return host .. "/"
  end
  if ssh == true then
    return "git@" .. host:match("^https://([%w.-]+)") .. ":"
  end
  local plain = type(ssh) == "string"
    and (ssh:match("^ssh://[%w._-]+@[%w.-]+$") or ssh:match("^ssh://[%w._-]+@[%w.-]+:%d+$"))
  assert(
    plain,
    "nterm.gitlab: ssh is true, or ssh://, a user and a name, such as ssh://git@gitlab.com:2222, not " .. tostring(ssh)
  )
  return ssh .. "/"
end

-- The path and name of a row's project, or nil for one that is not a
-- project's. A path is a group, any groups inside it, and the project, each
-- only letters, digits and `. _ -`: they go into a path and a command.
function M.repository(row)
  local path = row:match("^([^\t]+)\t")
  if not path or not path:find("/", 1, true) or path:find("//", 1, true) then
    return nil
  end
  local name
  for part in (path .. "/"):gmatch("([^/]*)/") do
    if not part:match("^[%w._-]+$") or part == "." or part == ".." then
      return nil
    end
    name = part
  end
  return path, name
end

-- The picker of what was found. Options: host, ssh (to clone over ssh:
-- see M.remote), root (the folder projects
-- are under, a whole path; it has to be given), clone (in place of
-- M.clone), layout (the new workspace's), and the fields any picker has,
-- which are passed on as they are: position, preview_visible, sort,
-- initial_query, keys, scope.
function M.repos(options)
  -- Said wrong, it is said as the configuration is read.
  local remote = M.remote((options or {}).host, (options or {}).ssh)
  return forge.repos(options, {
    module = "nterm.gitlab",
    title = "GitLab",
    columns = { "Project", "Stars", "Description" },
    repository = function(row)
      local path, name = M.repository(row)
      if path then
        return name, remote .. path .. ".git"
      end
    end,
  })
end

return M
