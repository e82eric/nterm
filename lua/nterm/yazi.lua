-- yazi in an nterm float beside the pane, for Neovim running in that pane:
-- what is chosen in it (Enter on a file, or on several that are selected) is
-- opened in Neovim once yazi has gone, and the float with it. yazi has to be
-- on the PATH of the machine's session daemon, which runs it.
--
--   -- Neovim's config
--   if vim.env.NTERM_SHARE then vim.opt.rtp:append(vim.env.NTERM_SHARE) end
--   vim.keymap.set("n", "<leader>y", function() require("nterm.yazi").open() end)
--
-- open takes { path = where yazi starts (the buffer's file, or Neovim's
-- directory when it has none), cwd = the folder yazi runs in (Neovim's),
-- program = "yazi", open = function(paths) in place of editing them,
-- fallback = function() called when there is no nterm pane to float beside,
-- or the float could not be opened }.
local M = {}

local windows = vim.fn.has("win32") == 1

-- One argument of the command line the daemon runs.
local function quoted(text)
  if not windows then
    return vim.fn.shellescape(text)
  end
  -- A backslash before the closing quote would take the quote with it.
  return '"' .. text:gsub('"', ""):gsub("(\\+)$", "%1%1") .. '"'
end

-- Edit the first, and list the rest as buffers.
local function edit(paths)
  for at, path in ipairs(paths) do
    vim.cmd((at == 1 and "edit " or "badd ") .. vim.fn.fnameescape(path))
  end
end

-- Open yazi in a float. See the top of this file.
function M.open(options)
  options = options or {}
  local pipe = require("nterm.pipe")
  local function failed(why)
    if options.fallback then
      options.fallback()
    else
      vim.notify("nterm: yazi: " .. why, vim.log.levels.WARN)
    end
  end
  if not pipe.floats() then
    return failed("Neovim is in no nterm pane that can open a float")
  end
  local start = options.path
  if not start then
    local file = vim.api.nvim_buf_get_name(0)
    start = vim.bo.buftype == "" and file ~= "" and vim.uv.fs_stat(file) and file or vim.fn.getcwd()
  end
  -- yazi writes what is chosen here, a path to a line, as it goes.
  local chosen = vim.fn.tempname()
  local command = table.concat({
    options.program or "yazi", quoted(start), "--chooser-file", quoted(chosen),
  }, " ")
  return pipe.float({ command = command, cwd = options.cwd or vim.fn.getcwd() }, function(_, why)
    if why then
      return failed(why)
    end
    local read, lines = pcall(vim.fn.readfile, chosen)
    vim.fn.delete(chosen)
    local paths = {}
    for _, line in ipairs(read and lines or {}) do
      if line ~= "" then
        paths[#paths + 1] = line
      end
    end
    -- Left with nothing chosen: nothing to do.
    if #paths > 0 then
      (options.open or edit)(paths)
    end
  end)
end

return M
