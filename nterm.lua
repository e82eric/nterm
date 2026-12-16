-- Config lookup: --lua-config=PATH, then ~/nterm.lua, then nterm.lua beside
-- the executable. Only the first available file is loaded.
local snippets_path = (os.getenv("USERPROFILE") or os.getenv("HOME")) .. "/.wtd/.wt.json"
local claude = require("nterm.claude")
local snippets = require("nterm.snippets")
return {
  -- Pickers programs in the shells ask the session daemon for (npick,
  -- Invoke-NtermPicker) are shown only when enabled; see docs/picker-pipe.md.
  picker_pipe = {
    enabled = false,
  },
  actions = {
    -- The selection kept in the snippets file; see lua/nterm/snippets.lua.
    SaveSnippet = { label = "Save selection as snippet", action = snippets.save { path = snippets_path } },
  },
  font = {
    -- family = "JetBrains Mono", -- Uncomment and choose an installed font.
    size = 12,
  },
  terminal = {
    scrollback_limit = 100000000, -- Bytes; zero disables scrollback.
    command = "pwsh.exe",
  },
  colors = {
    -- theme = "Gruvbox Dark", -- Uses Ghostty's theme resolution.
  },
  -- floating = {
  --   padding = { top = 15, bottom = 15, left = 10, right = 10 }, -- Percent of terminal area.
  -- },
  builtin_pickers = {
    themes = { position = "Cursor", sort = "Score" },
    command_palette = { scope = "Workspace", position = "Center", preview_visible = false },
    lines = {
      keys = {
        { key = "Enter", mods = "CTRL", description = "Paste selected line", action = function(app, item)
          app:return_to_shell()
          app:paste(item.value)
        end },
      },
    },
    words = {},
    line_break = { preview_visible = false },
  },
  pickers = {
    CodexSuggestions = function(context)
      local cursor_row = context.line_before_cursor
      local input_start = cursor_row:match(".*#()")
      if not input_start then
        error("Codex suggestions: the current prompt does not contain a # marker")
      end
      local current_input = cursor_row:sub(input_start)
      local erase_count = utf8.len(current_input) or #current_input
      local terminal_context = table.concat(context.recent_lines, "\n")
      if terminal_context == "" then
        error("Codex suggestions: no terminal context is available")
      end
      local prompt = table.concat({
        "Generate exactly 10 likely command completions or alternatives.",
        "",
        "In the current cursor row, # marks the beginning of editable input.",
        "Everything before and including # is non-editable prompt text.",
        "Return only the completed editable command.",
        "Never include the prompt or the # marker.",
        "Return one command per line.",
        "Do not number the commands.",
        "Do not use Markdown or code fences.",
        "",
        "Current cursor row:", cursor_row,
        "",
        "Terminal context:", terminal_context,
      }, "\n")
      return {
        type = "Command",
        args = {
          "codex", "exec", "--ephemeral", "--skip-git-repo-check",
          "--color", "never", "--model", "gpt-5.6-luna",
          "--config", 'model_reasoning_effort="none"', prompt,
        },
        position = "Cursor",
        sort = "Source",
        preview_visible = false,
        action = function(app, item)
          app:return_to_shell()
          app:replace_prompt(item.value, erase_count, 0)
        end,
      }
    end,
    files = {
      type = "FileSystem",
      roots = { [[G:\src, C:\src]] },
      files_only = true,
      max_depth = 0, -- Zero means unlimited.
      enter_action = "SendInput",
    },
    PowerShellCompletion = {
      type = "Items",
      action = function(app, item, params)
        local before = math.min(math.max(tonumber(params.replaceBefore) or 0, 0), 4096)
        local after = math.min(math.max(tonumber(params.replaceAfter) or 0, 0), 4096)
        app:send_text(
          string.rep("\b", before) .. string.rep("\x1b[3~", after)
        )
        app:paste(item.value)
      end,
    },
    Ripgrep = {
      type = "Command",
      args = {
        "rg.exe", "--crlf", "--max-columns=500", "--max-columns-preview",
        "--no-messages", "--hidden", "--color=never", "-i", "--vimgrep",
        "--", "{pattern}",
      },
      action = function(app, item, params)
        local path, line = item.value:match("^(.*):(%d+):%d+:")
        if not path then return end
        local length = math.min(math.max(tonumber(params.length) or 0, 0), 4096)
        local cursor = math.min(math.max(tonumber(params.cursor) or length, 0), length)
        local quoted = "'" .. path:gsub("'", "''") .. "'"
        app:send_text(string.rep("\b", cursor) .. string.rep("\x1b[3~", length - cursor))
        app:send_text("nvim +" .. line .. " " .. quoted .. "\r")
      end,
    },
    -- Asks for text, then shows the Ripgrep matches for it as a page on top.
    -- Escape there comes back here, to change the text and search again.
    Grep = {
      type = "Argument",
      prompt = "Grep:",
      placeholder = "<text>  Search the working directory",
      action = function(app, item)
        if item.value == "" then return end
        app:push_picker("Ripgrep", { pattern = item.value })
      end,
    },
    -- Asks for a question, then shows Claude's answer as a page on top, as it
    -- is written. Escape there stops Claude and comes back here. The last
    -- rows of the terminal go with the question, so it can be about them.
    Ask = claude.ask { page = "Answer" },
    Answer = claude.answer(),
    -- Asks what you want done, then shows commands from Claude that do it;
    -- Enter types one at the shell's cursor.
    Suggest = claude.suggest { page = "Suggestions" },
    Suggestions = claude.suggestions(),
    -- The Claude Code sessions of the machine the pane's shell is on: Enter
    -- goes on with one in this pane, and Ctrl+Enter lists the other ways to
    -- open it: in a pane beside or a floating one, or as a fork.
    -- See lua/nterm/claude_sessions.lua.
    ["Claude sessions"] = { type = "Daemon", picker = "Claude sessions" },
    -- The snippets SaveSnippet keeps, filtered by the word before the cursor;
    -- Enter types one in place of that word.
    Snippets = snippets.picker { path = snippets_path },
  },
  keys = {
    { key = "s", mods = "CTRL|SHIFT", action = "SaveSnippet" },
    -- Entries are merged over the defaults by chord; action = "None" removes
    -- a default, and disable_default_keys = true drops them all.
    { key = "n", mods = "CTRL|SHIFT", action = "NewWindow" },
    { key = "e", mods = "CTRL|SHIFT", action = "ToggleFloatingPane" },
    { key = "w", mods = "CTRL|SHIFT", action = "ClosePane" },
    { key = "/", mods = "CTRL|SHIFT", action = "OpenSearch" },
    { key = "m", mods = "CTRL|SHIFT", action = "EnterCopyMode" },
    { key = "Space", mods = "ALT", action = "OpenQuickSelect" },
    { key = "ArrowUp", mods = "CTRL|SHIFT", action = "PreviousCommand" },
    { key = "ArrowDown", mods = "CTRL|SHIFT", action = "NextCommand" },
    { key = "ArrowUp", mods = "CTRL", action = "ScrollLineUp" },
    { key = "ArrowDown", mods = "CTRL", action = "ScrollLineDown" },
    -- On macOS you can also bind { key = "f", mods = "CMD", action = "OpenSearch" }.
    { key = "Space", mods = "CTRL|SHIFT", builtin_picker = "command_palette" },
    { key = "f", mods = "CTRL|SHIFT", builtin_picker = "lines" },
    { key = "p", mods = "CTRL|SHIFT", builtin_picker = "words" },
    { key = "o", mods = "CTRL|SHIFT", picker = "files" },
    { key = "k", mods = "CTRL|SHIFT", picker = "CodexSuggestions" },
    { key = "j", mods = "CTRL|SHIFT", picker = "Grep" },
    { key = "a", mods = "CTRL|SHIFT", picker = "Ask" },
    { key = "u", mods = "CTRL|SHIFT", picker = "Suggest" },
    { key = "b", mods = "CTRL|SHIFT", picker = "Snippets" },
  },
}
