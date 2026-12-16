-- The pickers of this machine, for the session daemon: an example
-- ~/nterm-daemon.lua for a Windows machine with PowerShell. They run where
-- the pane's shell is, and a window draws the rows. nterm.example.lua opens
-- them as { type = "Daemon", picker = "<name>" }; a shell opens them with
-- `npick <name>` or `Invoke-NtermPicker -DaemonPicker <name>`. An
-- `action` here is run here, and what it asks of `app` is done to the pane;
-- without one, the window's is.
--
-- The daemon reads the first there is of: the file `--lua-config` names,
-- ~/nterm-daemon.lua, nterm-daemon.lua beside the daemon program, and the
-- default installed with it (share/nterm/lua/nterm-daemon.lua). It is read
-- when a picker of it is first asked for, and again when it has changed
-- (while a window is connected it is looked at every second): there is
-- nothing to restart. A file of your own is in place of the defaults
-- (lua/nterm/daemon.lua), not added to them.
--
-- On another machine, copy this file to its user's home and change the
-- roots below to that machine's folders.
--
-- A program is only ever run because this file names it. What a picker is
-- opened with fills the arguments written as "{name}", each as one argument
-- whole, and is never which program is run.
local completions = require("nterm.completions")
local files = require("nterm.files")
local git = require("nterm.git")
local history = require("nterm.history")
local ripgrep = require("nterm.ripgrep")

return {
  -- The prompts of programs on this machine that do not mark their own
  -- with OSC 133, for the windows' prompt jumps, yic/yac and prompts
  -- picker. There are none unless you list them; a shell that marks its
  -- prompts (PowerShell with Enable-NtermShellIntegration) needs none.
  -- Each is a Rust regex that matches a prompt from the start of a line.
  -- One that is not a pattern fails this file: it then gives no pickers
  -- either, and the window says why.
  -- prompt_patterns = {
  --   [[^PS [^>]*>\s*]],          -- PowerShell without the integration
  --   [[^\d+:\d+>\s*]],           -- CDB and WinDbg
  --   [[^›\s*]],                  -- Codex
  --   [[^────────────────────*]], -- Claude Code's input box
  -- },
  pickers = {
    -- Files and folders: under the drive, under the shell's folder, or
    -- under the roots they are opened with. Change the roots to your own.
    Files = files.all { roots = { "C:\\" }, position = "Cursor", preview = files.preview() },
    FilesHere = files.all { position = "Cursor", preview = files.preview() },
    -- Folders: under the shell's, or under your source folders.
    Directories = files.directories { position = "Cursor" },
    SourceDirectories = files.directories { roots = { "C:\\src" }, position = "Cursor" },

    -- Grep's matches: the lines a pattern is found on, under the folder the
    -- shell is in. Opened with `pattern`.
    Ripgrep = ripgrep.search {},

    -- What was typed at PowerShell, the last first, the whole command as
    -- its preview (Ctrl+P shows it).
    History = history.powershell { position = "Cursor", preview_visible = false, preview = history.preview() },

    -- PowerShell's completions, piped in by the profile: Get-Help as the
    -- preview, pwsh started for the row the cursor is on, or PowerShell's
    -- tooltip, with no program run.
    CompletionsHelp = completions.powershell { position = "Cursor", preview = completions.help(), preview_visible = false },
    Completions = completions.powershell { position = "Cursor" },

    -- git, in the repository the shell is in. Each Enter puts what is chosen
    -- in place of the word before the cursor; cherry-pick and file history
    -- open their second step here.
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

    -- The Claude Code sessions SimpleWindowManager's hook has noted on this
    -- machine: Enter goes on with one in this pane, and Ctrl+Enter opens the
    -- second picker, of the ways to open it: resumed or forked, here, in a
    -- pane beside this one, or in a floating pane.
    ["Claude sessions"] = require("nterm.claude_sessions").picker(),
    ["Claude session"] = require("nterm.claude_sessions").ways(),
  },
}
