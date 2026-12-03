-- Config lookup: --lua-config=PATH, then ~/nterm.lua, then nterm.lua beside
-- the executable. Only the first available file is loaded.
local snippets_path = (os.getenv("USERPROFILE") or os.getenv("HOME")) .. "/.wtd/.wt.json"

local git = require("nterm.git")
-- PowerShell prompt, e.g. "PS C:\src\ghostty2> ".
local git_prompt = "^PS [^>]*> "

local config = {
  font = {
    size = 12,
  },
  picker_pipe = {
    enabled = true,
  },
  actions = {
    SaveSnippet = {
      label = "Save selection as snippet",
      action = function(app)
        local selection = app:get_selection_text()
        if selection == "" then
          app:show_toast("Save snippet", "Select some text first.", 3000)
          return
        end
        local file, read_error = io.open(snippets_path, "rb")
        if not file then
          app:show_toast("Could not save snippet", "Unable to read snippets file: " .. tostring(read_error), 5000)
          return
        end
        local content = file:read("*a")
        file:close()
        local parsed, data = pcall(nterm.json_parse, content)
        if not parsed or type(data) ~= "table" then
          app:show_toast("Could not save snippet", "Unable to parse snippets JSON: " .. tostring(data), 5000)
          return
        end
        if type(data.snippets) ~= "table" then data.snippets = {} end
        table.insert(data.snippets, { input = selection })
        local encoded, json = pcall(nterm.json_encode_pretty, data)
        if not encoded then
          app:show_toast("Could not save snippet", "Unable to encode snippets JSON: " .. tostring(json), 5000)
          return
        end
        local output, open_error = io.open(snippets_path, "wb")
        if not output then
          app:show_toast("Could not save snippet", "Unable to write snippets file: " .. tostring(open_error), 5000)
          return
        end
        local saved, save_error = output:write(json .. "\n")
        output:close()
        if not saved then
          app:show_toast("Could not save snippet", "Unable to write snippets file: " .. tostring(save_error), 5000)
          return
        end
        app:show_toast("Snippet saved", selection, 2000)
      end,
    },
  },
  terminal = {
    scrollback_limit = 100000000, -- Bytes; zero disables scrollback.
    command = "pwsh.exe",
  },
  theme_colors = {
    ["Gruvbox Dark"] = {
      accent = "#FABD2F",
      panel_background = "#1d2021",
      picker_match_highlight = "#fb4934",
      match_highlight = "#d65d0e",
      search_match_background = "#665c54",
      search_match_text = "#ebdbb2",
      selection_background = "#3d3937",
      selection_text = "#ebdbb2",
      yank_background = "#fe8019",
    },
  },
  colors = {
    ui = {
    },
    theme = "Gruvbox Dark",
  },
  floating = {
    padding = { top = 10, bottom = 10, left = 10, right = 10 },
  },
  builtin_pickers = {
    themes = {
      position = "Cursor",
      sort = "Score",
    },
    command_palette = {
      scope = "Workspace",
      position = "Bottom",
      preview_visible = false,
    },
    lines = {
      position = "FullPane",
      enter_action = "Navigate",
      preview = { type = "Scrollback", rows = 12 },
      keys = {
        {
          key = "Enter",
          mods = "CTRL",
          description = "Send selection to terminal",
          action = function(app, item)
            app:close_picker()
            app:paste(item.value)
          end,
        },
      },
    },
    words = function(context)
      local line = context.line_before_cursor
      local before = line:match("([%w_./\\%-]+)$") or ""

      return {
        preview_visible = true,
        initial_query = before,
        enter_action = "SendInput",
        unique = true,
        position = "Cursor",
        preview_visible = false,
        preview = { type = "Scrollback", rows = 12 },
        action = before ~= "" and function(app, item)
          app:replace_prompt(item.value, utf8.len(before) or 0, 0)
        end or nil,
      }
    end,

    line_break = {
      preview_visible = false,
    },
  },
  pickers = {
    CodexSuggestions = function(context)
      local cursor_row = context.line_before_cursor
      local input_start = cursor_row:match(".*#()")
      if not input_start then
        error("Codex suggestions: the current prompt does not contain a # marker")
      end
      local current_input = cursor_row:sub(input_start)
      local erase_count = (utf8.len(current_input) or #current_input) + 1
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
    "claude", "--print",
    "--model", "claude-haiku-5-5",
    "--output-format", "text",
    "--tools", "",
    "--no-session-persistence", prompt,
  },
        position = "Cursor",
        sort = "SourceOrder",
        preview_visible = false,
        action = function(app, item)
          app:replace_prompt(item.value, erase_count, 0)
        end,
      }
    end,
    command_history = {
      type = "Scrollback",
      regex = [[(?m)^(?:PS [^>\r\n]*>|\d+:\d+>|›)\s*(.+)$]],
      enter_action = "Navigate",
      preview = { type = "Scrollback", rows = 12 },
      preview_visible = false,
    },
    ["Git commits"] = git.commits(),
    ["Git branches"] = git.branches({ prompt = git_prompt, require_clean = true }),
    ["Git status"] = git.status({ prompt = git_prompt }),
    ["Git cherry-pick"] = git.cherry_pick({ prompt = git_prompt }),
    ["Git cherry-pick commits"] = git.cherry_pick_commits({ prompt = git_prompt }),
    ["Git stashes"] = git.stashes({ prompt = git_prompt }),
    ["Git reflog"] = git.reflog(),
    ["Git file history"] = git.file_history({ prompt = git_prompt }),
    ["Git file history commits"] = git.file_history_commits(),
    ["Git fixup"] = git.fixups({ prompt = git_prompt }),
    ["Git tags"] = git.tags({ prompt = git_prompt }),
    Snippets = function(context)
      local input = context.line_before_cursor:match("^PS [^>]*>%s?(.*)$")
        or context.line_before_cursor
      local word = input:match("(%S+)$") or ""
      return {
        type = "Items",
        initial_query = word,
        position = "Cursor",
        items = function()
          local home = os.getenv("USERPROFILE") or os.getenv("HOME")
          local file = assert(io.open(home .. "/.wtd/.wt.json", "rb"))
          local content = file:read("*a")
          file:close()
          local data = nterm.json_parse(content)
          local items = {}
          for _, snippet in ipairs(data.snippets or {}) do
            if type(snippet.input) == "string" then
              items[#items + 1] = { text = snippet.input, value = snippet.input }
            end
          end
          return items
        end,
        action = function(app, item)
          app:replace_prompt(item.value, utf8.len(word) or 0, 0)
        end,
      }
    end,
  },
  keys = {
    { key = "s", mods = "CTRL|SHIFT", action = "SaveSnippet" },
    { key = "a", mods = "CTRL|SHIFT", picker = "CodexSuggestions" },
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
    { key = "b", mods = "CTRL|SHIFT", picker = "Snippets" },
    { key = "f", mods = "CTRL|SHIFT", builtin_picker = "lines" },
    { key = ".", mods = "CTRL|SHIFT", builtin_picker = "words" },
    { key = "p", mods = "CTRL|SHIFT", builtin_picker = "command_palette" },
    { key = "z", mods = "CTRL|SHIFT", picker = "command_history" },
    { key = "g", mods = "CTRL|ALT", picker = "Git commits" },
    { key = "b", mods = "CTRL|ALT", picker = "Git branches" },
    { key = "s", mods = "CTRL|ALT", picker = "Git status" },
  },
}

