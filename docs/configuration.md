# Configuration

## Where configuration is loaded from

Lua settings are loaded at startup from the first available location:

1. An explicit `--lua-config=PATH` argument.
2. `nterm.lua` in the home directory (`%USERPROFILE%` on Windows, `$HOME` on Linux).
3. `nterm.lua` beside the executable, regardless of the current working directory.

Only one file is loaded. Without one, everything is as it comes.
An explicit missing file, unreadable file, or invalid configuration reports the
filename in Messages and starts with defaults for Lua settings, without falling
back to another file. A persistent configuration indicator remains until restart.
See `nterm.lua` in this repository for a starting configuration:

[nterm.example.lua](../nterm.example.lua) is an extended Windows sample: a
configuration in use, with what is of one machine (the workspace roots, the
remotes) left as a placeholder. It has workspace settings and keys on Alt,
the session daemon's file, ripgrep and git pickers, snippets, and the `Ask`
and `Suggest` pickers of `nterm.claude`. It opens the daemon's pickers by the
names [nterm-daemon.example.lua](../nterm-daemon.example.lua) gives them, so
copy that file to `~/nterm-daemon.lua`. Tools (`rg`, `git`, `nvim`, `claude`)
are resolved from `PATH`; read its header for what it needs. Snippets use
`GHOSTTY_SNIPPETS_FILE` or `~/ghostty-snippets.json`; initialize the file
with `{"snippets": []}`. `Ask` and `Suggest` send the last rows of the
terminal to `claude`. Run it with `--lua-config`:

```powershell
.\out\bin\nterm.exe --lua-config=nterm.example.lua
```

## Settings

The file returns a table with optional `font.family`, `font.size` (points),
`terminal.scrollback_limit` (bytes; without it, 50,000,000), `terminal.command`, `colors.theme`, and
`floating.padding` settings. For example,
`floating = { padding = { top = 15, bottom = 15, left = 10, right = 10 } }`
sets each inset as a percentage of the terminal area. Omitted sides use zero;
the four sides must leave at least 5% width and height. Without this setting,
the pane keeps its original centered 80% × 70% size and 1000 × 700 point caps.
`status_bar = { font_size = 16 }` sets the size of the status bar's text, in
points, from 6 to 48; without it, 13. The bar, its chips and its icons grow
with it. `font.size` is the terminal's text, and does not change the bar.
Unknown fields
are rejected. `nterm.lua` is where settings are: Ghostty's configuration file is
not read. The font and the theme may also be given on the command line, with
`--font-family`, `--font-size` and `--theme`, which override Lua.
Use the command palette's Reload configuration action to apply supported Lua settings.

## Remotes

A workspace's shells can run in the nterm daemon of another machine. The
window reaches it by running `ssh`, so the other machine needs an ssh server
and this build of nterm, and nothing else. The shells stay there when the
window closes or the connection is lost, to be shown again.

`remotes` names the machines:

```lua
remotes = {
  vm = {
    address = "me@192.168.56.10",
    command = "pwsh.exe -NoLogo",
    daemon = "C:\\Program Files\\nterm\\nterm-daemon.exe",
    directory = "C:\\src",
    session = "work",
    new_roots = { "C:/src" },
  },
}
```

Each has a row in the workspace picker. As the picker opens, each remote not
yet connected to is tried, once, and the sessions waiting there are listed
with this machine's, each called by its folders and `@vm`. Choosing `vm` shows
its page: those sessions, and the folders there a workspace can be started
in. If it cannot be reached, its row says why, as its page does, until it is
tried again: when the picker next opens, or its row is chosen. A machine that
does not answer is given up on after 5 seconds. Escape goes back. A workspace is
of one place: its splits and new panes are made where it is, and
a pane stays in the workspace it was made in. The status line says
which machine the current workspace is on, first in its label, as in
`claudecode@HOME · PWSH.EXE`: the user its daemon runs as and that
machine's own name, which the daemon says when the window connects. Those
are only shown; nothing is checked with them. Until it has said, and for a
daemon too old to say, the label starts with the remote's name. The picker's rows
say which machine of each workspace. When a connection is lost, that machine's workspaces close, the others
stay, and its row offers to connect again: its shells are still there.

- `address` is what `ssh` is given: `user@host`, or a `Host` of your ssh
  configuration. Without it, the remote's name is used.
