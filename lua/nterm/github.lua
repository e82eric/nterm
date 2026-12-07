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
-- GitHub is asked by PowerShell (Windows' own there, and `pwsh` anywhere
-- else), with a token when there is one:
-- without one only public repositories are found, and GitHub answers ten
-- searches a minute. The token is the one Windows Credential Manager keeps
-- under the name `credential` gives, when it gives one (see nterm.forge
-- for how one is kept), and else the one in GH_TOKEN or GITHUB_TOKEN. The
-- clone is `git clone`, run in the new workspace's shell, where it shows
-- how it goes and can ask for a password, by `pwsh` on Windows. git has
-- to be on the PATH.
--
-- A repository is looked for under `root` by its name alone, so a folder
-- there of that name is taken for it whoever's repository it is.
local forge = require("nterm.forge")

local M = {}

-- How many repositories GitHub is asked for: 100 at most.
M.most = 100

M.is_there = forge.is_there
M.clone = forge.clone

-- What PowerShell runs to ask GitHub for `query`: a row for each repository, its
-- name, stars, language and description with tabs between. The query is in
-- it encoded, so nothing typed is read as PowerShell.
function M.script(query, most, credential)
  local url = "https://api.github.com/search/repositories?per_page=" .. (most or M.most)
    .. "&q=" .. forge.encoded(query)
  return forge.script(forge.token(credential, { "GH_TOKEN", "GITHUB_TOKEN" }), {
    "$h = @{ Accept = 'application/vnd.github+json' }",
    "if ($t) { $h.Authorization = 'Bearer ' + $t }",
  }, forge.asked(url), {
    "$found.items | ForEach-Object { "
      .. "$_.full_name + [char]9 + $_.stargazers_count + [char]9 + $_.language + [char]9 + ($_.description -replace '\\s+', ' ') }",
  })
end

-- The prompt. Options: repos (the name the M.repos picker has in
-- `pickers`, "GitHub repos"), credential, most, prompt, placeholder,
-- position, scope.
function M.search(options)
  options = options or {}
  return forge.search(options, {
    repos = "GitHub repos",
    prompt = "GitHub:",
    placeholder = "<text>  Search GitHub's repositories",
    script = function(query)
      return M.script(query, options.most, options.credential)
    end,
  })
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

-- The picker of what was found. Options: root (the folder repositories
-- are under, a whole path; it has to be given), clone (in place of
-- M.clone), layout (the new workspace's), and the fields any picker has,
-- which are passed on as they are: position, preview_visible, sort,
-- initial_query, keys, scope.
function M.repos(options)
  return forge.repos(options, {
    module = "nterm.github",
    title = "GitHub",
    columns = { "Repo", "Stars", "Language", "Description" },
    repository = function(row)
      local owner, name = M.repository(row)
      if owner then
        return name, "https://github.com/" .. owner .. "/" .. name .. ".git"
      end
    end,
  })
end

return M