-- Workspace shortcuts use Alt; Shift moves panes instead of selecting them.
-- Keep Alt+Space for the existing quick-select shortcut.
local workspace_keys = {
  {key="h",mods="ALT",action="FocusLeft"},
  {key="j",mods="ALT",action="FocusDown"},
  {key="k",mods="ALT",action="FocusUp"},
  {key="l",mods="ALT",action="FocusRight"},
  {key="h",mods="ALT|SHIFT",action="MoveLeft"},
  {key="j",mods="ALT|SHIFT",action="MoveDown"},
  {key="k",mods="ALT|SHIFT",action="MoveUp"},
  {key="l",mods="ALT|SHIFT",action="MoveRight"},
  {key="d",mods="ALT",action="SetDeck"},
  {key="d",mods="ALT|SHIFT",action="SetHorizontalGrid"},
  {key="g",mods="ALT",action="SetGrid"},
  {key="t",mods="ALT",action="SetTile"},
  {key="m",mods="ALT",action="SetMonocle"},
  {key="c",mods="ALT",action="CreatePane"},
  {key="c",mods="ALT|SHIFT",action="ClosePane"},
  {key="w",mods="ALT",action="WorkspacePicker"},
  {key="Enter",mods="ALT",action="MoveToMain"},
  {key="f",mods="ALT",action="FloatOrTilePane"},
}
for index=1,10 do
  workspace_keys[#workspace_keys+1]={key=tostring(index%10),mods="ALT",action="SelectWorkspace:"..index}
end
for _, binding in ipairs(workspace_keys) do
  config.keys[#config.keys + 1] = binding
end

return config