- `command` is what a new shell there is started with. Without it, that
  machine's own: `cmd.exe` on Windows, the account's login shell on Linux.
  `terminal.command` is this machine's and is not used.
- `daemon` is where `nterm-daemon` is there. Without it, it is found by name,
  so its folder must be on that account's `PATH`: on Linux the `PATH` of an
  ssh that runs a command, which may not have `~/.local/bin`
  (`deploy-daemon.sh` installs there), so name it.
- `directory` is where a new shell there starts: a whole path on that
  machine, or one that starts with `~`, the home folder there. Without it,
  the home directory; and one that is not a whole path, or is no folder
  there, is passed over for the home directory too, which the daemon's log
  says.
- `session` is which daemon there, for a machine that runs several. Without
  it, the one called `default`. `nterm --session NAME` picks this machine's
  daemon; a remote's is its `session`.
- `new_roots` are folders there: each, and each folder inside one, is listed on the
  remote's page, found by its daemon, and starts a workspace there in it.
  Without it, `{ "~" }`: the home folder there, which its daemon reads `~` as.
  `new_depth` is how many levels inside them; without it,
  `workspaces.new_depth`.
- `clipboard_read` is `"allow"` or `"deny"`: whether a program in a shell
  there may read this machine's clipboard, as an editor's paste does (see
  [Pasting the clipboard](#pasting-the-clipboard)). Without it, `"deny"`.

A remote cannot be called `local`: that is this machine's name in the
workspace picker.

The window's `ssh` asks nothing, as there is nowhere to answer. So the machine
must take a key or an agent, not a password, and its host key must already be
known: connect once by hand (`ssh me@host`) and accept it. A machine whose key
has changed is refused. Nothing is forwarded.

Of a workspace on a remote the window shows and types, and that is all the
other machine has of this one, and its clipboard if its `clipboard_read` is
`"allow"`. A new shell is given the daemon's environment and the home
directory there, not this machine's. Pickers that a program in the shell asks
for (`npick`) are run by the daemon there, on that machine; your own key
bindings' pickers are about this machine, unless they are `type = "Daemon"`.
The workspace picker's first page lists the folders of `workspaces.new_roots`, which are this machine's,
and a remote's page its own `new_roots`.
A folder chosen there is the one folder the window names for a new shell on
that machine: its daemon listed it. A new pane beside one there is started
by that pane's number, and the daemon there starts it in the folder that
pane's shell reported.

When a connection is lost, each end says what it saw, in
`%LOCALAPPDATA%\nterm` on its machine. Each line starts with the time (Unix
seconds) and the process:

- `window-SESSION.log`, beside the window: each connection to a daemon made,
  refused, lost or closed, and how long it lasted. A lost one says when the
  daemon was last heard from and what `ssh` said as it ended, such as
  `client_loop: send disconnect: Connection reset`. The window's message
  shows the last lines `ssh` said.
- `relay-SESSION.log`, on the remote: each relay `ssh` started, with both
  ends of the SSH connection, which side ended it, how long it ran and how
  much went each way. A relay with no line for its end was stopped or
  crashed.
- `daemon-SESSION.log`, beside each daemon: each client, and why it went.

Each of these is kept to a size: the window's and the relay's to 1 MB, the
daemon's to 100 MB, with the file before it kept as `NAME.old.log`. They say
where and when, never what is typed or shown.

## Prompt patterns

Copy-mode command navigation, the `yic`/`yac` text objects, and the built-in
`prompts` picker find where each command starts. Prompts a shell marks with
OSC 133 (shell integration, such as PowerShell with
`Enable-NtermShellIntegration`) are found from the marks whether or not a
pattern matches. Prompt patterns find the prompts of programs that print no
marks, such as debuggers, nested shells, and AI CLIs.

The patterns are a machine's: they are listed as `prompt_patterns` in the
`nterm-daemon.lua` of the machine the programs run on (see
[Pickers of your own](picker-pipe.md#pickers-of-your-own-nterm-daemonlua)),
and its daemon sends them to each window that connects, and again within a
second whenever the file changes, so there is nothing to restart. A pane uses
the patterns of its own machine. There are none unless the file lists some:
without them only marked prompts are found.

Each pattern is a Rust regex that matches the beginning of a logical line and
includes the prompt text to leave out of the command. A list that is not a list
of text, or has one that is not a pattern, fails the whole file: that machine
then has no pickers of its file and no patterns, and each window shows an error
naming the file and the pattern's place in the list (`prompt_patterns[2]: ...`),
which stays in its Messages list.

A file of your own takes the place of the daemon's default pickers, so to add
patterns and keep them, start from the defaults:

```lua
-- nterm-daemon.lua
local config = require("nterm.daemon").defaults()
config.prompt_patterns = {
  [[^PS [^>]*>\s*]],          -- PowerShell without the integration
  [[^\d+:\d+>\s*]],           -- CDB and WinDbg
  [[^›\s*]],                  -- Codex
  [[^────────────────────*]], -- Claude Code's input box
}
return config
```

[nterm-daemon.example.lua](../nterm-daemon.example.lua), which names its
pickers itself, has the same list commented out beside them.

`nterm.lua` no longer reads `prompt_patterns`: a file that still sets it fails
to load with ``unknown field `prompt_patterns` ``. Move the list to
`nterm-daemon.lua`.

## Quick selects

`quick_selects` defines named quick selects over your own regexes, each bound to
a key and listed in the command palette, and `quick_select_defaults` sets the
hint alphabet and the patterns Alt+Space hints. See
[Custom quick selects](copy-mode.md#custom-quick-selects).

## Colors

The UI follows Ghostty's resolved theme colors. Optional `colors.ui` overrides
take precedence for app chrome without changing terminal colors:

```lua
colors = {
  theme = "Gruvbox Dark",
  ui = { accent = "#fabd2f", panel_background = "#1d2021" },
},
theme_colors = {
  ["Gruvbox Dark"] = { accent = "#fabd2f" },
  ["Rose Pine"] = { accent = "#ebbcba" },
},
```

Overrides accept `#RRGGBB` or `RRGGBB`. See [UI colors](ui-colors.md) for all
eighteen roles and derivation rules. Invalid overrides use configuration Messages.
Colors are derived from the resolved Ghostty theme, then global `colors.ui`
overrides are applied, followed by `theme_colors` overrides for that exact,
case-sensitive theme name. This applies at startup and when selecting a theme;
switching to another theme removes the previous theme's overrides. These
overrides affect app chrome and UI decorations, not terminal ANSI colors.

Set `colors.ui.picker_match_highlight` to color the matched characters in picker
results independently of the selected terminal search match (`match_highlight`).
It accepts `#RRGGBB`, supports `theme_colors` and manual reload, and falls back to
`match_highlight` when omitted.

Set `colors.ui.copy_cursor_background` to color the copy-mode cursor in the
terminal and NFM preview independently of `accent` and the active search match.
It also supports `theme_colors` overrides and falls back to `accent` when omitted.

## Themes

Use **Choose theme** in the command palette to search installed user and bundled
Ghostty themes in the shared fuzzy picker. Arrow keys select an entry; Enter or clicking a theme applies it. Escape
closes the picker without changing the theme. The choice updates the main and
floating terminal panes and the shared UI palette for this session only. Explicit
Lua UI overrides continue to take precedence. To save a choice, set `colors.theme` in
Lua. You can also bind the
`OpenThemePicker` action, or `builtin_picker = "themes"`, in `keys`.

A theme is a file that sets colors as Ghostty's configuration does:

```ini
background = #282828
foreground = ebdbb2
cursor-color = orange
cursor-text = #282828
selection-background = #504945
selection-foreground = #ebdbb2
palette = 1=#cc241d
```

Your own go into `ghostty\themes` in `%LOCALAPPDATA%`, or `ghostty/themes` in
`$XDG_CONFIG_HOME` or `~/.config`. One there takes the place of an installed one with the same name.
`colors.theme` and `--theme` also take the whole path of a file. nterm reads these
colors alone, and leaves out anything else that is in a theme.

Both open the built-in `themes` picker, which defaults to Cursor placement with
score sorting. Change its placement through `builtin_pickers`:

```lua
builtin_pickers = {
  themes = { position = "Center", sort = "Score" },
},
keys = {
  { key = "t", mods = "CTRL|SHIFT", builtin_picker = "themes" },
},
```

Add these entries to the tables in your config. The overrides also accept
`initial_query`, and the picker works in the main and floating panes.

## Key bindings

Keys accept egui names such as `f`, `Space`, and `ArrowUp`; modifiers are joined
with `|` (`CTRL`, `SHIFT`, `ALT`). Definitions and regexes are compiled
at startup; unknown action or picker names, invalid patterns, ambiguous targets,
and duplicate bindings report configuration errors. Picker bindings trigger from
terminal or copy mode, leaving modal query input unaffected.
Without `pickers`, all four named built-ins remain available.
The default bindings include the built-in actions, Ctrl+Shift+F for built-in
`lines`, Ctrl+Shift+. for `words`, Ctrl+Shift+Z for `prompts`, and Ctrl+Shift+P
for the built-in command palette. There are no default custom pickers;
`picker = "lines"` requires a `lines` entry in `pickers`.

`keys` is merged over the defaults by chord. An entry on a chord that has a
default binding replaces it, entries on other chords are added, and every
other default remains. `action = "None"` removes the default on its chord, so
the key reaches the terminal application again:

```lua
keys = {
  { key = "m", mods = "CTRL|SHIFT", action = "NewWindow" }, -- replaces EnterCopyMode
  { key = "Space", mods = "ALT", action = "None" },         -- removes quick select
},
```

Set `disable_default_keys = true` to use only your `keys`, with no defaults;
with an empty `keys = {}` it disables every top-level shortcut.

The same `keys` table accepts top-level application actions. Each binding must
specify exactly one of `action`, `picker`, `builtin_picker`, or `quick_select`:

```lua
keys = {
  { key = "e", mods = "CTRL|SHIFT", action = "ToggleFloatingPane" },
  { key = "w", mods = "CTRL|SHIFT", action = "ClosePane" },
  { key = "f", mods = "CTRL|SHIFT", action = "OpenSearch" },
  { key = "p", mods = "CTRL|SHIFT", builtin_picker = "command_palette" },
},
```

Supported action names are `NewWindow`, `ReloadConfig`, `ShowMessages`,
`OpenErrorLog`, `ShowAbout`, `OpenThemePicker`, `ToggleFloatingPane`, `CreateFloatingPane`, `OpenSearch`,
`ResumePicker` (see [The last picker, again](picker-pipe.md#the-last-picker-again)),
`EnterCopyMode`, `ExitCopyMode`, `OpenQuickSelect`, `PreviousCommand`,
`NextCommand`, `ScrollLineUp`, and `ScrollLineDown`, plus the workspace and
layout actions listed in [Workspaces](workspaces.md#default-bindings) and the names of your Lua
`actions`. Use `picker = "name"` to open a named picker, and
`quick_select = "name"` to open a [custom quick select](copy-mode.md#custom-quick-selects). Multiple different
shortcuts may invoke the same action; the command palette displays their actual
configured bindings. Actions without bindings remain available in the palette.

A default action bound to a new chord keeps its default chord as well; remove
that with `action = "None"`. The sample configs list all of their bindings.
Unknown actions, missing or ambiguous targets, and duplicate shortcuts fail
configuration validation.

Picker, preview, search, quick-select, and copy-mode controls retain their local
bindings. Top-level bindings do not intercept modal query input. A key typed
with Alt held that nothing takes types nothing into a picker's query or a
prompt; AltGr characters still type. Window and
floating-pane actions, and what opens the command palette, remain available in ordinary overlays; the command palette
keeps its input modal. Search and quick select can still be focused or toggled
using their configured bindings while active. In query and hint overlays, bindings
without Ctrl or Alt are left to local text input. `ExitCopyMode` is available only
while copying; Escape retains its existing copy-mode behavior, including clearing
pending motions, visual selection, and search before exiting.


## Actions and toasts

Define named actions alongside `pickers` and reference them in `keys`. Actions
also appear in the command palette with their configured label and shortcuts:

```lua
actions = {
  SaveSnippet = {
    label = "Save selection as snippet",
    action = function(app)
      local selection = app:get_selection_text()
      app:show_toast("Selected text", selection, 2000)
    end,
  },
},
keys = {
  { key = "s", mods = "CTRL|SHIFT", action = "SaveSnippet" },
},
```

An action may also be defined directly as a function; its name becomes its label.
Toasts also accept an options table with an optional header:

```lua
app:show_toast({ message = "Configuration reloaded", duration_ms = 2000 })
app:show_toast({ header = "Reload failed", message = "Invalid font size", duration_ms = 5000 })
```

Omitting `header` creates a compact message-only toast. Headers use the theme's
accent color above the body; built-in errors use the error color. Both use the
terminal font at 14 px, with bold headers, additional line spacing, and a maximum
text width of 420 px. Long notifications are truncated to fit the pane, up to
seven lines; full built-in error details remain in error history. Repeating the
same notification refreshes it instead of adding another card. Escape dismisses the
visible toasts, unless a picker or search is open. The positional form
`app:show_toast(title, message, duration_ms)` also works, with its title displayed as the header; an empty title omits it.

`get_selection_text()` returns the active pane's live selection or copy-mode
visual selection, and returns an empty string if none exists. Toast duration is in milliseconds
(default 2000, allowed range 1–60000). Toasts use the picker's `Cursor` placement
within the originating pane: centered below the cursor when space permits, above
it otherwise, with the same bounds checks and bottom fallback when the cursor is unavailable,
without taking keyboard focus. Both methods are also
available in picker action callbacks. App handles expire when the callback returns.

Both samples bind **Ctrl+Shift+S** to a `SaveSnippet` action that appends the
selection to a JSON snippets file: `~/.wtd/.wt.json` in [nterm.lua](../nterm.lua),
and `GHOSTTY_SNIPPETS_FILE` or `~/ghostty-snippets.json` in
[nterm.example.lua](../nterm.example.lua), whose Snippets picker (Ctrl+Shift+B)
reads it back. The file must already exist; start it as `{"snippets": []}`. The
action keeps other JSON fields, leaves the text selected, and shows success or
errors as toasts. It encodes with `nterm.json_encode_pretty(value)` and writes
with Lua's `io.open(path, "wb")`.

## Pasting a picture into a shell on another machine

A picture copied on this machine can be pasted into a shell that runs on
another (a workspace on a remote): it is sent there as a file, and the file's path
is typed at the prompt. Claude Code there takes the path as an attached image.
It needs the session daemon, and works the same in a window on this machine.
The bundled module gives the action:

```lua
local clipboard = require("nterm.clipboard")
return {
  actions = {
    PasteImage = { label = "Paste picture from clipboard", action = clipboard.paste_image() },
  },
}
```

It is in the command palette, and can be given a key. `clipboard.paste_image
{ format = function(path) ... end }` changes what is typed for the path.

The action is made of two methods of `app`, which a configuration can put
together in other ways:

```lua
-- What the clipboard holds of the kinds asked for.
app:clipboard({ "text", "image", "files" }, function(app, clip, why) end)

-- Bytes kept as a file on the machine the pane's shell is on.
app:send_file(bytes, { extension = "png" }, function(app, path, why) end)
```

- Both return at once, and call the function given on a later frame, when the
  answer is there, with a new `app` for the same pane; not at all if the pane
  has closed by then. That `app` can do what an action's can, but for the
  workspace and floating pane methods.
- `clip.text` is the text, `clip.image` a PNG file's bytes, and `clip.files`
  the full paths of files copied in Explorer. Each is there only when it was
  asked for and the clipboard holds it; an empty `clip` is not a failure.
- `path` is where the file was kept, as that machine writes paths:
  `%LOCALAPPDATA%\nterm\pasted\` there, under a name the daemon chooses. Files
  it put there are removed a week later, when another is kept; nothing else in
  that folder is touched. A file is up to 32 MiB, and `extension` up to 10
  letters and digits (`bin` without one).
- On failure the function is given `nil` and why: the clipboard could not be
  opened, the pane's shell is not the session daemon's, the daemon there is
  older than this window, the file is too large, or no answer came within 30
  seconds.

A file is sent in one piece, so on a slow connection what is typed after it
waits until it has gone.

## Pasting the clipboard

A program in a pane's shell can be given the text on the clipboard of the
machine the window is on, even when the shell runs on another machine (a
workspace on a remote). This is how an editor there pastes what you copied here:

```sh
nterm-daemon clipboard paste        # the text, as it is
nterm-daemon clipboard paste --lf   # with Windows' line ends made \n
```

It asks the window showing the pane, through the session daemon that runs
the shell, so it works only in a shell the daemon runs: not in one reached
by typing `ssh` in a pane. The shell is told the daemon's program as
`NTERM_DAEMON_PROGRAM`, for when `nterm-daemon` is not on its `PATH`. It
prints the text and exits 0, or says why not and exits 1: reading is not
allowed, no window shows the pane, the clipboard could not be opened, or its
text is over a megabyte. A clipboard holding no text gives nothing.

Whether a program may is the window's configuration's, by where the shell
runs. Reloading the configuration applies it to the next request:

```lua
return {
  terminal = { clipboard_read = "allow" },              -- this machine's shells
  remotes = { vm = { clipboard_read = "allow" } },      -- the shells on vm
}
```

`terminal.clipboard_read` is `"allow"` without it, and each remote's
`"deny"`: any program running as you there could read the clipboard, without
your asking. Only a program running on the shell's machine as the daemon's
user can ask; text a program prints cannot.

For Neovim, where the shell runs:

```lua
local nterm = vim.env.NTERM_DAEMON_PROGRAM
if nterm then
  local function paste()
    local done = vim.system({ nterm, "clipboard", "paste", "--lf" }, { text = true }):wait()
    if done.code ~= 0 then
      vim.notify(vim.trim(done.stderr), vim.log.levels.WARN)
      return {}
    end
    return vim.split(done.stdout, "\n")
  end
  vim.g.clipboard = {
    name = "nterm",
    copy = { ["+"] = require("vim.ui.clipboard.osc52").copy("+"), ["*"] = require("vim.ui.clipboard.osc52").copy("+") },
    paste = { ["+"] = paste, ["*"] = paste },
  }
end
```

Copying still goes by OSC 52, which the window takes from any program.

## A page beside a program's

A program in a shell may ask for a pane that shows markdown in place of a shell:
an explanation, a plan, notes, with tables, code and diagrams.

```
nterm-daemon show NOTES.md [--float] [--title TEXT]     a pane after the asking one, or a float
nterm-daemon show - [--float] [--title TEXT]            the markdown read from the program's input
nterm-daemon show NOTES.md --replace PANE               another page in a pane that shows one
nterm-daemon show --close PANE                          close one
```

It prints the number of the pane, which `--replace` and `--close` take. The shell is
told the daemon's program as `NTERM_DAEMON_PROGRAM`, for when `nterm-daemon` is not on its
`PATH`. A file that is not called `.md` or `.markdown` is shown with `--markdown`. The title
is the first heading without `--title`. The pane is the workspace's as any other is: it
is closed with the same key, shown small where panes are, and there when the workspace is
attached again. A split does not take the focus from the shell that asked; a float does.
Try it with `docs/page-demo.md`.

nterm draws the page in the terminal's font and colors. A fence of `svg` is a diagram,
drawn where it is and no wider than the pane. A picture is an SVG, PNG, JPEG, GIF or WebP
of the machine the program runs on, by its path from the file's folder. The daemon is given
the pictures that the page names and no other file, 32 MiB with the page at most, and the
command says which it did not find. Nothing in a page runs, and neither a page nor an SVG in
it reaches the network; an SVG loads no files either. An SVG has the theme's colors by the
classes and variables that `diagram.md` of the Claude Code plugin's skill shows
(`share/nterm/claude/skills/nterm-panes`), and one that uses none of them is drawn in its
own.

What is too much is not shown, and a line in its place says so. The text of a page is 4 MiB
at most and an SVG 2 MiB. An SVG is drawn without its filters, such as a shadow, and one
with a picture in it is not drawn. A page that is over 64 MiB when it is laid out, which a
table with one very wide cell can be, ends there. An SVG can be made that takes far too much
memory to draw. On Windows nterm's window has a limit of 8 GB, and closes at it. The shells
go on, and so does the page, which closes the next window too. `nterm-daemon list` says which
pane it is, and in PowerShell this closes it, here pane 6 of the session `default`:

```powershell
$env:NTERM_DAEMON = 'default'; $env:NTERM_PANE = 1; nterm-daemon show --close 6
```

A page is read with [copy mode's keys](copy-mode.md), which are always on in it: `j` and
`k`, `Ctrl+D` and `Ctrl+U`, `gg` and `G`, `/` to search, `v` and `V` to select, `y` to copy.
Escape ends a selection or a search and never leaves the page. Ctrl and a click open an
address of the web or of mail that is written in it, as nterm does after a link's text, and
no other. A diagram is one line for the cursor, has a frame when it is selected, and is copied as an empty line. The page is laid
out again when the pane is resized or the theme is another, with the same text in view.

## A pane beside a program's

A program in a shell may ask for another pane beside its own, running a
command:

```
nterm-daemon split [--float] [--focus] [--cwd DIR] [-- COMMAND ARG...]
```

It prints the number of the pane. The shell is told the daemon's program as
`NTERM_DAEMON_PROGRAM`, for when `nterm-daemon` is not on its `PATH`. The
pane is after the asking one among the panes that one is among, and does not
take the focus unless `--focus` says so, which in a deck makes it the main pane;
with `--float` it is a float of its
own, which shows. It runs the command with its arguments as they are given, as
a program and not through a shell, or the usual shell without one, and starts
in `DIR`, a whole path, or where the asking pane's shell last said it is, as a
pane a window adds beside another does. It is the workspace's from then on, as
a pane its window added: it stays when the program that asked has gone.

```
nterm-daemon split --focus -- claude --resume 4982cf05 --fork-session
```

The command runs where the shell that asked does, as that shell could run
it itself, so nothing of the configuration says whether it may.

## What a daemon runs

```
nterm-daemon list [--session NAME] [--json]
```

prints the workspaces a daemon keeps and the panes of each: the daemon that
runs the shell it is typed in, or `default` outside a pane, or the one
named.

```
daemon default  pid 11716  me@HOME  c2dcbed 2026-12-17  protocol 53
workspace 18f2429e6b95cc00-6360-1 "nterm"  shown
*   3  pid 1176  316x78  pwsh -nologo  in E:/src/nterm  "pwsh"
*   4  pid 9380  252x62  claude  in E:/src/nterm  (float, showing)
```

A pane is its number, its shell's process and grid, what it runs, and the
folder and title its shell last reported; `*` marks the pane its group has the
focus on, and a float's panes say so. `--json` prints all that the daemon
says of them, the layout of each workspace too. It asks as a window does when
it connects, and shows nothing, so nothing changes for the windows that do.

## Claude Code

A plugin for Claude Code is installed with the daemon, in `share\nterm\claude`
(`NTERM_SHARE`). With it, a Claude Code session in a pane has:

- `/fork-pane`, which forks the session into a pane after its own, and
  `/fork-pane float`, into a float. The fork is told that it is one, and
  not to go on with what the session was doing, which a session forked in
  the middle of a turn would otherwise take up.
- `/sid`, which shows the session's id.
- What Claude needs to know to open a pane (`nterm-daemon split`) beside the
  conversation when asked to.

Claude Code is told of it once on each machine a daemon runs on, by the
daemon's own program:

```
nterm-daemon install claude            have Claude Code load the plugin
nterm-daemon install claude --remove   and no more
nterm-daemon install                   whether it does
```

This names the plugin's folder in `env.CLAUDE_CODE_PLUGIN_DIRS` of Claude
Code's settings (`~/.claude/settings.json`), beside any folders named there
already, and changes nothing else of them. Claude Code reads it when it
starts. A daemon installed somewhere else is told of the same way, and its
folder takes the place of the other.

## Messages and error history

Recoverable errors and fallback warnings are retained in a session history
(200 records, 16 KiB details per record). Repeated failures aggregate. They also
write to stderr and retain their existing toast or local picker/preview feedback.
Choose **Show messages** or **Error history** in the command palette, or click
the bar's configuration issue count, to open the messages picker over the
window, also in a window with no workspace. It lists
persistent configuration issues, then the history, newest first; the preview
shows the selected message in full, and Enter closes the picker. To copy a
message, focus the preview and press Ctrl+Shift+C. Reopen the picker to refresh its snapshot.

You can bind `action = "OpenErrorLog"` or configure a named picker:

```lua
pickers = {
  errors = { type = "ErrorLog", position = "Cursor" },
},
keys = {
  { key = "h", mods = "CTRL|SHIFT", picker = "errors" },
},
```

Merge these entries into your existing tables. History resets on restart.

